//! Item-scoped command and patch projections. Original JSON-RPC identifiers
//! and the right to answer a request never leave this process owner.
use super::*;
use crate::infrastructure::coding::ToolStage;
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
pub(super) struct Tools {
    items: HashMap<String, Tool>,
    seen: HashSet<String>,
    pending: HashMap<u64, Ticket>,
    started: u16,
    reported_proposal: bool,
    reported_cancel: bool,
}

struct Tool {
    command: Option<(String, String)>,
    changes: String,
    // Proposals get an ordinal only when the native item actually starts.
    ordinal: Option<u16>,
    streamed_newline: Option<bool>,
    decision: Option<bool>,
}

struct Ticket {
    id: Value,
    item: String,
    request: Request,
}

enum Request {
    Approval {
        allow: bool,
        sent: Option<bool>,
        refusal: &'static str,
    },
    Question(questions::Questions),
    // Closed by a native decline during interruption. The RPC ID may
    // still receive a resolution, but can never receive a decision.
    Interrupted,
}

fn field(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(CodexError::Protocol.into())
}

// Display controls literally so they cannot change the apparent operation.
pub(super) fn visible(text: &str) -> String {
    let mut value = String::with_capacity(text.len());
    for c in text.chars() {
        if safe_label(c.encode_utf8(&mut [0; 4])) || matches!(c, '\n' | '\t') {
            value.push(c);
        } else {
            value.extend(c.escape_unicode());
        }
    }
    value
}

fn changes(item: &Value) -> Result<String> {
    let mut files = String::new();
    for change in item["changes"].as_array().ok_or(CodexError::Protocol)? {
        let kind = field(&change["kind"]["type"])?;
        let path = field(&change["path"])?;
        files.push_str(&format!("{kind} {path}"));
        if let Some(target) = change["kind"]["movePath"].as_str() {
            files.push_str(&format!(" → {target}"));
        }
        files.push('\n');
        files.push_str(change["diff"].as_str().ok_or(CodexError::Protocol)?);
        files.push('\n');
    }
    Ok(files)
}

impl Tools {
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty() || self.items.values().any(|item| item.ordinal.is_none())
    }

    pub(super) fn request(
        &mut self,
        method: &str,
        id: &Value,
        p: &Value,
        cwd: &str,
        adapter: &mut Codex,
    ) -> Result<Event> {
        if !(id.is_i64() || id.as_str().is_some_and(identifier))
            || !self.seen.insert(id.to_string())
            || self.seen.len() > 256
        {
            return Err(CodexError::Protocol.into());
        }
        let item = field(&p["itemId"])?;
        if !identifier(item) || self.pending.values().any(|t| t.item == item) {
            return Err(CodexError::Protocol.into());
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        if method == "item/tool/requestUserInput" {
            // Native questions have no item/started notification. Reserve
            // their item ID without inventing a tool or a completed item.
            if self.items.contains_key(item)
                || adapter.seen.len() >= 256
                || !adapter.seen.insert(item.into())
            {
                return Err(CodexError::Protocol.into());
            }
            let (questions, event) = questions::Questions::parse(key, p)?;
            self.pending.insert(
                key,
                Ticket {
                    id: id.clone(),
                    item: item.into(),
                    request: Request::Question(questions),
                },
            );
            return Ok(event);
        }
        if !p["startedAtMs"].is_i64() {
            return Err(CodexError::Protocol.into());
        }
        // A proposed command is not evidence that execution started. Its
        // approval RPC is authoritative for the exact command and directory.
        // Never resurrect a completed item or manufacture a file patch.
        if !self.items.contains_key(item) {
            if method != "item/commandExecution/requestApproval"
                || adapter.seen.contains(item)
                || self.items.len() >= 32
                || adapter.seen.len() >= 256
                || !p["approvalId"].is_null()
                || !p["networkApprovalContext"].is_null()
                || p.get("kind").is_some_and(|k| k != "command")
            {
                return Err(CodexError::Protocol.into());
            }
            let command = field(&p["command"])?;
            let location = field(&p["cwd"])?;
            self.items.insert(
                item.into(),
                Tool {
                    command: Some((command.into(), location.into())),
                    changes: String::new(),
                    ordinal: None,
                    streamed_newline: None,
                    decision: None,
                },
            );
            if !self.reported_proposal {
                diagnostic("command proposal received before item start");
                self.reported_proposal = true;
            }
        }
        let tool = self.items.get(item).ok_or(CodexError::Protocol)?;
        let choices = p.get("availableDecisions").filter(|v| !v.is_null());
        let accepts = |choice: &str| {
            choices.is_none_or(|v| v.as_array().is_some_and(|a| a.iter().any(|v| v == choice)))
        };
        // Pinned 0.179.0 commonly offers accept and cancel, optionally
        // interleaved with persistent policy amendments. Prefer a native
        // decline when present and never select a policy amendment.
        let refusal = if accepts("decline") {
            "decline"
        } else if accepts("cancel") {
            if !self.reported_cancel {
                diagnostic("native refusal requires turn cancellation");
                self.reported_cancel = true;
            }
            "cancel"
        } else {
            return Err(Error::NoRefusal);
        };
        let (mut detail, allow) = match (method, &tool.command) {
            ("item/commandExecution/requestApproval", Some((started, location))) => {
                let command = p["command"].as_str().unwrap_or(started);
                let at = p["cwd"].as_str().unwrap_or(location);
                let kind = match p.get("kind") {
                    None => "command",
                    Some(kind) => field(kind)?,
                };
                let allow = kind == "command"
                    && accepts("accept")
                    && (p["environmentId"].is_null() || p["environmentId"] == "local")
                    && tool.decision.is_none()
                    && at == cwd
                    && location == cwd
                    && p["cwd"] == at
                    && p["command"] == started.as_str()
                    && p["approvalId"].is_null()
                    && p["additionalPermissions"].is_null()
                    && p["networkApprovalContext"].is_null()
                    && p["proposedNetworkPolicyAmendments"].is_null()
                    && p["grantRoot"].is_null()
                    && p["sandboxPermissions"].is_null();
                (format!("Codex · {kind}\n{at}\n{command}"), allow)
            }
            // Native in-scope patches already run inside the workspace policy.
            // An explicit file grant could enlarge that policy.
            ("item/fileChange/requestApproval", None) => (
                format!("Codex · file change\n{cwd}\n{}", tool.changes),
                false,
            ),
            _ => return Err(CodexError::Unsupported.into()),
        };
        if let Some(reason) = p["reason"].as_str() {
            detail.push_str(&format!("\n{reason}"));
        }
        for field in [
            "networkApprovalContext",
            "additionalPermissions",
            "grantRoot",
        ] {
            if !p[field].is_null() {
                detail.push_str(&format!("\n{field} {}", p[field]));
            }
        }
        detail.push_str(if allow {
            "\nRun once. This command may change workspace files."
        } else {
            "\nOutside the permitted operation. Decline only."
        });
        if refusal == "cancel" {
            detail.insert_str(0, "Declining also stops this turn.\n");
        }
        let detail = visible(&detail);
        if detail.chars().count() > 16384 {
            return Err(CodexError::Limit.into());
        }
        self.pending.insert(
            key,
            Ticket {
                id: id.clone(),
                item: item.into(),
                request: Request::Approval {
                    allow,
                    sent: None,
                    refusal,
                },
            },
        );
        Ok(Event::Approval { key, detail, allow })
    }

    pub(super) fn decision(&mut self, key: u64, allow: bool) -> Result<Zeroizing<Vec<u8>>> {
        let ticket = self.pending.get_mut(&key).ok_or(CodexError::State)?;
        let Request::Approval {
            allow: permitted,
            sent,
            refusal,
        } = &mut ticket.request
        else {
            return Err(CodexError::State.into());
        };
        if sent.is_some() || (allow && !*permitted) {
            return Err(CodexError::State.into());
        }
        let decision = if allow { "accept" } else { *refusal };
        let reply = line(json!({"id":ticket.id,"result":{"decision":decision}}))?;
        *sent = Some(allow);
        Ok(reply)
    }

    pub(super) fn answer(&mut self, key: u64, value: &str) -> Result<Zeroizing<Vec<u8>>> {
        let ticket = self.pending.get_mut(&key).ok_or(CodexError::State)?;
        let Request::Question(questions) = &mut ticket.request else {
            return Err(CodexError::State.into());
        };
        questions.answer(&ticket.id, value)
    }

    pub(super) fn resolved(&mut self, id: &Value) -> Result<Event> {
        let key = self
            .pending
            .iter()
            .find(|(_, t)| t.id == *id)
            .map(|(k, _)| *k)
            .ok_or(CodexError::Protocol)?;
        let ticket = self.pending.remove(&key).ok_or(CodexError::Protocol)?;
        if let Request::Approval { sent, .. } = ticket.request {
            let tool = self
                .items
                .get_mut(&ticket.item)
                .ok_or(CodexError::Protocol)?;
            tool.decision = Some(sent.unwrap_or(false));
        }
        Ok(Event::Resolved(key))
    }

    pub(super) fn handles(&self, method: &str, p: &Value) -> Result<bool> {
        let item = &p["item"];
        let tool = matches!(
            item["type"].as_str(),
            Some("commandExecution" | "fileChange")
        );
        if !tool
            && item["id"]
                .as_str()
                .is_some_and(|id| self.items.contains_key(id))
        {
            return Err(CodexError::Protocol.into());
        }
        Ok(method == "item/commandExecution/outputDelta" || tool)
    }

    pub(super) fn update(
        &mut self,
        adapter: &mut Codex,
        method: &str,
        p: &Value,
        interrupting: bool,
    ) -> Result<Option<Event>> {
        if method == "item/commandExecution/outputDelta" {
            let tool = self
                .items
                .get_mut(field(&p["itemId"])?)
                .filter(|t| t.command.is_some())
                .ok_or(CodexError::Protocol)?;
            let ordinal = tool.ordinal.ok_or(CodexError::Protocol)?;
            let delta = field(&p["delta"])?;
            tool.streamed_newline = Some(delta.ends_with('\n'));
            return Ok(Some(Event::Tool {
                ordinal,
                stage: ToolStage::Output,
                text: delta.into(),
            }));
        }
        let item = &p["item"];
        let id = field(&item["id"])?;
        if method == "item/started" {
            adapter.notify(method, p)?;
            let (command, changes, name, text) = if item["type"] == "commandExecution" {
                let cmd = field(&item["command"])?;
                let cwd = field(&item["cwd"])?;
                (
                    Some((cmd.into(), cwd.into())),
                    String::new(),
                    "Command",
                    format!("{cwd}\n$ {cmd}\n"),
                )
            } else {
                (
                    None,
                    changes(item)?,
                    "File change",
                    String::from("Applying file changes\n"),
                )
            };
            // The adapter admits at most 256 distinct items per turn.
            self.started += 1;
            if let Some(tool) = self.items.get_mut(id) {
                if tool.ordinal.is_some() || tool.command != command {
                    return Err(CodexError::Protocol.into());
                }
                tool.ordinal = Some(self.started);
            } else {
                self.items.insert(
                    id.into(),
                    Tool {
                        command,
                        changes,
                        ordinal: Some(self.started),
                        streamed_newline: None,
                        decision: None,
                    },
                );
            }
            return Ok(Some(Event::Tool {
                ordinal: self.started,
                stage: ToolStage::Started(name),
                text,
            }));
        }
        if method != "item/completed" || !p["completedAtMs"].is_i64() {
            return Err(CodexError::Protocol.into());
        }
        let tool = self.items.remove(id).ok_or(CodexError::Protocol)?;
        let ordinal = tool.ordinal.ok_or(CodexError::Protocol)?;
        let status = field(&item["status"])?;
        if !matches!(status, "completed" | "failed" | "declined")
            || (tool.decision == Some(false) && status == "completed")
        {
            return Err(CodexError::Protocol.into());
        }
        if let Some((command, cwd)) = &tool.command
            && (item["command"] != command.as_str() || item["cwd"] != cwd.as_str())
        {
            return Err(CodexError::Protocol.into());
        }
        if let Some(ticket) = self.pending.values_mut().find(|t| t.item == id) {
            // Codex 0.179.0 can end an unanswered command as declined on
            // interrupt without serverRequest/resolved. Keep its ticket
            // pending so this alone cannot confirm a successful turn.
            if !interrupting
                || !matches!(ticket.request, Request::Approval { sent: None, .. })
                || tool.command.is_none()
                || status != "declined"
                || tool.streamed_newline.is_some()
                || !item["processId"].is_null()
                || !item["exitCode"].is_null()
                || !(item["aggregatedOutput"].is_null() || item["aggregatedOutput"] == "")
            {
                return Err(CodexError::Protocol.into());
            }
            ticket.request = Request::Interrupted;
        }
        let mut text = String::new();
        let mut exit = None;
        if tool.command.is_some() {
            if !item["exitCode"].is_null() {
                exit = Some(
                    item["exitCode"]
                        .as_i64()
                        .and_then(|n| i32::try_from(n).ok())
                        .ok_or(CodexError::Protocol)?,
                );
            }
            // Only use the aggregate when the peer sent no output deltas.
            // Preserve native chunk boundaries and separate the status line.
            if tool.streamed_newline.is_none()
                && let Some(output) = item["aggregatedOutput"].as_str()
            {
                text.push_str(output);
            }
            if tool.streamed_newline == Some(false) || (!text.is_empty() && !text.ends_with('\n')) {
                text.push('\n');
            }
            text.push_str("Command ");
        } else {
            text.push_str("File change ");
        }
        text.push_str(status);
        if let Some(code) = exit {
            text.push_str(&format!(" · exit {code}"));
        }
        adapter.close_live_tool(item)?;
        let stage = if status == "completed" {
            ToolStage::Completed(exit)
        } else {
            ToolStage::Failed
        };
        Ok(Some(Event::Tool {
            ordinal,
            stage,
            text,
        }))
    }
}
