//! A single assistant turn with tools and automatic retries disabled.
use super::{MAX_TEXT, Outcome, Phase, Result, Rpi, RpiError, StreamEvent, Value};

impl Rpi {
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

    fn reconcile(&self, msg: &Value) -> Result<Outcome> {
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
                event = Some(TurnStarted);
            }
            (Phase::Message, Some("message_start" | "message_end"))
                if matches!(msg["role"].as_str(), Some("system" | "user")) => {}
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
                match update["type"].as_str() {
                    Some("text_delta") => {
                        let delta = update["delta"].as_str().ok_or(RpiError::Protocol)?;
                        if self.text.len() + delta.len() > MAX_TEXT {
                            return Err(RpiError::Limit);
                        }
                        if !delta.is_empty() {
                            self.text.push_str(delta);
                            event = Some(Text(delta.into()));
                        }
                    }
                    Some(
                        "text_start" | "text_end" | "thinking_start" | "thinking_delta"
                        | "thinking_end",
                    ) => {}
                    _ => return Err(RpiError::Protocol),
                }
            }
            (Phase::Streaming, Some("message_end")) => {
                let outcome = self.reconcile(msg)?;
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
