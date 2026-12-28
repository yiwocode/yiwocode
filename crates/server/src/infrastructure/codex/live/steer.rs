//! An RPC acknowledgement alone does not prove the text joined this turn.
use super::*;
use crate::application::login::follow_up::{LiveAction, Submission};

pub(super) struct Pending {
    input: Submission,
    accepted: bool,
    seen: bool,
}

impl Live {
    pub(crate) fn accepts_input(&self) -> bool {
        self.adapter.phase == Phase::Active
            && self.compact.is_none()
            && self.operation.is_none()
            && self.delegate.is_none()
            && !self.steered
            && !self.interrupt
            && !self.tools.pending()
    }

    pub(crate) async fn steer(&mut self, action: LiveAction, input: Submission) -> Result<()> {
        if !self.accepts_input() || !matches!(action, LiveAction::Steer) {
            return Err(CodexError::State.into());
        }
        let frame = line(json!({"id":12,"method":"turn/steer","params":{
            "threadId":self.adapter.thread,"expectedTurnId":self.adapter.turn,"clientUserMessageId":input.key.attempt,
            "input":[{"type":"text","text":input.text.as_str(),"text_elements":[]}]
        }}))?;
        self.steering = Some(Pending {
            input,
            accepted: false,
            seen: false,
        });
        self.steered = true;
        self.send(&frame).await
    }

    pub(super) fn steer_reply(&mut self, frame: &Value) -> Result<Option<Event>> {
        let pending = self.steering.as_mut().ok_or(CodexError::Protocol)?;
        if pending.accepted || frame["result"]["turnId"] != self.adapter.turn {
            return Err(CodexError::Protocol.into());
        }
        pending.accepted = true;
        self.consumed()
    }

    pub(super) fn steer_echo(&mut self, item: &Value) -> Result<Option<Event>> {
        let pending = self.steering.as_mut().ok_or(CodexError::Protocol)?;
        let [part] = item["content"]
            .as_array()
            .ok_or(CodexError::Protocol)?
            .as_slice()
        else {
            return Err(CodexError::Protocol.into());
        };
        if pending.seen
            || item["clientId"] != pending.input.key.attempt
            || part["type"] != "text"
            || part["text"] != pending.input.text.as_str()
        {
            return Err(CodexError::Protocol.into());
        }
        pending.seen = true;
        self.consumed()
    }

    fn consumed(&mut self) -> Result<Option<Event>> {
        Ok(self
            .steering
            .take_if(|p| p.seen && p.accepted)
            .map(|p| Event::Consumed(p.input.key, LiveAction::Steer)))
    }
}
