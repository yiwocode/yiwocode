//! Only native, same-turn retries may continue. Never resubmit a prompt,
//! tool invocation, or a partially visible answer from the host.
use super::super::Outcome;
use super::{Live, Phase, Result, RpiError, Value, session};

#[derive(Default)]
pub(super) struct State {
    attempt: u64,
    expecting: bool,
    waiting: bool,
    edited: bool,
    cancelled: bool,
    compacting: bool,
    compactions: Vec<Value>,
    original: Option<(usize, String)>,
}

impl Live {
    pub(super) fn initial_entries(&mut self, frame: &Value) -> Result<()> {
        let rows = frame["data"]["entries"]
            .as_array()
            .ok_or(RpiError::Protocol)?;
        self.automatic.original =
            Some((rows.len(), session::digest(rows).ok_or(RpiError::Protocol)?));
        Ok(())
    }

    pub(super) fn check_entries(&self, frame: &Value) -> Result<()> {
        let rows = frame["data"]["entries"]
            .as_array()
            .ok_or(RpiError::Protocol)?;
        let new = if let Some((count, digest)) = &self.automatic.original {
            let (prefix, rest) = rows.split_at_checked(*count).ok_or(RpiError::Protocol)?;
            if session::digest(prefix).as_ref() != Some(digest) {
                return Err(RpiError::Protocol.into());
            }
            rest
        } else {
            rows.as_slice()
        };
        if !self.automatic.compactions.is_empty() {
            let mut expected = self.automatic.compactions.iter();
            let mut messages = Vec::new();
            for row in new {
                if row["type"] == "compaction" {
                    let compact = expected.next().ok_or(RpiError::Protocol)?;
                    if ["summary", "firstKeptEntryId", "tokensBefore"]
                        .iter()
                        .any(|&key| row[key] != compact[key])
                    {
                        return Err(RpiError::Protocol.into());
                    }
                }
                if row["type"] == "message" {
                    messages.push(row["message"].clone());
                }
                if row["type"] == "context_edit"
                    && (row.get("replacement") != Some(&Value::Null)
                        || row["targetId"] != row["parentId"]
                        || !messages.pop().is_some_and(|m| m["stopReason"] == "error"))
                {
                    return Err(RpiError::Protocol.into());
                }
            }
            if expected.next().is_some() || !session::verify_new(&messages, &self.prompt, &self.rpc)
            {
                return Err(RpiError::Protocol.into());
            }
        }
        Ok(())
    }

    pub(super) fn automatic_history(&self, messages: &[Value]) -> Option<bool> {
        let data = self.automatic.compactions.last()?;
        let [system, summary, tail @ ..] = messages else {
            return Some(false);
        };
        Some(
            system["role"] == "system"
                && system["sections"]["preamble"] == super::process::CODING
                && summary["role"] == "compactionSummary"
                && summary["summary"] == data["summary"]
                && summary["tokensBefore"] == data["tokensBefore"]
                && tail.last().is_none_or(|m| {
                    super::message_digest(m).as_ref() == self.rpc.cycle.history.last()
                }),
        )
    }

    pub(super) fn waiting_retry(&self) -> bool {
        self.automatic.waiting || self.automatic.expecting
    }

    pub(super) fn automatic(&mut self, frame: &Value) -> Result<bool> {
        let state = &mut self.automatic;
        let rpc = &mut self.rpc;
        match (rpc.phase, frame["type"].as_str()) {
            (Phase::AgentEnd, Some("agent_end")) if frame["willRetry"] == true => {
                let last = frame["messages"]
                    .as_array()
                    .and_then(|m| m.last())
                    .ok_or(RpiError::Protocol)?;
                if state.expecting
                    || state.waiting
                    || rpc.abort_requested
                    || !rpc.text.is_empty()
                    || rpc.outcome != Some(Outcome::Failed)
                    || rpc.reconcile(last)? != Outcome::Failed
                    || last["stopReason"] != "error"
                    || rpc.cycle.history.last() != super::message_digest(last).as_ref()
                {
                    return Err(RpiError::Protocol.into());
                }
                state.expecting = true;
            }
            (Phase::AgentEnd, Some("auto_retry_start")) if state.expecting => {
                state.attempt = state.attempt.checked_add(1).ok_or(RpiError::Limit)?;
                if frame["attempt"] != state.attempt
                    || frame["maxAttempts"]
                        .as_u64()
                        .is_none_or(|max| max < state.attempt)
                {
                    return Err(RpiError::Protocol.into());
                }
                state.expecting = false;
                state.waiting = true;
                state.edited = false;
            }
            (Phase::AgentEnd, Some("entry_appended")) if state.waiting && !state.edited => {
                let entry = &frame["entry"];
                if entry["type"] != "context_edit"
                    || !entry["targetId"].is_string()
                    || entry["targetId"] != entry["parentId"]
                    || entry.get("replacement") != Some(&Value::Null)
                {
                    return Err(RpiError::Protocol.into());
                }
                rpc.cycle.history.pop().ok_or(RpiError::Protocol)?;
                state.edited = true;
            }
            (Phase::AgentEnd, Some("agent_start"))
                if state.waiting && state.edited && !rpc.abort_requested =>
            {
                state.waiting = false;
                rpc.outcome = None;
                rpc.phase = Phase::Continue;
            }
            (Phase::AgentEnd, Some("auto_retry_end"))
                if rpc.abort_requested
                    && state.waiting
                    && frame["success"] == false
                    && frame["attempt"] == state.attempt =>
            {
                state.waiting = false;
                state.cancelled = true;
                rpc.outcome = Some(Outcome::Aborted);
                rpc.phase = Phase::Settle;
            }
            (Phase::TurnEnd | Phase::Tools | Phase::Settle, Some("auto_retry_end"))
                if state.attempt > 0
                    && frame["attempt"] == state.attempt
                    && frame["success"].is_boolean() => {}
            (Phase::Settle, Some("agent_settled"))
                if state.cancelled && frame["aborted"] == false =>
            {
                rpc.phase = Phase::AwaitAbort;
                if rpc.abort_ack {
                    self.terminal = Some(super::Event::Interrupted);
                    rpc.phase = Phase::Verify;
                    self.outgoing = rpc.probe()?;
                }
            }
            (Phase::Prompt | Phase::Settle, Some("compaction_start"))
                if !state.compacting && frame["reason"] == "threshold" =>
            {
                state.compacting = true
            }
            (Phase::Prompt | Phase::Settle, Some("compaction_end"))
                if state.compacting
                    && frame["reason"] == "threshold"
                    && frame["willRetry"] == false =>
            {
                state.compacting = false;
                if let Some(result) = frame.get("result") {
                    if !result["summary"].is_string() || !result["tokensBefore"].is_u64() {
                        return Err(RpiError::Protocol.into());
                    }
                    if state.compactions.len() >= 2 || !result["firstKeptEntryId"].is_string() {
                        return Err(RpiError::Protocol.into());
                    }
                    state.compactions.push(result.clone());
                }
            }
            (Phase::Settle, Some("agent_settled")) if state.compacting => {
                return Err(RpiError::Protocol.into());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
