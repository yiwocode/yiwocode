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
    Mcp,
    Search,
    Workflow,
    Tasks,
    Agents,
    Subagent,
}

impl Kind {
    fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "read_file" => Self::Read,
            "edit_file" => Self::Edit,
            "write_file" => Self::Write,
            "run_command" => Self::Command,
            "call_mcp_tool" => Self::Mcp,
            "search_web" => Self::Search,
            "run_workflow" => Self::Workflow,
            "manage_task" => Self::Tasks,
            "manage_subagents" => Self::Agents,
            _ => return Err(AgyError::Unsupported),
        })
    }
    fn label(self) -> &'static str {
        match self {
            Self::Read => "Read file",
            Self::Edit => "Edit file",
            Self::Write => "Write file",
            Self::Command => "Command",
            Self::Mcp => "MCP tool",
            Self::Search => "Web search",
            Self::Workflow => "Workflow",
            Self::Tasks => "AGY tasks",
            Self::Agents => "AGY subagents",
            Self::Subagent => "Subagent request",
        }
    }
    fn action(self) -> &'static str {
        match self {
            Self::Read => "read_file",
            Self::Edit | Self::Write => "write_file",
            Self::Command | Self::Workflow => "command",
            Self::Search => "search_web",
            Self::Tasks => "manage_task",
            Self::Agents => "manage_subagents",
            Self::Subagent => "invoke_subagent",
            Self::Mcp => "mcp",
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
    child_step: Option<u64>,
    pub(super) child_notice: bool,
    started: u16,
    receipts: Vec<Receipt>,
    pub(super) sample: Option<(String, bool)>,
    pub(super) events: VecDeque<Event>,
    pub(super) fields: Option<yiwocode_protocol::native::output::Fields>,
    pub(super) format_start: Option<usize>,
    pub(super) denied: bool,
    pub(super) usage: Option<crate::infrastructure::coding::NativeTotals>,
}

fn field(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .ok_or(AgyError::Protocol)
}

use crate::infrastructure::coding::display::{checked_path, display};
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
            .filter_map(|kind| match kind {
                Kind::Read => Some("tools.read"),
                Kind::Edit => Some("tools.edit"),
                Kind::Write => Some("tools.write"),
                Kind::Command => Some("tools.shell"),
                // A native request is observable, never a client MCP grant.
                Kind::Mcp => None,
                Kind::Search => Some("tools.webSearch"),
                Kind::Workflow => Some("tools.runWorkflow"),
                Kind::Tasks => Some("tools.manageTask"),
                Kind::Agents => Some("agent.background.manage"),
                Kind::Subagent => Some("agent.delegate"),
            })
            .collect()
    }

    pub(super) fn discover(&mut self, tools: &[Value]) {
        // The init list uses agent function names. Step names instead
        // describe the resulting operation in the stream-json protocol.
        for (name, kind) in [
            ("view_file", Kind::Read),
            ("read_file", Kind::Read),
            ("write_to_file", Kind::Write),
            ("write_file", Kind::Write),
            ("replace_file_content", Kind::Edit),
            ("multi_replace_file_content", Kind::Edit),
            ("edit_file", Kind::Edit),
            ("run_command", Kind::Command),
            ("call_mcp_tool", Kind::Mcp),
            ("search_web", Kind::Search),
            ("run_workflow", Kind::Workflow),
            ("manage_task", Kind::Tasks),
            ("manage_subagents", Kind::Agents),
            ("invoke_subagent", Kind::Subagent),
        ] {
            if tools.iter().any(|v| v == name) && !self.available.contains(&kind) {
                self.available.push(kind);
            }
        }
    }

    pub(super) fn active(&self) -> Option<u64> {
        self.active.as_ref().map(|t| t.index).or(self.child_step)
    }

    // This reports the parent's request. Opaque child data cannot authorize a
    // decision or prove completion of another agent's work.
    pub(super) fn subagent(&mut self, step: &Value, index: u64) -> Result<bool> {
        if !self.available.contains(&Kind::Subagent)
            || self.active.is_some()
            || step["tool_name"] != "invoke_subagent"
            || !step["tool_info"].is_null()
            || !step["text_delta"].is_null()
            || !(step["subagent_info"].is_null() || step["subagent_info"].is_object())
        {
            return Err(AgyError::Protocol);
        }
        if step["state"] == "ACTIVE" && self.child_step.is_none() {
            self.child_step = Some(index);
            return Ok(false);
        }
        if step["state"] != "DONE" || self.child_step.take().is_some_and(|i| i != index) {
            return Err(AgyError::Protocol);
        }
        self.started = self
            .started
            .checked_add(1)
            .filter(|v| *v <= 256)
            .ok_or(AgyError::Limit)?;
        self.events.push_back(Event::Tool {
            ordinal: self.started,
            stage: ToolStage::Snapshot(Kind::Subagent.label()),
            text: "AGY reported a request. Check its response for the outcome.".into(),
        });
        self.child_notice = true;
        Ok(true)
    }

    pub(super) fn update(&mut self, step: &Value, index: u64, cwd: &str) -> Result<bool> {
        if self.child_step.is_some() {
            return Err(AgyError::Protocol);
        }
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
            } else if kind == Kind::Search {
                field(&params["query"])?;
                String::new()
            } else if kind == Kind::Workflow {
                match (&params["ScriptPath"], &params["Script"]) {
                    (Value::String(v), Value::Null) | (Value::Null, Value::String(v))
                        if !v.is_empty() => {}
                    _ => return Err(AgyError::Protocol),
                }
                String::new()
            } else if matches!(kind, Kind::Tasks | Kind::Agents) {
                field(&params["Action"])?;
                String::new()
            } else if kind == Kind::Mcp {
                field(&params["ServerName"])?;
                field(&params["ToolName"])?;
                if params.get("Arguments").is_none() {
                    return Err(AgyError::Protocol);
                }
                String::new()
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
        if self.active().is_some() {
            return Err(AgyError::Protocol);
        }
        self.child_notice = false;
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
            } else if matches!(r.kind, Kind::Command | Kind::Mcp) {
                // No verified completion contract for an MCP response.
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
