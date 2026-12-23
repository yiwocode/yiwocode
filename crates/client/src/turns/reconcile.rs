//! Review the frozen child before its parent. Only the service can
//! establish lease fencing and authorize the final transition.
use super::{Error, Lookup, Outcome, Receipt, Value, Wire, id};
use serde::Serialize;
use yiwocode_protocol::events::snapshot::Snapshot;

pub(crate) const RISK: &str = "Work may have run. Repeating it could duplicate effects.";

#[derive(PartialEq, Eq)]
pub(crate) struct Frozen {
    pub attempt: String,
    pub turn: String,
    pub binding: String,
    pub operation: String,
    pub through: u64,
}

impl Frozen {
    pub(crate) fn current(state: &Snapshot) -> Option<Self> {
        let active = state.active_turn.as_ref()?;
        let profile = state.binding.profile_id.as_str();
        if state.shared
            || state.state.as_str() != "active"
            || active.state.as_str() != "unknown"
            || !(profile == "mock" || profile.starts_with("mock-"))
            || state.through_seq == 0
            || state.dispatches.len() > 2
        {
            return None;
        }
        let turn = active.turn_id.as_str();
        let binding = state.binding.binding_id.as_str();
        if !id(turn) || !id(binding) {
            return None;
        }
        let mut root = None;
        let mut child = None;
        for row in &state.dispatches {
            if row.turn_id.as_ref()? != &active.turn_id
                || row.binding_id != state.binding.binding_id
                || !id(row.attempt_id.as_str())
            {
                return None;
            }
            match (row.operation.as_str(), row.state.as_str()) {
                ("turn.start" | "queue.add" | "queue.update", "unknown") if root.is_none() => {
                    root = Some(row)
                }
                (
                    "turn.steer" | "turn.follow_up",
                    "unknown" | "completed" | "cancelled" | "failed",
                ) => child = Some(row),
                _ => return None,
            }
        }
        let root = root?;
        if child.is_some_and(|c| c.attempt_id == root.attempt_id) {
            return None;
        }
        let row = child
            .filter(|c| c.state.as_str() == "unknown")
            .unwrap_or(root);
        Some(Self {
            attempt: row.attempt_id.as_str().into(),
            turn: turn.into(),
            binding: binding.into(),
            operation: row.operation.as_str().into(),
            through: state.through_seq,
        })
    }
}

impl Receipt {
    pub(super) fn closure(
        self,
        lookup: &Lookup,
        accepted: &Outcome,
        target: &Frozen,
    ) -> Result<String, Error> {
        let saved = self.ack.validate(lookup, self.operation)?;
        let attempt = self.attempt.ok_or(Error::Protocol)?;
        if saved.operation != "dispatch.resolve"
            || saved.operation != accepted.operation
            || saved.revision != accepted.revision
            || saved.turn != accepted.turn
            || saved.turn != target.turn
            || self.state != "closed"
            || attempt.state != "closed"
            || attempt.turn_id != target.turn
            || attempt.binding_id != target.binding
            || attempt.attempt_id != target.attempt
            || attempt.operation != target.operation
        {
            return Err(Error::Protocol);
        }
        Ok(self.state)
    }
}

#[derive(Serialize, PartialEq)]
pub(crate) struct Evidence {
    pub seq: u64,
    #[serde(rename = "type")]
    pub kind: String,
}

pub(crate) fn evidence(events: &[Value]) -> Vec<Evidence> {
    events[events.len().saturating_sub(5)..]
        .iter()
        .map(|event| {
            let kind = event["type"]
                .as_str()
                .filter(|kind| {
                    matches!(
                        *kind,
                        "dispatch.unknown"
                            | "dispatch.resolved"
                            | "turn.accepted"
                            | "turn.cancelling"
                            | "queue.added"
                            | "queue.updated"
                            | "queue.cancelled"
                            | "approval.resolved"
                            | "input.resolved"
                            | "tool.started"
                            | "tool.completed"
                            | "tool.failed"
                            | "message.delta"
                            | "event.redacted"
                            | "turn.started"
                            | "input.requested"
                            | "approval.requested"
                    )
                })
                .unwrap_or("other");
            Evidence {
                seq: event["seq"].as_u64().unwrap_or_default(),
                kind: kind.into(),
            }
        })
        .collect()
}

impl Wire {
    pub(crate) async fn recent_events(
        &self,
        token: &str,
        state: &Snapshot,
    ) -> Result<Vec<Value>, Error> {
        self.event_window(token, state, false).await
    }

    pub(crate) async fn event_window(
        &self,
        token: &str,
        state: &Snapshot,
        with_usage: bool,
    ) -> Result<Vec<Value>, Error> {
        const WINDOW: u64 = 64;
        let after = state.through_seq.saturating_sub(WINDOW);
        self.event_range(token, state, with_usage, after, state.through_seq)
            .await
    }

    pub(crate) async fn event_range(
        &self,
        token: &str,
        state: &Snapshot,
        with_usage: bool,
        after: u64,
        through: u64,
    ) -> Result<Vec<Value>, Error> {
        if through > state.through_seq || after > through || through - after > 100 {
            return Err(Error::Protocol);
        }
        if after == through {
            return Ok(Vec::new());
        }
        let path = format!(
            "sessions/{}/events?epoch={}&afterSeq={after}&limit={}",
            state.session_id.as_str(),
            state.epoch.as_str(),
            through - after
        );
        let raw = if with_usage {
            self.usage_page(&path, token).await?
        } else {
            self.request(&path, None, Some(token), 200).await?
        };
        let mut page: Value = yiwocode_protocol::http::decode(1, &raw)?;

        let Value::Array(events) = page["items"].take() else {
            return Err(Error::Protocol);
        };
        if page["sessionId"] != state.session_id.as_str()
            || page["serverId"] != state.server_id.as_str()
            || page["epoch"] != state.epoch.as_str()
            || page["throughSeq"] != through
            || page["highSeq"]
                .as_u64()
                .is_none_or(|n| n < state.through_seq)
            || events.len() as u64 != through - after
        {
            return Err(Error::Protocol);
        }

        for (i, event) in events.iter().enumerate() {
            let seq = after + i as u64 + 1;
            if event["version"] != 1
                || event["kind"] != "event"
                || event["sessionId"] != state.session_id.as_str()
                || event["seq"] != seq
            {
                return Err(Error::Protocol);
            }

            if !event["type"].is_string() {
                return Err(Error::Protocol);
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evidence_excludes_unrecognized_types_and_event_contents() {
        let events = vec![json!({"seq":1,"type":"private","payload":"secret"}); 6];
        let rows = evidence(&events);
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| r.kind == "other"));
    }

    fn snapshot() -> Value {
        let binding = "a".repeat(32);
        let turn = "b".repeat(32);
        let parent = json!({"attemptId":"c".repeat(32),"operation":"queue.update","state":"unknown","turnId":turn,"bindingId":binding});
        let child = json!({"attemptId":"d".repeat(32),"operation":"turn.follow_up","state":"unknown","turnId":turn,"bindingId":binding});
        json!({"serverId":"server","sessionId":"session","epoch":"initial","revision":5,"throughSeq":10,
            "state":"active","binding":{"bindingId":binding,"profileId":"mock","profileRevision":1},
            "activeTurn":{"turnId":turn,"state":"unknown"},"dispatches":[child,parent],
            "openItems":[],"recentItems":[],"inputs":[],"approvals":[],"queue":[]})
    }

    #[test]
    fn only_the_current_unambiguous_attempt_can_be_reviewed() {
        let select = |value| Frozen::current(&serde_json::from_value(value).unwrap());
        let mut state = snapshot();
        assert_eq!(select(state.clone()).unwrap().operation, "turn.follow_up");
        for (field, wrong) in [
            ("/dispatches/0/attemptId", json!("c".repeat(32))),
            ("/dispatches/1/turnId", json!("e".repeat(32))),
            ("/dispatches/0/bindingId", json!("e".repeat(32))),
            ("/dispatches/0/operation", json!("turn.start")),
            ("/dispatches/1/operation", json!("turn.steer")),
            ("/dispatches/1/state", json!("completed")),
            ("/binding/profileId", json!("other")),
        ] {
            let mut conflicted = state.clone();
            *conflicted.pointer_mut(field).unwrap() = wrong;
            assert!(select(conflicted).is_none());
        }
        state["dispatches"][0]["state"] = json!("completed");
        assert_eq!(select(state.clone()).unwrap().operation, "queue.update");
        state["shared"] = json!(true);
        assert!(select(state).is_none());
    }

    #[test]
    fn closure_receipt_must_identify_the_original_attempt() {
        let target = Frozen::current(&serde_json::from_value(snapshot()).unwrap()).unwrap();
        let lookup = Lookup {
            session_id: "1".repeat(32),
            request_id: "resolve".into(),
        };
        let accepted = Outcome {
            operation: "dispatch.resolve".into(),
            state: "accepted",
            turn: target.turn.clone(),
            revision: 6,
            attempt: None,
        };
        let receipt = json!({"operation":"dispatch.resolve","state":"closed",
            "ack":{"kind":"ack","requestId":"resolve","turnId":target.turn,"revision":6,"version":1,"status":"accepted"},
            "attempt":{"attemptId":target.attempt,"turnId":target.turn,"bindingId":target.binding,"operation":target.operation,"state":"closed"}});
        let verify = |v| {
            serde_json::from_value::<Receipt>(v)
                .unwrap()
                .closure(&lookup, &accepted, &target)
        };
        assert_eq!(verify(receipt.clone()).unwrap(), "closed");
        for (key, value) in [
            ("/attempt/attemptId", json!("e".repeat(32))),
            ("/attempt/operation", json!("queue.update")),
            ("/attempt/bindingId", json!("e".repeat(32))),
            ("/attempt/turnId", json!("f".repeat(32))),
            ("/ack/revision", json!(7)),
            ("/state", json!("completed")),
            ("/attempt/state", json!("unknown")),
            ("/attempt", Value::Null),
        ] {
            let mut altered = receipt.clone();
            *altered.pointer_mut(key).unwrap() = value;
            assert!(matches!(verify(altered), Err(Error::Protocol)));
        }
    }
}
