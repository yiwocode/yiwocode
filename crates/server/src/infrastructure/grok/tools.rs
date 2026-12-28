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
    pub(super) selected: Option<&'static str>,
    advertised: bool,
    plan: Option<[u8; 32]>,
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
    pub(super) fn inventory(&mut self, values: &Value) -> Result<()> {
        let Some(tool) = self.selected else {
            return Ok(());
        };
        let names = values.as_array().ok_or(GrokError::Protocol)?;
        if names.len() > 3
            || names
                .iter()
                .enumerate()
                .any(|(i, n)| names[..i].contains(n))
            || !names.iter().any(|v| v == tool)
            || names
                .iter()
                .any(|v| v != tool && v != "search_tool" && v != "use_tool")
        {
            return Err(GrokError::Unsupported);
        }
        self.advertised = true;
        Ok(())
    }
    pub(super) fn plan(&mut self, entries: &Value) -> Result<()> {
        if self.plan.take() != Some(Sha256::digest(entries.to_string()).into()) {
            return Err(GrokError::Protocol);
        }
        Ok(())
    }

    pub fn complete(&self) -> bool {
        (self.selected.is_none() || self.advertised)
            && self.calls.iter().all(|c| c.result.is_some())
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
                // The agent host joins two opaque identifiers with LF.
                // They are compared byte-for-byte and never displayed.
                || id.split('\n').count()>2
                || id.split('\n').any(|part|part.trim().is_empty() || part.chars().any(char::is_control))
                || v["status"] != "pending"
                || !v["rawOutput"].is_null()
            {
                return Err(GrokError::Protocol);
            }
            if self.calls.len() >= 256 {
                return Err(GrokError::Limit);
            }
            let (name, label, key) = match (field(&v["toolName"])?, field(&v["kind"])?) {
                ("search_tool", "search_tool") => ("search_tool", "Find tools", "query"),
                ("list_dir", "list") => ("list_dir", "List directory", "target_directory"),
                ("grep", "search") => ("grep", "Search files", "pattern"),
                ("todo_write", "plan") => ("todo_write", "Task list", "todos"),
                ("ask_user_question", "ask_user") => ("ask_user_question", "Question", "questions"),
                ("web_fetch", "web_fetch") => ("web_fetch", "Web fetch", "url"),
                ("read_file", "read") => ("read_file", "Read file", "target_file"),
                ("search_replace", "edit") => ("search_replace", "Edit file", "file_path"),
                ("write", "write") => ("write", "Write file", "file_path"),
                ("run_terminal_command", "execute") => {
                    ("run_terminal_command", "Command", "command")
                }
                _ => return Err(GrokError::Unsupported),
            };
            if let Some(selected) = self.selected {
                if !self.advertised || (name != selected && name != "search_tool") {
                    return Err(GrokError::Protocol);
                }
            } else if yiwocode_protocol::native::turn::grok_tool(name).is_some() {
                return Err(GrokError::Protocol);
            }
            let input = &v["rawInput"];
            let value = if matches!(key, "todos" | "questions") {
                input[key].as_array().ok_or(GrokError::Protocol)?;
                ""
            } else {
                field(&input[key])?
            };
            let text = if name == "search_tool" || self.selected.is_some() {
                String::new()
            } else if key == "command" {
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
        let decoded;
        let matches;
        let rejection;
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
            Some(s) if s == "failed" && raw == &serde_json::json!({"rejected":true}) => {
                let b = block(v)?;
                let reason = field(&b["content"]["text"])?;
                if b["type"] != "content"
                    || b["content"]["type"] != "text"
                    || reason
                        != "No one can approve this action in a non-interactive session, so it was not run. Do not retry it."
                {
                    return Err(GrokError::Protocol);
                }
                self.refused = true;
                self.denied = true;
                rejection = Zeroizing::new(format!("Rejected: {reason}"));
                (
                    ToolStage::Failed,
                    "Grok did not receive approval.".into(),
                    rejection.as_str(),
                )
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
                ("search_tool", "SearchTool") => {
                    // Match the private discovery receipt without showing server names or definitions.
                    let result = field(&raw["content"])?;
                    let summary = yiwocode_protocol::checked_json(result.as_bytes())?;
                    let entries = match (summary.get("results"), summary.get("matches")) {
                        (Some(results), None) => results,
                        (None, Some(matches))
                            if summary["mode"] == "search"
                                && summary["pattern"] == input["query"] =>
                        {
                            matches
                        }
                        _ => return Err(GrokError::Protocol),
                    }
                    .as_array()
                    .ok_or(GrokError::Protocol)?;
                    if raw["result_count"].as_u64() != Some(entries.len() as u64) {
                        return Err(GrokError::Protocol);
                    }
                    (ToolStage::Completed(None), String::new(), result)
                }
                ("list_dir", "ListDir") => {
                    let result = &raw["Content"];
                    let requested =
                        std::path::Path::new(cwd).join(field(&input["target_directory"])?);
                    if requested != std::path::Path::new(field(&result["absolute_root_path"])?) {
                        return Err(GrokError::Protocol);
                    }
                    (
                        ToolStage::Completed(None),
                        String::new(),
                        field(&result["content"])?,
                    )
                }
                ("grep", "GrepSearch") => {
                    if !matches!(raw["exit_code"].as_i64(), Some(0 | 1))
                        || !raw["stderr"].as_array().is_some_and(Vec::is_empty)
                    {
                        return Err(GrokError::Protocol);
                    }
                    decoded = Zeroizing::new(
                        raw["stdout"]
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
                    let text = std::str::from_utf8(&decoded).map_err(|_| GrokError::Protocol)?;
                    let output = if text.is_empty()
                        && raw["file_matches"]
                            .as_array()
                            .is_some_and(|a| !a.is_empty())
                    {
                        matches = grep_lines(raw, &input, cwd)?;
                        matches.as_str()
                    } else {
                        text
                    };
                    (ToolStage::Completed(None), String::new(), output)
                }
                ("todo_write", "Todo") => {
                    let result = &raw["TodosUpdated"];
                    let entries = &result["todos"];
                    if !entries.is_array() {
                        return Err(GrokError::Protocol);
                    }
                    self.plan = Some(Sha256::digest(entries.to_string()).into());
                    (
                        ToolStage::Completed(None),
                        String::new(),
                        field(&result["summary_for_prompt"])?,
                    )
                }
                ("ask_user_question", "AskUserQuestion") => {
                    let message = field(&raw["UserAnswered"]["message"])?;
                    if !message.starts_with(
                        "No user is available to answer questions in this non-interactive session.",
                    ) || block(v)?["content"]["text"] != message
                    {
                        return Err(GrokError::Protocol);
                    }
                    (
                        ToolStage::Failed,
                        "No interactive answer. Include your choice in the next message.".into(),
                        message,
                    )
                }
                ("web_fetch", "WebFetch") => {
                    let page = &raw["Content"];
                    let content = field(&page["content"])?;
                    if !field(&page["url"])?.starts_with("https://")
                        || !field(&input["url"])?.starts_with("https://")
                        || !matches!(page["status_code"].as_u64(), Some(200..=299))
                        || content.is_empty()
                        || block(v)?["content"]["text"] != content
                    {
                        return Err(GrokError::Protocol);
                    }
                    (ToolStage::Completed(None), String::new(), content)
                }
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

// Agent-host content searches put lines in file_matches and leave
// stdout empty. Bind their native workspace representation to the
// history receipt without exposing source lines on the tool card.
fn grep_lines(raw: &Value, input: &Value, cwd: &str) -> Result<Zeroizing<String>> {
    use std::{fmt::Write, path::Path};
    if raw["exit_code"] != 0 || input["output_mode"] != "content" {
        return Err(GrokError::Protocol);
    }
    let mut output = Zeroizing::new(String::new());
    let mut count = 0_u64;
    for item in raw["file_matches"].as_array().ok_or(GrokError::Protocol)? {
        let absolute = field(&item["path"])?;
        let relative = Path::new(absolute)
            .strip_prefix(cwd)
            .ok()
            .and_then(Path::to_str)
            .filter(|s| {
                !s.is_empty()
                    && !s.chars().any(char::is_control)
                    && Path::new(s)
                        .components()
                        .all(|p| matches!(p, std::path::Component::Normal(_)))
            })
            .ok_or(GrokError::Protocol)?;
        if !output.is_empty() {
            output.push('\n');
        }
        if input["path"] != absolute {
            output.push_str("./");
        }
        output.push_str(relative);
        for line in item["matches"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or(GrokError::Protocol)?
        {
            let number = line["line_number"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or(GrokError::Protocol)?;
            let body = field(&line["content"])?;
            if body.contains(['\n', '\r']) {
                return Err(GrokError::Protocol);
            }
            write!(output, "\n  {number}:{body}").map_err(|_| GrokError::Protocol)?;
            count += 1;
        }
    }
    if count == 0 || raw["match_count"] != count {
        return Err(GrokError::Protocol);
    }
    Ok(output)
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
