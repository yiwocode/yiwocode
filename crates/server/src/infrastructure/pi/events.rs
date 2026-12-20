//! Normalize one text-only Pi run. Retries and tools are unsupported.
//! Compaction observations never produce lifecycle events.
use super::{Outcome, Phase, Pi, PiError, Result, StreamEvent, Value};

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

// Pi can echo a private system message at the beginning of a run. Check
// the complete pair without projecting the prompt or retaining its body.
fn system_digest(msg: &Value) -> Result<[u8; 32]> {
    if msg["role"] != "system"
        || !msg["content"].is_string()
        || !msg["sections"].is_object()
        || !msg["timestamp"].is_u64()
    {
        return Err(PiError::Protocol);
    }
    let data = Zeroizing::new(serde_json::to_vec(msg)?);
    Ok(Sha256::digest(data.as_slice()).into())
}

impl Pi {
    fn matches_assistant(&self, msg: &Value) -> bool {
        self.assistant.as_ref().is_some_and(|(provider, model)| {
            msg["role"] == "assistant" && msg["provider"] == *provider && msg["model"] == *model
        })
    }

    fn final_message(&self, msg: &Value) -> Result<Outcome> {
        if !self.matches_assistant(msg) {
            return Err(PiError::Protocol);
        }
        let mut remaining = self.text.as_str();
        for item in msg["content"].as_array().ok_or(PiError::Protocol)? {
            match item["type"].as_str() {
                Some("text") => {
                    remaining = remaining
                        .strip_prefix(item["text"].as_str().ok_or(PiError::Protocol)?)
                        .ok_or(PiError::Protocol)?
                }
                Some("thinking" | "redacted_thinking") => (),
                _ => return Err(PiError::Unsupported),
            }
        }
        if !remaining.is_empty() {
            return Err(PiError::Protocol);
        }
        match msg["stopReason"].as_str() {
            Some("stop") => Ok(Outcome::Completed),
            Some("aborted") if self.aborting => Ok(Outcome::Aborted),
            Some("error" | "length") => Ok(Outcome::Failed),
            _ => Err(PiError::Protocol),
        }
    }

    pub(super) fn finish(&mut self) -> Option<StreamEvent> {
        if !self.settled || self.aborting && !self.abort_ack {
            return None;
        }
        let outcome = self.outcome?;
        self.close();
        Some(match outcome {
            Outcome::Completed => StreamEvent::TurnCompleted,
            Outcome::Aborted => StreamEvent::TurnInterrupted,
            Outcome::Failed => StreamEvent::TurnFailed,
        })
    }

    pub(super) fn event(&mut self, kind: &str, v: &Value) -> Result<Option<StreamEvent>> {
        let msg = &v["message"];
        let mut result = None;
        match (self.phase, kind) {
            (Phase::Agent, "agent_start") => self.phase = Phase::Turn,
            (Phase::Turn, "turn_start") => {
                self.phase = Phase::FirstMessage;
                result = Some(StreamEvent::TurnStarted);
            }
            (Phase::FirstMessage, "message_start") if msg["role"] == "system" => {
                self.phase = Phase::System(system_digest(msg)?);
            }
            (Phase::System(digest), "message_end") if system_digest(msg)? == digest => {
                self.phase = Phase::Message;
            }
            (Phase::FirstMessage | Phase::Message, "message_start" | "message_end")
                if msg["role"] == "user" =>
            {
                self.phase = Phase::Message
            }
            (Phase::FirstMessage | Phase::Message, "message_start")
                if msg["role"] == "assistant" =>
            {
                if self.assistant.is_some() && !self.matches_assistant(msg) {
                    return Err(PiError::Protocol);
                }
                let identity = |key: &str| {
                    msg[key]
                        .as_str()
                        .filter(|s| (1..=256).contains(&s.len()))
                        .map(str::to_owned)
                        .ok_or(PiError::Protocol)
                };
                self.assistant = Some((identity("provider")?, identity("model")?));
                self.phase = Phase::Streaming;
                result = Some(StreamEvent::MessageStarted);
            }
            (Phase::Streaming, "message_update") => {
                let update = &v["assistantMessageEvent"];
                for partial in [v.get("message"), update.get("partial")]
                    .into_iter()
                    .flatten()
                {
                    if !self.matches_assistant(partial) {
                        return Err(PiError::Protocol);
                    }
                }
                match update["type"].as_str() {
                    Some("text_delta") => {
                        let delta = update["delta"].as_str().ok_or(PiError::Protocol)?;
                        self.remaining_output = self
                            .remaining_output
                            .checked_sub(delta.len())
                            .ok_or(PiError::Limit)?;
                        self.text.push_str(delta);
                        result = Some(StreamEvent::Text(delta.into()));
                    }
                    Some(
                        "text_start" | "text_end" | "thinking_start" | "thinking_delta"
                        | "thinking_end",
                    ) => (),
                    _ => return Err(PiError::Unsupported),
                }
            }
            (Phase::Streaming, "message_end") => {
                self.outcome = Some(self.final_message(msg)?);
                self.phase = Phase::TurnEnd;
                result = Some(StreamEvent::MessageCompleted);
            }
            (Phase::TurnEnd, "turn_end")
                if v["toolResults"].as_array().is_some_and(Vec::is_empty)
                    && Some(self.final_message(msg)?) == self.outcome =>
            {
                self.phase = Phase::AgentEnd
            }
            (Phase::AgentEnd, "turn_start") => self.continue_after_steer()?,
            (Phase::AgentEnd, "agent_end") if v["willRetry"] == false && !self.pending_steer() => {
                let last = v["messages"]
                    .as_array()
                    .and_then(|items| items.last())
                    .ok_or(PiError::Protocol)?;
                if Some(self.final_message(last)?) != self.outcome {
                    return Err(PiError::Protocol);
                }
                self.phase = Phase::Settle;
            }
            (Phase::Settle, "agent_settled")
                if !self.settled && v["aborted"] == (self.outcome == Some(Outcome::Aborted)) =>
            {
                self.settled = true;
                result = self.finish();
            }
            _ => return Err(PiError::Protocol),
        }
        Ok(result)
    }
}
