//! AGY reports tool steps, then reports policy denials at the turn boundary.
//! A DONE step alone cannot prove a write or a successful command.
use super::{AgyError, Result, Value};
use crate::infrastructure::coding::{Event, ToolStage};
use std::{
    collections::VecDeque,
    path::{Component, Path},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Edit,
    Write,
    Command,
}

impl Kind {
    fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "read_file" => Self::Read,
            "edit_file" => Self::Edit,
            "write_file" => Self::Write,
            "run_command" => Self::Command,
            _ => return Err(AgyError::Unsupported),
        })
    }
    fn label(self) -> &'static str {
        match self {
            Self::Read => "Read file",
            Self::Edit => "Edit file",
            Self::Write => "Write file",
            Self::Command => "Command",
        }
    }
    fn action(self) -> &'static str {
        match self {
            Self::Read => "read_file",
            Self::Edit | Self::Write => "write_file",
            Self::Command => "command",
        }
    }
}

struct Pending {
    index: u64,
    ordinal: u16,
    kind: Kind,
    args: Zeroizing<Vec<u8>>,
}

struct Receipt {
    ordinal: u16,
    kind: Kind,
    error: bool,
    path: Option<String>,
}

#[derive(Default)]
pub(super) struct Tools {
    available: Vec<Kind>,
    active: Option<Pending>,
    started: u16,
    receipts: Vec<Receipt>,
    pub(super) sample: Option<(String, bool)>,
    pub(super) events: VecDeque<Event>,
    pub(super) denied: bool,
}

fn field(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .ok_or(AgyError::Protocol)
}

fn display(text: &str, cwd: &str) -> String {
    let redacted = Zeroizing::new(text.replace(cwd, "."));
    let mut output = String::new();
    for ch in redacted.chars() {
        if output.len() >= 16000 {
            output.push_str("\n[output truncated]");
            break;
        }
        if ch == '\n' || crate::domain::native::safe_label(ch.encode_utf8(&mut [0; 4])) {
            output.push(ch);
        } else {
            output.extend(ch.escape_unicode());
        }
    }
    output
}

fn relative(path: &str, cwd: &str) -> String {
    let raw = Path::new(path);
    let path = raw.strip_prefix(cwd).unwrap_or(raw);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return "[outside workspace]".into();
    }
    Value::from(path.to_string_lossy().as_ref()).to_string()
}

fn checked_path(path: &str, cwd: &str) -> Option<String> {
    let root = Path::new(cwd);
    let input = Path::new(path);
    let rel = input
        .strip_prefix(root)
        .ok()?
        .to_str()?
        .replace(std::path::MAIN_SEPARATOR, "/");
    (root.join(&rel).as_os_str() == input.as_os_str()
        && crate::domain::workspace::valid_path(&rel)
        && crate::domain::native::safe_label(&rel)
        && rel.split('/').all(|v| !v.starts_with('.') && v.trim() == v))
    .then_some(rel)
}

fn command_exit(output: &str) -> Result<i32> {
    let digits = output
        .lines()
        .next()
        .and_then(|s| s.strip_prefix("Command exited with code "))
        .and_then(|s| s.strip_suffix('.'))
        .ok_or(AgyError::Protocol)?;
    digits
        .parse::<i32>()
        .ok()
        .filter(|n| n.to_string() == digits)
        .ok_or(AgyError::Protocol)
}

impl Tools {
    pub(super) fn inventory(&self) -> Vec<&'static str> {
        self.available
            .iter()
            .map(|kind| match kind {
                Kind::Read => "tools.read",
                Kind::Edit => "tools.edit",
                Kind::Write => "tools.write",
                Kind::Command => "tools.shell",
            })
            .collect()
    }

    pub(super) fn discover(&mut self, tools: &[Value]) {
        // The init list uses agent function names. Step names instead
        // describe the resulting operation in the stream-json protocol.
        for (name, kind) in [
            ("view_file", Kind::Read),
            ("write_to_file", Kind::Write),
            ("replace_file_content", Kind::Edit),
            ("multi_replace_file_content", Kind::Edit),
            ("run_command", Kind::Command),
        ] {
            if tools.iter().any(|v| v == name) && !self.available.contains(&kind) {
                self.available.push(kind);
            }
        }
    }

    pub(super) fn active(&self) -> Option<u64> {
        self.active.as_ref().map(|t| t.index)
    }

    pub(super) fn update(&mut self, step: &Value, index: u64, cwd: &str) -> Result<bool> {
        let info = &step["tool_info"];
        let name = field(&step["tool_name"])?;
        let kind = Kind::parse(name)?;
        let params = &info["parameters"];
        if info["name"] != name
            || !self.available.contains(&kind)
            || !step["text_delta"].is_null()
            || !params.is_object()
        {
            return Err(AgyError::Protocol);
        }
        let args = Zeroizing::new(serde_json::to_vec(params)?);
        if step["state"] == "ACTIVE" {
            if self.active.is_some() || !info["error"].is_null() || !info["output"].is_null() {
                return Err(AgyError::Protocol);
            }
            let text = if kind == Kind::Command {
                format!("$ {}\n", display(field(&params["CommandLine"])?, cwd))
            } else {
                format!("{}\n", relative(field(&params["Path"])?, cwd))
            };
            self.started = self
                .started
                .checked_add(1)
                .filter(|v| *v <= 256)
                .ok_or(AgyError::Limit)?;
            let ordinal = self.started;
            self.active = Some(Pending {
                index,
                ordinal,
                kind,
                args,
            });
            self.events.push_back(Event::Tool {
                ordinal,
                stage: ToolStage::Started(kind.label()),
                text,
            });
            return Ok(false);
        }
        let prior = self.active.take().ok_or(AgyError::Protocol)?;
        let error = step["state"] == "ERROR";
        if prior.index != index
            || prior.kind != kind
            || prior.args != args
            || (!error && step["state"] != "DONE")
            || error != info["error"].is_object()
            || (!error && !info["error"].is_null())
        {
            return Err(AgyError::Protocol);
        }
        let output = match &info["output"] {
            Value::Null => String::new(),
            Value::String(text) if text.len() <= 65536 => text.replace("\r\n", "\n"),
            _ => return Err(AgyError::Protocol),
        };
        let path = params["Path"]
            .as_str()
            .and_then(|path| checked_path(path, cwd));
        if !error && !output.is_empty() && matches!(kind, Kind::Read | Kind::Command) {
            let code = if kind == Kind::Command {
                Some(command_exit(&output)?)
            } else {
                self.sample = path.map(|p| (p, false));
                None
            };
            self.events.push_back(Event::Tool {
                ordinal: prior.ordinal,
                stage: ToolStage::Completed(code),
                text: display(&output, cwd),
            });
        } else {
            if !error && matches!(kind, Kind::Edit | Kind::Write) {
                self.sample = path.clone().map(|p| (p, true));
            }
            self.receipts.push(Receipt {
                ordinal: prior.ordinal,
                kind,
                error,
                path,
            });
        }
        Ok(true)
    }

    pub(super) fn finish(&mut self, result: &Value) -> Result<()> {
        if self.active.is_some() {
            return Err(AgyError::Protocol);
        }
        let mut denied = Vec::new();
        if !result["denied_actions"].is_null() {
            for item in result["denied_actions"]
                .as_array()
                .ok_or(AgyError::Protocol)?
            {
                let action = field(&item["action"])?;
                field(&item["display_name"])?;
                if denied.iter().filter(|&&a| a == action).count()
                    >= self
                        .receipts
                        .iter()
                        .filter(|r| r.kind.action() == action)
                        .count()
                {
                    return Err(AgyError::Protocol);
                }
                denied.push(action);
            }
        }
        self.denied = !denied.is_empty();
        let receipts = std::mem::take(&mut self.receipts);
        for r in &receipts {
            // No step ID accompanies a denial. Never label an ambiguous
            // same-action receipt as an authorized effect.
            let count = denied.iter().filter(|&&a| a == r.kind.action()).count();
            let (stage, text) = if count > 0
                && count
                    == receipts
                        .iter()
                        .filter(|item| item.kind.action() == r.kind.action())
                        .count()
            {
                (
                    ToolStage::Failed,
                    String::from(
                        "AGY policy denied an action of this type. Check the host permissions and worktree before a new request.",
                    ),
                )
            } else if r.error {
                (
                    ToolStage::Failed,
                    String::from(
                        "AGY tool failed. Check host permissions and the worktree before continuing.",
                    ),
                )
            } else if count > 0 {
                // Leave this item open. Both clients show an unknown outcome
                // when the turn ends without a matching terminal tool event.
                (
                    ToolStage::Output,
                    String::from(
                        "AGY denied an action of this type without identifying the step. Check actual effects before retrying.",
                    ),
                )
            } else if r.kind == Kind::Command {
                return Err(AgyError::Protocol);
            } else if matches!(r.kind, Kind::Edit | Kind::Write)
                && let Some(path) = &r.path
            {
                (
                    ToolStage::Reported(path.clone()),
                    String::from("AGY reported this path. Review the worktree for actual changes."),
                )
            } else {
                (ToolStage::Completed(None), String::new())
            };
            self.events.push_back(Event::Tool {
                ordinal: r.ordinal,
                stage,
                text,
            });
        }
        Ok(())
    }
}

#[test]
fn agy_observations_do_not_leak_control_codes_or_unverified_paths() {
    let text = display("/work/a\r\n\u{1b}\u{202e}", "/work");
    assert!(text.starts_with("./a"));
    assert!(!text.contains(['\r', '\u{1b}', '\u{202e}']));
    assert!(display(&"x".repeat(65536), "/work").len() < 16384);
    for path in [
        "/work/../file",
        "/elsewhere/file",
        "/work/.git/file",
        "/work/sub//file",
    ] {
        assert!(checked_path(path, "/work").is_none());
    }
}
