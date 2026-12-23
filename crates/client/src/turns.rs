//! Correlate command acknowledgements and receipt reads. Only a receipt
//! can establish a terminal state. Never re-submit after transport loss.

mod control;
pub(crate) mod reconcile;
pub(crate) use control::Control;

use crate::{
    Error,
    sessions::{id, key},
    wire::Wire,
};
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{
    VERSION,
    command::{Command, Route},
    http,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Lookup {
    pub session_id: String,
    pub request_id: String,
}

pub(crate) struct Submission {
    body: String,
    operation: &'static str,
    revision: u64,
    target: Option<String>,
}

impl Lookup {
    pub fn validate(&self) -> Result<(), Error> {
        if !id(&self.session_id)
            || !key(&self.request_id)
            || matches!(self.request_id.as_str(), "." | "..")
        {
            return Err(Error::ScriptUsage);
        }
        Ok(())
    }

    pub fn command(&self, revision: u64, intent: Intent<'_>) -> Result<Submission, Error> {
        self.validate()?;
        let (kind, payload) = match intent {
            Intent::Send(text, settings) if !text.is_empty() && settings.valid() => {
                let mut payload = json!({"content":[{"type":"text","text":text}]});
                if settings.changed() {
                    payload["overrides"] = serde_json::to_value(settings)?;
                }
                ("turn.start", payload)
            }
            Intent::Composed(payload) => ("turn.start", payload.clone()),
            Intent::Compact => (
                "turn.start",
                json!({"content":[{"type":"native_command","name":"compact"}]}),
            ),
            Intent::Control(action, value) => (action.operation(), action.payload(value)?),
            Intent::Interrupt(turn) if id(turn) => ("turn.interrupt", json!({"turnId":turn})),
            _ => return Err(Error::ScriptUsage),
        };
        let body = json!({"kind":"command","version":VERSION,"sessionId":self.session_id,
            "id":self.request_id,"expectedRevision":revision,"type":kind,"payload":payload})
        .to_string();
        if body.len() > 16 * 1024 {
            return Err(Error::ScriptUsage);
        }
        let route = Route::Http {
            version: VERSION,
            session_id: &self.session_id,
            idempotency_key: Some(&self.request_id),
        };
        Command::decode(route, (), body.as_bytes()).map_err(|_| Error::ScriptUsage)?;
        let target = match intent {
            Intent::Interrupt(id) => Some(id.to_owned()),
            Intent::Send(..) | Intent::Composed(_) | Intent::Compact => None,
            Intent::Control(action, _) => action.target(),
        };
        Ok(Submission {
            body,
            operation: kind,
            revision,
            target,
        })
    }
}

pub(crate) enum Intent<'a> {
    Composed(&'a Value),
    Compact,
    Send(&'a str, &'a crate::profiles::Overrides),
    Interrupt(&'a str),
    Control(&'a Control, &'a str),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ack {
    version: u64,
    kind: String,
    request_id: String,
    revision: u64,
    status: String,
    turn_id: Option<String>,
    entry_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    attempt_id: String,
    operation: String,
    binding_id: String,
    turn_id: String,
    state: String,
}

#[derive(Deserialize)]
struct Receipt {
    ack: Ack,
    operation: String,
    state: String,
    attempt: Option<Attempt>,
}

pub(crate) enum Readback {
    Control(Outcome, String),
    Turn(Outcome),
    Handoff(crate::inputs::handoff::Delivery),
}

pub(crate) struct Outcome {
    pub operation: String,
    pub state: &'static str,
    pub turn: String,
    pub revision: u64,
    pub attempt: Option<String>,
}

impl Ack {
    fn validate(self, lookup: &Lookup, operation: String) -> Result<Outcome, Error> {
        let target = match (self.turn_id, self.entry_id, operation.starts_with("queue.")) {
            (Some(turn), None, false) => turn,
            (None, Some(entry), true) => entry,
            _ => return Err(Error::Protocol),
        };
        if self.version != VERSION
            || self.kind != "ack"
            || self.request_id != lookup.request_id
            || self.status != "accepted"
            || !id(&target)
            || self.revision > 9_007_199_254_740_991
        {
            return Err(Error::Protocol);
        }
        Ok(Outcome {
            operation,
            state: "accepted",
            turn: target,
            revision: self.revision,
            attempt: None,
        })
    }
}

impl Receipt {
    fn outcome(self, lookup: &Lookup) -> Result<Outcome, Error> {
        let mut result = self.ack.validate(lookup, self.operation.clone())?;
        result.state = match (self.operation.as_str(), self.state.as_str()) {
            ("turn.start", "queued" | "accepted" | "claimed" | "attempting" | "dispatched")
            | ("turn.interrupt", "cancelling") => "accepted",
            // Completion can win the race with an accepted interruption.
            ("turn.start" | "turn.interrupt", "completed") => "completed",
            ("turn.start", "cancelled") | ("turn.interrupt", "interrupted") => "interrupted",
            ("turn.start" | "turn.interrupt", "failed") | ("turn.start", "blocked") => "failed",
            ("turn.start", "unknown" | "closed") | ("turn.interrupt", "unknown" | "closed") => {
                "unknown"
            }
            _ => return Err(Error::Protocol),
        };
        if let Some(attempt) = self.attempt {
            if self.operation != "turn.start"
                || attempt.operation != self.operation
                || !id(&attempt.binding_id)
                || !id(&attempt.attempt_id)
                || attempt.turn_id != result.turn
                || attempt.state != self.state
            {
                return Err(Error::Protocol);
            }
            result.attempt = Some(attempt.attempt_id);
        } else if self.operation == "turn.start"
            && matches!(
                self.state.as_str(),
                "attempting" | "dispatched" | "completed" | "unknown" | "closed"
            )
        {
            return Err(Error::Protocol);
        }
        Ok(result)
    }
}

impl Outcome {
    pub fn output(&self, lookup: &Lookup) -> Value {
        let mut value = json!({"state":self.state,"sessionId":lookup.session_id,"requestId":lookup.request_id,
            "turnId":self.turn,"revision":self.revision});
        if let Some(id) = &self.attempt {
            value["attemptId"] = json!(id);
        }
        value
    }
}

impl Wire {
    pub(crate) async fn submit_turn(
        &self,
        token: &str,
        lookup: &Lookup,
        submission: Submission,
    ) -> Result<Outcome, Error> {
        let path = format!("sessions/{}/commands", lookup.session_id);
        let raw = self
            .exchange(
                &path,
                Some(submission.body),
                Some(token),
                202,
                Some(&lookup.request_id),
            )
            .await?;
        let outcome = http::decode::<Ack>(VERSION, &raw)?
            .validate(lookup, submission.operation.to_owned())?;
        if outcome.revision != submission.revision + 1
            || submission.target.is_some_and(|t| t != outcome.turn)
        {
            return Err(Error::Protocol);
        }
        Ok(outcome)
    }

    pub(crate) async fn receipt(&self, token: &str, lookup: &Lookup) -> Result<Readback, Error> {
        lookup.validate()?;
        let path = format!(
            "sessions/{}/commands/{}",
            lookup.session_id, lookup.request_id
        );
        let raw = self.request(&path, None, Some(token), 200).await?;
        #[derive(Deserialize)]
        struct Header {
            operation: String,
        }
        if http::decode::<Header>(VERSION, &raw)?.operation == "handoff.confirm" {
            return crate::inputs::handoff::Delivery::decode(&raw, lookup).map(Readback::Handoff);
        }
        let receipt = http::decode::<Receipt>(VERSION, &raw)?;
        if matches!(
            receipt.operation.as_str(),
            "queue.add"
                | "queue.update"
                | "queue.cancel"
                | "approval.respond"
                | "input.respond"
                | "turn.steer"
                | "turn.follow_up"
        ) {
            let (ack, state) = receipt.checked_control(lookup, None)?;
            return Ok(Readback::Control(ack, state));
        }
        receipt.outcome(lookup).map(Readback::Turn)
    }
}
