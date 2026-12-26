//! The native CLI owns every permission decision. Preview and progress
//! frames are not receipts, even when they contain a provisional exit code.
mod edits;
#[cfg(test)]
mod tests;
use super::{GrokError, Result, Value};
use crate::infrastructure::coding::{
    Event, ToolStage,
    display::{checked_path, display},
};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use zeroize::Zeroizing;

pub(super) struct Receipt {
    pub id: String,
    pub name: &'static str,
    pub offset: usize,
    pub args: Zeroizing<String>,
    pub result: Option<[u8; 32]>,
}

#[derive(Default)]
pub(super) struct Tools {
    pub calls: Vec<Receipt>,
    pub denied: bool,
    pub refused: bool,
    edits: edits::Edits,
}

fn field(v: &Value) -> Result<&str> {
    v.as_str().ok_or(GrokError::Protocol)
}

fn block(v: &Value) -> Result<&Value> {
    let [block] = v["content"]
        .as_array()
        .ok_or(GrokError::Protocol)?
        .as_slice()
    else {
        return Err(GrokError::Protocol);
    };
    Ok(block)
}

impl Tools {
    pub fn complete(&self) -> bool {
        self.calls.iter().all(|c| c.result.is_some())
    }
    pub fn patch(self) -> Option<Event> {
        self.edits.finish()
    }
    pub fn record(
        &mut self,
        v: &Value,
        cwd: &str,
        offset: usize,
        events: &mut VecDeque<Event>,
    ) -> Result<()> {
        let id = field(&v["toolCallId"])?;
        let index = self.calls.iter().position(|c| c.id == id);
        if v["type"] == "tool_call" {
            if index.is_some()
                || id.trim().is_empty()
                || id.len() > 256
                || id.chars().any(char::is_control)
                || v["status"] != "pending"
                || !v["rawOutput"].is_null()
            {
                return Err(GrokError::Protocol);
            }
            if self.calls.len() >= 256 {
                return Err(GrokError::Limit);
            }
            let (name, label, key) = match (field(&v["toolName"])?, field(&v["kind"])?) {
                ("read_file", "read") => ("read_file", "Read file", "target_file"),
                ("search_replace", "edit") => ("search_replace", "Edit file", "file_path"),
                ("write", "write") => ("write", "Write file", "file_path"),
                ("run_terminal_command", "execute") => {
                    ("run_terminal_command", "Command", "command")
                }
                _ => return Err(GrokError::Unsupported),
            };
            let input = &v["rawInput"];
            let value = field(&input[key])?;
            let text = if key == "command" {
                format!("$ {}\n", display(value, cwd))
            } else {
                format!(
                    "{}\n",
                    checked_path(value, cwd).unwrap_or_else(|| "[unverified path]".into())
                )
            };
            self.calls.push(Receipt {
                id: id.into(),
                name,
                offset,
                args: Zeroizing::new(input.to_string()),
                result: None,
            });
            events.push_back(Event::Tool {
                ordinal: self.calls.len() as u16,
                stage: ToolStage::Started(label),
                text,
            });
            return Ok(());
        }
        let index = index.ok_or(GrokError::Protocol)?;
        let call = &mut self.calls[index];
        if call.result.is_some() {
            return Err(GrokError::Protocol);
        }
        let raw = &v["rawOutput"];
        let input = yiwocode_protocol::checked_json(call.args.as_bytes())?;
        let (stage, text, output) = match v.get("status") {
            Some(Value::Null) if raw.is_null() => return Ok(()),
            Some(s)
                if s == "in_progress"
                    && call.name == "run_terminal_command"
                    && raw["type"] == "Bash"
                    && raw["command"] == input["command"] =>
            {
                return Ok(());
            }
            Some(s) if s == "failed" && raw.is_null() => {
                let b = block(v)?;
                if b["type"] != "content" || b["content"]["type"] != "text" {
                    return Err(GrokError::Protocol);
                }
                let reason = field(&b["content"]["text"])?;
                let cancelled =
                    reason == format!("User cancelled the execution for tool `{}`", call.name);
                let denied = reason
                    .strip_prefix(&format!("Tool `{}` was not executed: ", call.name))
                    .is_some_and(|reason| {
                        reason.starts_with("Denied by permission policy: ")
                            || reason.starts_with("No user is available to approve this ")
                    });
                self.refused |= cancelled;
                self.denied |= denied || cancelled;
                let message = if denied {
                    "Denied by Grok permission policy."
                } else if cancelled {
                    "Grok did not receive approval."
                } else {
                    "Grok reported a tool failure."
                };
                (ToolStage::Failed, message.into(), reason)
            }
            Some(s) if s == "completed" => match (call.name, field(&raw["type"])?) {
                ("run_terminal_command", "Bash") => command(raw, &input, cwd)?,
                ("read_file", "ReadFile") => {
                    let file = &raw["FileContent"];
                    let path = path(file, &input["target_file"], cwd)?;
                    if let Some(path) = path {
                        self.edits.read(path, file)?;
                    }
                    (
                        ToolStage::Completed(None),
                        String::new(),
                        field(&file["content"])?,
                    )
                }
                ("write" | "search_replace", "SearchReplace") => {
                    let edit = &raw["EditsApplied"];
                    let path = path(edit, &input["file_path"], cwd)?;
                    self.edits
                        .apply(path, edit, &input, block(v)?, call.name == "write")?
                }
                _ => return Err(GrokError::Unsupported),
            },
            _ => return Err(GrokError::Protocol),
        };
        call.result = Some(Sha256::digest(output).into());
        events.push_back(Event::Tool {
            ordinal: index as u16 + 1,
            stage,
            text,
        });
        Ok(())
    }
}

fn path(file: &Value, input: &Value, cwd: &str) -> Result<Option<String>> {
    let absolute = field(&file["absolute_path"])?;
    if absolute != field(input)? {
        return Err(GrokError::Protocol);
    }
    Ok(checked_path(absolute, cwd))
}

type Outcome<'a> = (ToolStage, String, &'a str);
fn command<'a>(raw: &'a Value, input: &Value, cwd: &str) -> Result<Outcome<'a>> {
    if raw["command"] != input["command"] || raw["current_dir"] != cwd {
        return Err(GrokError::Protocol);
    }
    let output = field(&raw["output_for_prompt"])?;
    let bytes = Zeroizing::new(
        raw["output"]
            .as_array()
            .ok_or(GrokError::Protocol)?
            .iter()
            .map(|n| {
                n.as_u64()
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or(GrokError::Protocol)
            })
            .collect::<Result<Vec<_>>>()?,
    );
    let mut text = display(&String::from_utf8_lossy(&bytes), cwd);
    if raw["truncated"].as_bool().ok_or(GrokError::Protocol)? {
        text.push_str("\n[truncated by Grok]");
    }
    if raw["timed_out"] != false || raw.get("signal").is_none_or(|s| !s.is_null()) {
        return Ok((ToolStage::Failed, text, output));
    }
    let code = raw["exit_code"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or(GrokError::Protocol)?;
    Ok((ToolStage::Completed(Some(code)), text, output))
}
