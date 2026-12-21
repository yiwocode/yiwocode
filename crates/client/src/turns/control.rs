//! The retained target belongs to the snapshot the user reviewed.
//! Only the original command is posted. Verification is a separate read.
use super::reconcile::Frozen;
use super::{Error, Lookup, Outcome, Receipt, VERSION, Value, Wire, http, id, json};

#[derive(PartialEq, Eq)]
pub(crate) enum Control {
    Resolve(Frozen),
    Add(String),
    Replace(String),
    Cancel(String),
    Input {
        turn: String,
        prompt: String,
    },
    Approval {
        turn: String,
        prompt: String,
        allow: bool,
    },
    Steer(String),
    FollowUp(String),
}

impl Control {
    pub(crate) fn operation(&self) -> &'static str {
        match self {
            Self::Resolve(_) => "dispatch.resolve",
            Self::Add(_) => "queue.add",
            Self::Replace(_) => "queue.update",
            Self::Cancel(_) => "queue.cancel",
            Self::Input { .. } => "input.respond",
            Self::Approval { .. } => "approval.respond",
            Self::Steer(_) => "turn.steer",
            Self::FollowUp(_) => "turn.follow_up",
        }
    }

    pub(crate) fn reference(&self) -> &str {
        match self {
            Self::Resolve(f) => &f.attempt,
            Self::Add(id)
            | Self::Replace(id)
            | Self::Cancel(id)
            | Self::Steer(id)
            | Self::FollowUp(id) => id,
            Self::Input { prompt, .. } | Self::Approval { prompt, .. } => prompt,
        }
    }

    pub(super) fn target(&self) -> Option<String> {
        match self {
            Self::Resolve(f) => Some(f.turn.clone()),
            Self::Add(_) => None,
            Self::Input { turn, .. } | Self::Approval { turn, .. } => Some(turn.clone()),
            _ => Some(self.reference().into()),
        }
    }

    pub(super) fn payload(&self, value: &str) -> Result<Value, Error> {
        if !id(self.reference()) || self.target().is_some_and(|t| !id(&t)) {
            return Err(Error::ScriptUsage);
        }
        let content = || json!([{"type":"text","text":value}]);
        Ok(match self {
            Self::Resolve(f) if value == f.attempt => {
                json!({"attemptId":f.attempt,"decision":"closeWithoutRetry","acknowledgeRisk":true})
            }
            Self::Resolve(_) => return Err(Error::ScriptUsage),
            Self::Add(binding) => json!({"bindingId":binding,"content":content()}),
            Self::Replace(entry) => json!({"entryId":entry,"content":content()}),
            Self::Cancel(entry) => json!({"entryId":entry}),
            Self::Input { prompt, .. } => json!({"inputId":prompt,"value":value}),
            Self::Approval { prompt, allow, .. } => {
                json!({"approvalId":prompt,"decision":if *allow {"allow"}else{"deny"}})
            }
            Self::Steer(turn) | Self::FollowUp(turn) => json!({"turnId":turn,"content":content()}),
        })
    }
}

impl Wire {
    pub(crate) async fn verify_control(
        &self,
        token: &str,
        lookup: &Lookup,
        accepted: &Outcome,
        binding: &str,
        action: &Control,
    ) -> Result<String, Error> {
        let path = format!(
            "sessions/{}/commands/{}",
            lookup.session_id, lookup.request_id
        );
        let raw = self.request(&path, None, Some(token), 200).await?;
        let receipt = http::decode::<Receipt>(VERSION, &raw)?;
        match action {
            Control::Resolve(target) => receipt.closure(lookup, accepted, target),
            _ => receipt.control_status(lookup, accepted, binding),
        }
    }
}

impl Receipt {
    fn control_status(
        self,
        lookup: &Lookup,
        accepted: &Outcome,
        binding: &str,
    ) -> Result<String, Error> {
        self.checked_control(lookup, Some((accepted, binding)))
            .map(|(_, state)| state)
    }

    pub(super) fn checked_control(
        self,
        lookup: &Lookup,
        prior: Option<(&Outcome, &str)>,
    ) -> Result<(Outcome, String), Error> {
        let saved = self.ack.validate(lookup, self.operation)?;
        if prior.is_some_and(|(accepted, _)| {
            saved.revision != accepted.revision
                || saved.turn != accepted.turn
                || saved.operation != accepted.operation
        }) {
            return Err(Error::Protocol);
        }
        let status = self.state.as_str();
        let dispatch = matches!(
            saved.operation.as_str(),
            "queue.add" | "queue.update" | "turn.steer" | "turn.follow_up"
        );
        let valid = match saved.operation.as_str() {
            "queue.cancel" => status == "cancelled",
            "approval.respond" | "input.respond" => matches!(
                status,
                "accepted" | "attempting" | "completed" | "cancelled" | "unknown"
            ),
            "turn.steer" => matches!(
                status,
                "claimed" | "attempting" | "completed" | "cancelled" | "unknown" | "closed"
            ),
            "turn.follow_up" => matches!(
                status,
                "claimed"
                    | "attempting"
                    | "dispatched"
                    | "completed"
                    | "cancelled"
                    | "failed"
                    | "unknown"
                    | "closed"
            ),
            "queue.add" | "queue.update" => matches!(
                status,
                "queued"
                    | "claimed"
                    | "blocked"
                    | "attempting"
                    | "dispatched"
                    | "completed"
                    | "cancelled"
                    | "failed"
                    | "unknown"
                    | "closed"
            ),
            _ => false,
        };
        if !valid {
            return Err(Error::Protocol);
        }
        if let Some(attempt) = self.attempt {
            if !dispatch
                || matches!(status, "queued" | "claimed" | "blocked")
                || !id(&attempt.attempt_id)
                || attempt.operation != saved.operation
                || !id(&attempt.binding_id)
                || prior.is_some_and(|(_, binding)| attempt.binding_id != binding)
                || attempt.turn_id != saved.turn
                || attempt.state != status
            {
                return Err(Error::Protocol);
            }
        } else if dispatch
            && matches!(
                status,
                "attempting" | "dispatched" | "completed" | "failed" | "unknown" | "closed"
            )
        {
            return Err(Error::Protocol);
        }
        Ok((saved, self.state))
    }
}

#[test]
fn live_receipt_requires_matching_target_state_and_attempt() {
    let lookup = Lookup {
        session_id: "1".repeat(32),
        request_id: "request".into(),
    };
    let accepted = Outcome {
        operation: "turn.steer".into(),
        turn: "2".repeat(32),
        state: "accepted",
        revision: 7,
        attempt: None,
    };
    let binding = "3".repeat(32);
    let receipt = json!({
        "ack":{"kind":"ack","version":VERSION,"status":"accepted","requestId":"request","revision":7,"turnId":accepted.turn},
        "state":"completed","operation":accepted.operation,
        "attempt":{"attemptId":"4".repeat(32),"state":"completed","bindingId":binding,"turnId":accepted.turn,"operation":accepted.operation}
    });
    let verify = |value: &Value| {
        http::decode::<Receipt>(VERSION, &serde_json::to_vec(value).unwrap())
            .unwrap()
            .control_status(&lookup, &accepted, &binding)
    };
    assert_eq!(verify(&receipt).unwrap(), "completed");
    for (pointer, bad) in [
        ("/ack/turnId", json!("5".repeat(32))),
        ("/ack/revision", json!(8)),
        ("/ack/requestId", json!("other")),
        ("/operation", json!("queue.update")),
        ("/attempt/bindingId", json!("6".repeat(32))),
        ("/attempt/turnId", json!("7".repeat(32))),
        ("/attempt/state", json!("unknown")),
        ("/attempt", Value::Null),
    ] {
        let mut other = receipt.clone();
        *other.pointer_mut(pointer).unwrap() = bad;
        assert!(matches!(verify(&other), Err(Error::Protocol)));
    }
    let mut other = receipt;
    other["ack"]["entryId"] = json!(accepted.turn);
    assert!(matches!(verify(&other), Err(Error::Protocol)));
    other["ack"].as_object_mut().unwrap().remove("entryId");
    other["state"] = json!("queued");
    other["attempt"] = Value::Null;
    assert!(matches!(verify(&other), Err(Error::Protocol)));
}
