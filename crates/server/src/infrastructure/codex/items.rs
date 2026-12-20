//! Correlation for the supported projection of v2 items and server requests.
use super::*;

#[derive(PartialEq, Eq)]
pub(super) enum Kind {
    Message,
    User,
    Reasoning,
    Command,
    File,
}

#[derive(PartialEq, Eq)]
enum Decision {
    None,
    Pending,
    Sent,
    Resolved(CodexApproval),
    Withdrawn,
}

pub(super) struct Item {
    kind: Kind,
    text: Zeroizing<String>,
    decision: Decision,
}

fn id(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| identifier(s))
        .ok_or(CodexError::Protocol)
}

fn request_key(value: &Value) -> Result<String> {
    if !value.is_i64() {
        id(value)?;
    }
    Ok(value.to_string())
}

fn kind(item: &Value) -> Result<Kind> {
    match item["type"].as_str() {
        Some("agentMessage") if item["text"].is_string() => Ok(Kind::Message),
        Some("userMessage") if item["content"].is_array() => Ok(Kind::User),
        Some("reasoning") => Ok(Kind::Reasoning),
        Some("commandExecution")
            if item["command"].is_string()
                && item["cwd"].is_string()
                && item["commandActions"].is_array() =>
        {
            Ok(Kind::Command)
        }
        Some("fileChange") if item["changes"].is_array() => Ok(Kind::File),
        _ => Err(CodexError::Unsupported),
    }
}

impl Codex {
    pub(super) fn approval(
        &mut self,
        rpc_id: &Value,
        method: &str,
        p: &Value,
    ) -> Result<Option<CodexEvent>> {
        let expected = match method {
            "item/commandExecution/requestApproval" => Kind::Command,
            "item/fileChange/requestApproval" => Kind::File,
            _ => return Err(CodexError::Unsupported),
        };
        if self.phase != Phase::Active
            || p["threadId"] != self.thread
            || p["turnId"] != self.turn
            || !p["startedAtMs"].is_i64()
        {
            return Err(CodexError::Protocol);
        }
        if let Some(options) = p.get("availableDecisions")
            && !options
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "decline"))
        {
            return Err(CodexError::Unsupported);
        }
        if !p["approvalId"].is_null() {
            id(&p["approvalId"])?;
        }
        let key = request_key(rpc_id)?;
        let name = id(&p["itemId"])?;
        let item = self.items.get_mut(name).ok_or(CodexError::Protocol)?;
        if item.kind != expected
            || item.decision != Decision::None
            || !self.requests.insert(key.clone())
        {
            return Err(CodexError::Protocol);
        }
        // The optional command attempt ID is never the JSON-RPC reply ID.
        let request = Arc::new(Request {
            id: rpc_id.clone(),
            thread: self.thread.clone(),
            turn: self.turn.clone(),
            item: name.into(),
        });
        item.decision = Decision::Pending;
        self.pending.insert(key, request.clone());
        Ok(Some(CodexEvent::Approval(CodexApproval(request))))
    }

    /// Encode exactly one denial for a live native request. The caller must
    /// reauthorize immediately before dispatch and close on any write failure.
    pub fn decline(&mut self, ticket: &CodexApproval) -> Result<Zeroizing<Vec<u8>>> {
        let r = &ticket.0;
        if self.phase != Phase::Active
            || r.thread != self.thread
            || r.turn != self.turn
            || !self
                .pending
                .get(&request_key(&r.id)?)
                .is_some_and(|v| Arc::ptr_eq(v, r))
        {
            return Err(CodexError::State);
        }
        let item = self
            .items
            .get_mut(&r.item)
            .filter(|i| i.decision == Decision::Pending)
            .ok_or(CodexError::State)?;
        let line = line(json!({"id":r.id,"result":{"decision":"decline"}}))?;
        item.decision = Decision::Sent;
        Ok(line)
    }

    pub(super) fn notify(&mut self, method: &str, p: &Value) -> Result<Option<CodexEvent>> {
        if self.phase != Phase::Active {
            return Err(CodexError::Protocol);
        }
        if method == "turn/completed" {
            return self.finish(&p["turn"]);
        }
        if method == "serverRequest/resolved" {
            let key = request_key(&p["requestId"])?;
            let r = self.pending.remove(&key).ok_or(CodexError::Protocol)?;
            let item = self.items.get_mut(&r.item).ok_or(CodexError::Protocol)?;
            let event = match item.decision {
                Decision::Pending => {
                    item.decision = Decision::Withdrawn;
                    CodexEvent::Withdrawn(CodexApproval(r))
                }
                Decision::Sent => {
                    item.decision = Decision::Resolved(CodexApproval(r.clone()));
                    CodexEvent::Resolved(CodexApproval(r))
                }
                _ => return Err(CodexError::Protocol),
            };
            return Ok(Some(event));
        }
        if p["turnId"] != self.turn {
            return Err(CodexError::Protocol);
        }
        match method {
            "item/started" if p["startedAtMs"].is_i64() => self.open(&p["item"]),
            "item/completed" if p["completedAtMs"].is_i64() => self.complete(&p["item"]),
            "item/agentMessage/delta" => {
                let item = self
                    .items
                    .get_mut(id(&p["itemId"])?)
                    .filter(|i| i.kind == Kind::Message)
                    .ok_or(CodexError::Protocol)?;
                let text = p["delta"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(CodexError::Protocol)?;
                self.remaining = self
                    .remaining
                    .checked_sub(text.len())
                    .ok_or(CodexError::Limit)?;
                item.text.push_str(text);
                Ok(Some(CodexEvent::Stream(StreamEvent::Text(text.into()))))
            }
            _ => Err(CodexError::Protocol),
        }
    }

    fn open(&mut self, value: &Value) -> Result<Option<CodexEvent>> {
        if self.items.len() >= 32 || self.seen.len() >= 256 {
            return Err(CodexError::Limit);
        }
        let name = id(&value["id"])?;
        if !self.seen.insert(name.into()) {
            return Err(CodexError::Protocol);
        }
        let kind = kind(value)?;
        let event = match kind {
            Kind::Message => {
                if value["text"] != "" || self.items.values().any(|i| i.kind == Kind::Message) {
                    return Err(CodexError::Protocol);
                }
                Some(CodexEvent::Stream(StreamEvent::MessageStarted))
            }
            Kind::Command | Kind::File if value["status"] != "inProgress" => {
                return Err(CodexError::Protocol);
            }
            _ => None,
        };
        self.items.insert(
            name.into(),
            Item {
                kind,
                text: Zeroizing::default(),
                decision: Decision::None,
            },
        );
        Ok(event)
    }

    fn complete(&mut self, value: &Value) -> Result<Option<CodexEvent>> {
        let item = self
            .items
            .remove(id(&value["id"])?)
            .ok_or(CodexError::Protocol)?;
        if item.kind != kind(value)? {
            return Err(CodexError::Protocol);
        }
        match item.kind {
            Kind::Message if value["text"] == item.text.as_str() => {
                Ok(Some(CodexEvent::Stream(StreamEvent::MessageCompleted)))
            }
            Kind::User | Kind::Reasoning => Ok(None),
            Kind::Command | Kind::File if value["status"] == "declined" => {
                let Decision::Resolved(ticket) = item.decision else {
                    return Err(CodexError::Protocol);
                };
                Ok(Some(CodexEvent::Declined(ticket)))
            }
            _ => Err(CodexError::Protocol),
        }
    }

    fn finish(&mut self, turn: &Value) -> Result<Option<CodexEvent>> {
        if turn["id"] != self.turn || !turn["items"].as_array().is_some_and(Vec::is_empty) {
            return Err(CodexError::Protocol);
        }
        let event = match turn["status"].as_str() {
            Some("completed")
                if self.pending.is_empty() && self.items.is_empty() && turn["error"].is_null() =>
            {
                StreamEvent::TurnCompleted
            }
            Some("interrupted") => StreamEvent::TurnInterrupted,
            Some("failed") => StreamEvent::TurnFailed,
            _ => return Err(CodexError::Protocol),
        };
        self.close();
        Ok(Some(CodexEvent::Stream(event)))
    }
}
