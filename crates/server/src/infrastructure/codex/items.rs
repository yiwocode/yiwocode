//! Correlation for the supported projection of v2 items and server requests.
use super::*;
use sha2::{Digest, Sha256};

#[derive(PartialEq, Eq)]
pub(super) enum Kind {
    Message,
    AsyncQuestion(Zeroizing<[u8; 32]>),
    Observation(u16, Zeroizing<[u8; 32]>),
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
    position: usize,
    kind: Kind,
    text: Zeroizing<String>,
    decision: Decision,
}

// The parsed object's keys are sorted by serde_json. Include the item ID and
// all fields, without retaining a second copy of text, tool inputs or history.
fn fingerprint(value: &Value) -> Result<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(serde_json::to_vec(value).map_err(CodexError::Encode)?);
    Ok(Zeroizing::new(Sha256::digest(bytes.as_slice()).into()))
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
    /// Check a previously closed tool on this exact thread. Only full
    /// resumed records supply evidence. No decision ticket can be restored.
    pub fn resumed_decline(&self, thread: &str, turn: &str, item: &str) -> bool {
        self.thread == thread && self.history.get(turn).is_some_and(|ids| ids.contains(item))
    }

    pub(super) fn restore(&mut self, turns: &Value) -> Result<()> {
        for turn in turns.as_array().ok_or(CodexError::Protocol)? {
            let turn_id = id(&turn["id"])?;
            if self.history.contains_key(turn_id)
                || (!turn["error"].is_null()
                    && (turn["status"] == "completed" || !turn["error"]["message"].is_string()))
                || !matches!(
                    turn["status"].as_str(),
                    Some("completed" | "interrupted" | "failed")
                )
            {
                return Err(CodexError::Protocol);
            }
            let items = turn["items"].as_array().ok_or(CodexError::Protocol)?;
            let mut declined = HashSet::new();
            match turn.get("itemsView") {
                Some(v) if v == "summary" || (v == "notLoaded" && items.is_empty()) => {}
                Some(v) if v != "full" => return Err(CodexError::Protocol),
                _ => {
                    let mut seen = HashSet::new();
                    for item in items {
                        let key = id(&item["id"])?;
                        if !seen.insert(key) {
                            return Err(CodexError::Protocol);
                        }
                        if matches!(kind(item)?, Kind::Command | Kind::File) {
                            match item["status"].as_str() {
                                Some("declined") => {
                                    declined.insert(key.to_owned());
                                }
                                Some("completed" | "failed") => {}
                                _ => return Err(CodexError::Protocol),
                            }
                        }
                    }
                }
            }
            self.history.insert(turn_id.to_owned(), declined);
        }
        Ok(())
    }

    pub(super) fn can_decline(&self) -> bool {
        self.items
            .values()
            .any(|item| item.decision == Decision::Pending)
    }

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
            "thread/tokenUsage/updated" => {
                self.update_usage(&p["tokenUsage"])?;
                Ok(None)
            }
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
        self.open_kind(value, kind(value)?)
    }

    fn open_kind(&mut self, value: &Value, kind: Kind) -> Result<Option<CodexEvent>> {
        if self.items.len() >= 32 || self.seen.len() >= 256 {
            return Err(CodexError::Limit);
        }
        let name = id(&value["id"])?;
        if !self.seen.insert(name.into()) {
            return Err(CodexError::Protocol);
        }
        if matches!(kind, Kind::Message | Kind::AsyncQuestion(_))
            && self
                .items
                .values()
                .any(|i| matches!(i.kind, Kind::Message | Kind::AsyncQuestion(_)))
        {
            return Err(CodexError::Protocol);
        }
        let event = match kind {
            Kind::Message => {
                if value["text"] != "" {
                    return Err(CodexError::Protocol);
                }
                Some(CodexEvent::Stream(StreamEvent::MessageStarted))
            }
            Kind::Command | Kind::File if value["status"] != "inProgress" => {
                return Err(CodexError::Protocol);
            }
            _ => None,
        };
        let position = self.completed.len();
        self.completed.push(None);
        self.items.insert(
            name.into(),
            Item {
                position,
                kind,
                text: Zeroizing::default(),
                decision: Decision::None,
            },
        );
        Ok(event)
    }

    // Some live models publish the complete question on both item frames,
    // with no RPC ticket. Keep it out of the text stream and reconcile the
    // original item while the supervisor interrupts this exact turn.
    pub(super) fn async_question(&mut self, method: &str, p: &Value) -> Result<bool> {
        let item = &p["item"];
        let questions = item["questions"].as_array().ok_or(CodexError::Protocol)?;
        if questions.is_empty()
            || !item["text"].is_string()
            || questions.iter().any(|q| {
                !q["title"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || !(q["options"].is_null()
                        || q["options"]
                            .as_array()
                            .is_some_and(|a| a.iter().all(Value::is_string)))
            })
        {
            return Err(CodexError::Protocol);
        }
        let signature = Kind::AsyncQuestion(fingerprint(&json!([
            item["text"],
            item["phase"],
            questions
        ]))?);
        match method {
            "item/started" if p["startedAtMs"].is_i64() => {
                self.open_kind(item, signature)?;
                Ok(true)
            }
            "item/completed" if p["completedAtMs"].is_i64() => {
                let entry = self
                    .items
                    .remove(id(&item["id"])?)
                    .ok_or(CodexError::Protocol)?;
                if entry.kind != signature {
                    return Err(CodexError::Protocol);
                }
                self.completed[entry.position] = Some(fingerprint(item)?);
                Ok(false)
            }
            _ => Err(CodexError::Protocol),
        }
    }

    // A live display item has no decision ticket. Correlate the full
    // identity at both edges without extending read-only replay support.
    pub(super) fn observation(&mut self, item: &Value, start: Option<u16>) -> Result<u16> {
        // Real v2 items gain an inner completedAtMs on completion. Bind
        // the immutable fields here and the complete final item below.
        let signature = fingerprint(&json!([
            item["type"],
            item["path"],
            item["tool"],
            item["senderThreadId"],
            item["server"],
            if item["type"] == "sleep" {
                &item["durationMs"]
            } else {
                &Value::Null
            },
            item["startedAtMs"]
        ]))?;
        if let Some(ordinal) = start {
            self.open_kind(item, Kind::Observation(ordinal, signature))?;
            return Ok(ordinal);
        }
        let entry = self
            .items
            .remove(id(&item["id"])?)
            .ok_or(CodexError::Protocol)?;
        let Kind::Observation(ordinal, expected) = entry.kind else {
            return Err(CodexError::Protocol);
        };
        if signature != expected {
            return Err(CodexError::Protocol);
        }
        self.completed[entry.position] = Some(fingerprint(item)?);
        Ok(ordinal)
    }

    fn complete(&mut self, value: &Value) -> Result<Option<CodexEvent>> {
        let item = self
            .items
            .remove(id(&value["id"])?)
            .ok_or(CodexError::Protocol)?;
        if item.kind != kind(value)? {
            return Err(CodexError::Protocol);
        }
        let event = match item.kind {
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
        }?;
        self.completed[item.position] = Some(fingerprint(value)?);
        Ok(event)
    }

    // Called only after the supervised writable adapter validates the tool
    // result. The replay adapter above still accepts only confirmed declines.
    pub(super) fn close_live_tool(&mut self, value: &Value) -> Result<()> {
        let item = self
            .items
            .remove(id(&value["id"])?)
            .ok_or(CodexError::Protocol)?;
        if !matches!(item.kind, Kind::Command | Kind::File) || item.kind != kind(value)? {
            return Err(CodexError::Protocol);
        }
        self.completed[item.position] = Some(fingerprint(value)?);
        Ok(())
    }

    // Terminal items only corroborate notifications. Never dispatch their
    // text or tool decisions again. A summary can omit intermediate items.
    fn reconcile(&self, turn: &Value) -> Result<()> {
        let items = turn["items"].as_array().ok_or(CodexError::Protocol)?;
        match turn.get("itemsView") {
            None if items.is_empty() => return Ok(()),
            Some(v) if v == "notLoaded" && items.is_empty() => return Ok(()),
            Some(v) if v == "summary" => {}
            view if view.is_none_or(|v| v == "full") && items.len() == self.completed.len() => {}
            _ => return Err(CodexError::Protocol),
        }
        let mut seen = self.completed.iter().flatten();
        for value in items {
            let expected = fingerprint(value)?;
            if !seen.any(|record| record == &expected) {
                return Err(CodexError::Protocol);
            }
        }
        Ok(())
    }

    fn finish(&mut self, turn: &Value) -> Result<Option<CodexEvent>> {
        if turn["id"] != self.turn {
            return Err(CodexError::Protocol);
        }
        self.reconcile(turn)?;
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
