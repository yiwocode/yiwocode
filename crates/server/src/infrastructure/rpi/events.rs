//! One RPC dispatch. Only a supervised workspace may continue after tool use.
use super::{MAX_TEXT, Outcome, Phase, Result, Rpi, RpiError, StreamEvent, Value};

struct Invocation {
    name: String,
    stage: u8,
    outcome: Option<(bool, Value)>,
}

#[derive(Default)]
pub(super) struct Cycle {
    calls: std::collections::BTreeMap<String, Invocation>,
    nested: std::collections::BTreeMap<String, (String, String, bool)>,
    message: Option<Value>,
    results: Vec<Value>,
    pub(super) history: Vec<String>,
}

impl Cycle {
    fn start(&mut self, msg: &Value, text: &str) -> Result<()> {
        // Each nonempty batch must pass the live gate, which accounts for
        // individual invocations (including nested calls) across the turn.
        let mut visible = String::new();
        for part in msg["content"].as_array().ok_or(RpiError::Protocol)? {
            match part["type"].as_str() {
                Some("text") => visible.push_str(part["text"].as_str().ok_or(RpiError::Protocol)?),
                Some("thinking" | "redacted_thinking") => {}
                Some("toolCall") => {
                    let id = part["id"]
                        .as_str()
                        .filter(|id| super::identifier(id))
                        .ok_or(RpiError::Protocol)?;
                    let name = part["name"].as_str().ok_or(RpiError::Protocol)?;
                    if !matches!(
                        name,
                        "read"
                            | "write"
                            | "edit"
                            | "bash"
                            | "ls"
                            | "grep"
                            | "find"
                            | "mcp"
                            | "tool_search"
                            | "codemode"
                    ) && !(name.starts_with("mcp__") && super::identifier(name))
                        || self.calls.len() >= 16
                        || self
                            .calls
                            .insert(
                                id.into(),
                                Invocation {
                                    name: name.into(),
                                    stage: 0,
                                    outcome: None,
                                },
                            )
                            .is_some()
                    {
                        return Err(RpiError::Protocol);
                    }
                }
                _ => return Err(RpiError::Protocol),
            }
        }
        if visible != text || self.calls.is_empty() {
            return Err(RpiError::Protocol);
        }
        self.message = Some(msg.clone());
        Ok(())
    }

    fn record(&mut self, message: &Value) -> Result<()> {
        let digest = super::live::message_digest(message).ok_or(RpiError::Protocol)?;
        self.history.push(digest);
        Ok(())
    }

    // A codemode child has native execution events and its own approval,
    // but only the enclosing script has a toolResult in the conversation.
    fn child(&mut self, frame: &Value, id: &str, kind: &str) -> Result<()> {
        let parent = frame["parentToolCallId"]
            .as_str()
            .ok_or(RpiError::Protocol)?;
        let name = frame["toolName"].as_str().ok_or(RpiError::Protocol)?;
        if !self
            .calls
            .get(parent)
            .is_some_and(|c| c.stage == 1 && c.name == "codemode")
            || !super::identifier(id)
            || self.calls.contains_key(id)
            || !super::identifier(name)
        {
            return Err(RpiError::Protocol);
        }
        if kind == "tool_execution_start" && !self.nested.contains_key(id) && self.nested.len() < 64
        {
            self.nested
                .insert(id.into(), (parent.into(), name.into(), false));
            return Ok(());
        }
        let (owner, tool, done) = self.nested.get_mut(id).ok_or(RpiError::Protocol)?;
        if owner != parent || tool != name || *done {
            return Err(RpiError::Protocol);
        }
        match kind {
            "tool_execution_update" => Ok(()),
            "tool_execution_end"
                if frame["isError"].is_boolean() && frame["result"]["content"].is_array() =>
            {
                *done = true;
                Ok(())
            }
            _ => Err(RpiError::Protocol),
        }
    }

    fn observe(&mut self, frame: &Value) -> Result<bool> {
        let kind = frame["type"].as_str().ok_or(RpiError::Protocol)?;
        if kind == "turn_end" {
            if self.message.take().as_ref() != Some(&frame["message"])
                || self.calls.values().any(|call| call.stage != 4)
                || frame["toolResults"].as_array() != Some(&self.results)
            {
                return Err(RpiError::Protocol);
            }
            self.record(&frame["message"])?;
            for result in std::mem::take(&mut self.results) {
                self.record(&result)?;
            }
            self.nested.clear();
            self.calls.clear();
            return Ok(true);
        }
        let body = if matches!(kind, "message_start" | "message_end") {
            &frame["message"]
        } else {
            frame
        };
        let id = body["toolCallId"].as_str().ok_or(RpiError::Protocol)?;
        if frame.get("parentToolCallId").is_some() {
            self.child(frame, id, kind)?;
            return Ok(false);
        }
        if kind == "tool_execution_end"
            && self
                .nested
                .values()
                .any(|(parent, _, done)| parent == id && !done)
        {
            return Err(RpiError::Protocol);
        }
        let Invocation {
            name,
            stage,
            outcome,
        } = self.calls.get_mut(id).ok_or(RpiError::Protocol)?;
        if body["toolName"] != name.as_str() {
            return Err(RpiError::Protocol);
        }
        match (*stage, kind) {
            (0, "tool_execution_start") => *stage = 1,
            (1, "tool_execution_update") => {}
            (1, "tool_execution_end") if body["result"]["content"].is_array() => {
                *outcome = Some((
                    body["isError"].as_bool().ok_or(RpiError::Protocol)?,
                    body["result"]["content"].clone(),
                ));
                *stage = 2;
            }
            (2, "message_start") if body["role"] == "toolResult" => *stage = 3,
            (3, "message_end") if body["role"] == "toolResult" => {
                let (failed, content) = outcome.take().ok_or(RpiError::Protocol)?;
                if body["isError"] != failed || body["content"] != content {
                    return Err(RpiError::Protocol);
                }
                *stage = 4;
                self.results.push(body.clone());
            }
            _ => return Err(RpiError::Protocol),
        }
        Ok(false)
    }
}

impl Rpi {
    pub(super) fn continue_input(&mut self) -> Result<()> {
        if self.outcome != Some(Outcome::Stop)
            || self.abort_requested
            || self.phase != Phase::AgentEnd
        {
            return Err(RpiError::State);
        }
        self.output.push_str(&self.text);
        self.text.clear();
        self.readings.continue_round();
        self.outcome = None;
        self.phase = Phase::Continue;
        Ok(())
    }
    pub(super) fn terminal(&mut self) -> Result<StreamEvent> {
        self.phase = Phase::Verify;
        Ok(match self.outcome.ok_or(RpiError::Protocol)? {
            Outcome::Stop => StreamEvent::TurnCompleted,
            Outcome::Aborted => StreamEvent::TurnInterrupted,
            Outcome::Failed => StreamEvent::TurnFailed,
        })
    }

    fn assistant(&self, msg: &Value) -> bool {
        msg["role"] == "assistant" && msg["model"] == self.model && msg["provider"] == self.provider
    }

    pub(super) fn reconcile(&self, msg: &Value) -> Result<Outcome> {
        if !self.assistant(msg) {
            return Err(RpiError::Protocol);
        }
        let mut text = String::new();
        for item in msg["content"].as_array().ok_or(RpiError::Protocol)? {
            match item["type"].as_str() {
                Some("text") => text.push_str(item["text"].as_str().ok_or(RpiError::Protocol)?),
                Some("thinking" | "redacted_thinking") => {}
                _ => return Err(RpiError::Protocol),
            }
        }
        if text != *self.text {
            return Err(RpiError::Protocol);
        }
        match msg["stopReason"].as_str() {
            Some("stop") => Ok(Outcome::Stop),
            Some("aborted") if self.abort_requested => Ok(Outcome::Aborted),
            Some("error" | "length") => Ok(Outcome::Failed),
            _ => Err(RpiError::Protocol),
        }
    }

    pub(super) fn event(&mut self, v: &Value) -> Result<Option<StreamEvent>> {
        use StreamEvent::*;
        let msg = &v["message"];
        let mut event = None;
        match (self.phase, v["type"].as_str()) {
            (Phase::Agent, Some("agent_start")) => self.phase = Phase::Turn,
            (Phase::Turn, Some("turn_start")) => {
                self.phase = Phase::Message;
                self.readings.started();
                event = Some(TurnStarted);
            }
            (Phase::Continue, Some("turn_start")) => self.phase = Phase::Message,
            (Phase::Tools, _) => {
                if self.cycle.observe(v)? {
                    self.phase = Phase::Continue;
                }
            }
            (Phase::Message, Some("message_start" | "message_end"))
                if matches!(msg["role"].as_str(), Some("system" | "user")) =>
            {
                if self.coding && v["type"] == "message_end" && msg["role"] == "system" {
                    self.cycle.record(msg)?;
                }
            }
            (Phase::Message, Some("message_start")) if self.assistant(msg) => {
                self.phase = Phase::Streaming;
                event = Some(MessageStarted);
            }
            (Phase::Streaming, Some("message_update")) => {
                let update = &v["assistantMessageEvent"];
                for snapshot in [v.get("message"), update.get("partial")]
                    .into_iter()
                    .flatten()
                {
                    if !snapshot.is_object()
                        || snapshot.get("role").is_some_and(|v| v != "assistant")
                        || snapshot.get("model").is_some_and(|v| v != &self.model)
                        || snapshot
                            .get("provider")
                            .is_some_and(|v| v != &self.provider)
                    {
                        return Err(RpiError::Protocol);
                    }
                }
                if let Some(usage) = msg.get("usage").or_else(|| update["partial"].get("usage")) {
                    self.readings.sample(usage, true);
                }
                match update["type"].as_str() {
                    Some("text_delta") => {
                        let delta = update["delta"].as_str().ok_or(RpiError::Protocol)?;
                        if self.output.len() + self.text.len() + delta.len() > MAX_TEXT {
                            return Err(RpiError::Limit);
                        }
                        if !delta.is_empty() {
                            self.text.push_str(delta);
                            event = Some(Text(delta.into()));
                        }
                    }
                    Some("toolcall_start" | "toolcall_delta" | "toolcall_end") if self.coding => {}
                    Some(
                        "text_start" | "text_end" | "thinking_start" | "thinking_delta"
                        | "thinking_end",
                    ) => {}
                    _ => return Err(RpiError::Protocol),
                }
            }
            (Phase::Streaming, Some("message_end"))
                if self.coding && self.assistant(msg) && msg["stopReason"] == "toolUse" =>
            {
                self.cycle.start(msg, &self.text)?;
                self.readings.sample(&msg["usage"], false);
                self.readings.add_round(&msg["usage"]);
                self.output.push_str(&self.text);
                self.text.clear();
                self.phase = Phase::Tools;
            }
            (Phase::Streaming, Some("message_end")) => {
                let outcome = self.reconcile(msg)?;
                if self.coding {
                    self.cycle.record(msg)?;
                }
                if outcome == Outcome::Stop {
                    self.readings.sample(&msg["usage"], false);
                }
                self.readings.begin(&msg["usage"]);
                self.outcome = Some(outcome);
                if outcome == Outcome::Stop {
                    event = Some(MessageCompleted);
                }
                self.phase = Phase::TurnEnd;
            }
            (Phase::TurnEnd, Some("turn_end"))
                if v["toolResults"].as_array().is_some_and(Vec::is_empty)
                    && Some(self.reconcile(msg)?) == self.outcome =>
            {
                self.readings.confirm(&msg["usage"]);
                self.phase = Phase::AgentEnd
            }
            (Phase::AgentEnd, Some("agent_end")) if v["willRetry"] == false => {
                let last = v["messages"]
                    .as_array()
                    .and_then(|m| m.last())
                    .ok_or(RpiError::Protocol)?;
                if Some(self.reconcile(last)?) != self.outcome {
                    return Err(RpiError::Protocol);
                }
                self.readings.confirm(&last["usage"]);
                self.phase = Phase::Settle;
            }
            (Phase::Settle, Some("agent_settled"))
                if v["aborted"] == (self.outcome == Some(Outcome::Aborted)) =>
            {
                if self.abort_requested && !self.abort_ack {
                    self.phase = Phase::AwaitAbort;
                } else {
                    event = Some(self.terminal()?);
                }
            }
            _ => return Err(RpiError::Protocol),
        }
        Ok(event)
    }
}

#[test]
fn native_read_and_edit_participate_in_the_verified_tool_cycle() {
    let mut cycle = Cycle::default();
    let message = serde_json::json!({"content":[
        {"type":"toolCall","name":"read","id":"c1","arguments":{"path":"example.txt"}},
        {"type":"toolCall","name":"edit","id":"c2","arguments":{"path":"example.txt","edits":[{"oldText":"a","newText":"b"}]}}
    ]});
    assert!(cycle.start(&message, "").is_ok());
}

#[test]
fn result_in_history_must_match_the_observed_tool_outcome() {
    use serde_json::json;
    let mut cycle = Cycle::default();
    cycle
        .start(
            &json!({"content":[{"type":"toolCall","id":"one","name":"read"}]}),
            "",
        )
        .unwrap();
    cycle
        .observe(&json!({"type":"tool_execution_start","toolCallId":"one","toolName":"read"}))
        .unwrap();
    cycle.observe(&json!({"type":"tool_execution_end","toolCallId":"one","toolName":"read","isError":true,"result":{"content":[]}})).unwrap();
    let result = json!({"role":"toolResult","toolCallId":"one","toolName":"read","isError":false,"content":[]});
    cycle
        .observe(&json!({"type":"message_start","message":result}))
        .unwrap();
    assert!(
        cycle
            .observe(&json!({"type":"message_end","message":result}))
            .is_err()
    );
}

#[test]
fn nested_tool_requires_a_running_codemode_parent_and_its_own_result() {
    use serde_json::json;
    let mut cycle = Cycle::default();
    cycle
        .start(
            &json!({"content":[{"type":"toolCall","id":"code","name":"codemode"}]}),
            "",
        )
        .unwrap();
    let start = json!({"type":"tool_execution_start","toolCallId":"code/1","parentToolCallId":"code","toolName":"mcp__local__receipt"});
    assert!(cycle.observe(&start).is_err());
    cycle
        .observe(&json!({"type":"tool_execution_start","toolCallId":"code","toolName":"codemode"}))
        .unwrap();
    cycle.observe(&start).unwrap();
    assert!(cycle.observe(&start).is_err());
    let end = json!({"type":"tool_execution_end","toolCallId":"code","toolName":"codemode","isError":false,"result":{"content":[]}});
    assert!(cycle.observe(&end).is_err());
    cycle.observe(&json!({"type":"tool_execution_end","toolCallId":"code/1","parentToolCallId":"code","toolName":"mcp__local__receipt","isError":true,"result":{"content":[]}})).unwrap();
    cycle.observe(&end).unwrap();
}

#[test]
fn long_tool_cycles_preserve_every_verified_message() {
    use serde_json::json;
    let mut cycle = Cycle::default();
    for id in 1..=65 {
        let key = id.to_string();
        let message = json!({"content":[{"type":"toolCall","id":key,"name":"read"}]});
        cycle.start(&message, "").unwrap();
        let result = json!({"role":"toolResult","toolCallId":key,"toolName":"read","isError":false,"content":[]});
        for frame in [
            json!({"type":"tool_execution_start","toolCallId":key,"toolName":"read"}),
            json!({"type":"tool_execution_end","toolCallId":key,"toolName":"read","isError":false,"result":{"content":[]}}),
            json!({"type":"message_start","message":result}),
            json!({"type":"message_end","message":result}),
        ] {
            assert!(!cycle.observe(&frame).unwrap());
        }
        assert!(
            cycle
                .observe(&json!({"type":"turn_end","message":message,"toolResults":[result]}))
                .unwrap()
        );
    }
    assert_eq!(cycle.history.len(), 130);
}
