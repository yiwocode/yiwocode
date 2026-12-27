//! Bind each live RPC to the durable attempt and one native queue.
//! A queue update alone never proves that a user input reached the agent.
use super::{Event, Live, Phase, Result, RpiError, Value, message_digest};
use crate::application::login::follow_up::{Key, LiveAction, Submission};
use serde_json::json;
use std::collections::VecDeque;

struct Entry {
    input: Submission,
    mode: LiveAction,
    queued: bool,
    acknowledged: bool,
}
impl Entry {
    fn method(&self) -> &'static str {
        match self.mode {
            LiveAction::Steer => "steer",
            LiveAction::FollowUp => "follow_up",
        }
    }
}

#[derive(Default)]
pub(super) struct Queue {
    pub(super) generation: i64,
    first: bool,
    steer: VecDeque<Entry>,
    follow: VecDeque<Entry>,
    ready: VecDeque<Entry>,
    removed: Vec<(Key, LiveAction)>,
    pub(super) clearing: bool,
}

impl Queue {
    fn waiting(&self) -> bool {
        self.steer
            .iter()
            .chain(&self.follow)
            .chain(&self.ready)
            .any(|e| !e.acknowledged || !e.queued)
    }

    fn update(
        list: &mut VecDeque<Entry>,
        ready: &mut VecDeque<Entry>,
        values: &Value,
    ) -> Result<()> {
        let array = values.as_array().ok_or(RpiError::Protocol)?;
        // One outstanding write at a time. RPi emits a queue update on
        // insertion and another on removal, independently of its response.
        let known = list.iter().take_while(|e| e.queued).count();
        if array.len() > list.len() {
            return Err(RpiError::Protocol.into());
        }
        if array.len() < known {
            ready.extend(list.drain(..known - array.len()));
        }
        for (entry, value) in list.iter_mut().zip(array) {
            if value != entry.input.text.as_str() {
                return Err(RpiError::Protocol.into());
            }
            entry.queued = true;
        }
        Ok(())
    }

    pub(super) fn observe(&mut self, frame: &Value) -> Result<bool> {
        match frame["type"].as_str() {
            Some("queue_update") => {
                Self::update(&mut self.steer, &mut self.ready, &frame["steering"])?;
                Self::update(&mut self.follow, &mut self.ready, &frame["followUp"])?;
            }
            Some("response")
                if matches!(frame["command"].as_str(), Some("steer" | "follow_up")) =>
            {
                let entry = self
                    .steer
                    .iter_mut()
                    .chain(&mut self.follow)
                    .chain(&mut self.ready)
                    .find(|e| frame["id"] == e.input.key.attempt)
                    .ok_or(RpiError::Protocol)?;
                if entry.acknowledged
                    || frame["command"] != entry.method()
                    || frame["success"] != true
                    || frame["data"]["disposition"] != "queued"
                {
                    return Err(RpiError::Protocol.into());
                }
                entry.acknowledged = true;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn pending(&self) -> bool {
        !self.ready.is_empty() || !self.steer.is_empty() || !self.follow.is_empty()
    }

    pub(super) fn cleared(&mut self, frame: &Value) -> Result<()> {
        if frame["type"] != "response"
            || frame["command"] != "clear_queue"
            || frame["id"] != "end-queue"
            || frame["success"] != true
            || self.waiting()
        {
            return Err(RpiError::Protocol.into());
        }
        for (field, steer) in [("steering", true), ("followUp", false)] {
            let values = frame["data"][field].as_array().ok_or(RpiError::Protocol)?;
            let pending = self
                .ready
                .iter()
                .chain(&self.steer)
                .chain(&self.follow)
                .filter(|e| matches!(e.mode, LiveAction::Steer) == steer);
            if !pending
                .map(|e| Some(e.input.text.as_str()))
                .eq(values.iter().map(Value::as_str))
            {
                return Err(RpiError::Protocol.into());
            }
        }
        for e in self
            .ready
            .drain(..)
            .chain(self.steer.drain(..))
            .chain(self.follow.drain(..))
        {
            self.removed.push((e.input.key, e.mode));
        }
        self.clearing = false;
        Ok(())
    }
}

impl Live {
    pub(crate) fn enable_queue(&mut self, generation: i64) {
        self.queue.generation = generation;
    }
    pub(crate) fn correlated(&self) -> bool {
        self.rpc.coding && self.maintenance.is_none() && self.queue.generation > 0
    }
    pub(crate) fn accepts_input(&self) -> bool {
        self.correlated()
            && self.queue.first
            && !self.queue.waiting()
            && !self.rpc.abort_requested
            && matches!(
                self.rpc.phase,
                Phase::Message | Phase::Streaming | Phase::Tools | Phase::Continue
            )
    }
    pub(crate) fn removed(&self) -> &[(Key, LiveAction)] {
        &self.queue.removed
    }

    pub(crate) async fn submit(&mut self, mode: LiveAction, input: Submission) -> Result<()> {
        if !self.accepts_input()
            || self.turn.strip_prefix("rpi-") != Some(input.key.turn.as_str())
            || self.queue.generation != input.key.generation
            || (self.selected.is_some() && input.text.trim_start().starts_with('/'))
            || !crate::infrastructure::coding::valid_prompt(&input.text)
        {
            return Err(RpiError::State.into());
        }
        let entry = Entry {
            mode,
            input,
            queued: false,
            acknowledged: false,
        };
        let request = json!({"type":entry.method(),"id":entry.input.key.attempt,"message":entry.input.text.as_str()});
        match mode {
            LiveAction::Steer => self.queue.steer.push_back(entry),
            LiveAction::FollowUp => self.queue.follow.push_back(entry),
        }
        self.reply(request).await
    }

    pub(super) fn user_input(&mut self, msg: &Value) -> Result<Option<Event>> {
        if !self.queue.first {
            self.expanded_prompt(msg)?;
            self.queue.first = true;
            return Ok(None);
        }
        let entry = self.queue.ready.pop_front().ok_or(RpiError::Protocol)?;
        if !entry.acknowledged
            || !super::session::matches_input(&msg["content"], &entry.input.text, &[])
        {
            return Err(RpiError::Protocol.into());
        }
        self.rpc
            .cycle
            .history
            .push(message_digest(msg).ok_or(RpiError::Protocol)?);
        Ok(Some(Event::Consumed(entry.input.key, entry.mode)))
    }
}

#[test]
fn rpi_live_input_needs_its_own_response_and_delivery() {
    let mut queue = Queue::default();
    queue.steer.push_back(Entry {
        mode: LiveAction::Steer,
        input: Submission {
            key: Key {
                generation: 2,
                turn: "turn".into(),
                attempt: "new".into(),
            },
            text: zeroize::Zeroizing::new("ask".into()),
        },
        queued: false,
        acknowledged: false,
    });
    let mut reply = json!({"type":"response","id":"old","command":"steer","success":true,"data":{"disposition":"queued"}});
    assert!(queue.observe(&reply).is_err());
    reply["id"] = json!("new");
    assert!(queue.observe(&reply).unwrap());
    assert!(queue.observe(&reply).is_err());
    assert!(
        queue
            .observe(&json!({"type":"queue_update","steering":["ask"],"followUp":[]}))
            .unwrap()
    );
    assert!(queue.ready.is_empty());
    assert!(
        queue
            .observe(&json!({"type":"queue_update","steering":[],"followUp":[]}))
            .unwrap()
    );
    assert_eq!(queue.ready.len(), 1);
    assert!(queue.cleared(&json!({"type":"response","id":"end-queue","command":"clear_queue","success":true,"data":{"steering":["changed"],"followUp":[]}})).is_err());
}
