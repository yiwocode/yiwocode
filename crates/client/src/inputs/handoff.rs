//! Owner-only transfers. Bind both client surfaces to the same complete
//! review. A verification is never consent to a different reservation.
mod manifest;
use super::Room;
use crate::{
    Error,
    sessions::{id, key},
    turns::{Lookup, Readback},
};
use data_encoding::HEXLOWER;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use yiwocode_protocol::{
    VERSION,
    command::{Command, Route},
    http,
};

fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Draft {
    #[serde(skip_serializing)]
    pub session_id: String,
    #[serde(skip_serializing)]
    pub expected_revision: u64,
    pub target_profile_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_effort: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_profile_revision: Option<u64>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub summary: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub first_message: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub references: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub selection: Option<Vec<String>>,
}

#[derive(Default, Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(try_from = "String")]
pub(crate) enum Mode {
    #[default]
    Summary,
    Empty,
    Full,
}
impl TryFrom<String> for Mode {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "Summary" => Ok(Self::Summary),
            "Empty" => Ok(Self::Empty),
            "Full" => Ok(Self::Full),
            _ => Err("invalid mode"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Ticket {
    pub session_id: String,
    pub expected_revision: u64,
    pub preview_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Consent {
    pub session_id: String,
    pub expected_revision: u64,
    pub preview_id: String,
    pub confirm_digest: String,
    pub request_id: String,
}

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|x| x.is_ascii_digit() || matches!(x, b'a'..=b'f'))
}
fn distinct(v: &[String], max: usize) -> bool {
    (1..=max).contains(&v.len())
        && v.iter()
            .enumerate()
            .all(|(i, x)| !x.trim().is_empty() && !v[..i].contains(x))
}
impl Draft {
    pub fn validate(&self) -> Result<(), Error> {
        let valid = match self.mode {
            Mode::Summary => {
                self.selection.is_none()
                    && self.references.as_deref().is_none_or(|v| distinct(v, 8))
                    && self.summary.as_ref().is_none_or(|s| !s.trim().is_empty())
            }
            Mode::Full => {
                self.summary.is_none()
                    && self.references.is_none()
                    && self.selection.as_deref().is_some_and(|v| distinct(v, 20))
            }
            Mode::Empty => {
                self.summary.is_none() && self.references.is_none() && self.selection.is_none()
            }
        };
        if valid
            && id(&self.session_id)
            && key(&self.target_profile_id)
            && self.target_profile_revision.is_none_or(|r| {
                self.target_profile_id == "rpi" && (1..=9_007_199_254_740_991).contains(&r)
            })
            && match (
                self.target_profile_id.as_str(),
                self.target_model.as_deref(),
                self.target_effort.as_deref(),
            ) {
                ("rpi", Some(m), Some(e)) => crate::sessions::valid_rpi_target(m, e),
                ("claude", Some(m), Some(e)) => crate::sessions::valid_claude_target(m, e),
                ("rpi" | "claude", _, _) => false,
                (_, None, None) => true,
                _ => false,
            }
            && self
                .first_message
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty())
        {
            Ok(())
        } else {
            Err(Error::ScriptUsage)
        }
    }
}
impl Ticket {
    pub fn validate(&self) -> Result<(), Error> {
        if id(&self.session_id) && hash(&self.preview_id) {
            Ok(())
        } else {
            Err(Error::ScriptUsage)
        }
    }
}
impl Consent {
    pub fn validate(&self) -> Result<(), Error> {
        if hash(&self.preview_id) && hash(&self.confirm_digest) {
            self.lookup().validate()
        } else {
            Err(Error::ScriptUsage)
        }
    }
    pub fn lookup(&self) -> Lookup {
        Lookup {
            session_id: self.session_id.clone(),
            request_id: self.request_id.clone(),
        }
    }
}

fn refusal(error: Error) -> Error {
    match error {
        Error::Status(410) => Error::PreviewExpired(Box::new(error)),
        Error::Status(413) => Error::TransferSize(Box::new(error)),
        Error::Status(422) => Error::TransferContent(Box::new(error)),
        other => other,
    }
}

impl Room<'_> {
    fn idle(&self, session: &str, revision: u64) -> Result<(), Error> {
        if self.session()? != session
            || self.state.revision != revision
            || self.state.active_turn.is_some()
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn fingerprint(&self, view: &Value) -> Result<String, Error> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(self.token.as_bytes()).map_err(|_| Error::Denied)?;
        mac.update(b"yiwo.terminal.handoff.v1\0");
        mac.update(
            json!([
                self.wire.server,
                self.wire.address.clone(),
                self.wire.user,
                self.state.epoch.as_str(),
                view
            ])
            .to_string()
            .as_bytes(),
        );
        Ok(HEXLOWER.encode(&mac.finalize().into_bytes()))
    }

    pub async fn close_unknown(&self, attempt: &str, request: &str) -> Result<(), Error> {
        let session = self.session()?;
        let revision = self.state.revision;
        self.idle(session, revision)?;
        if !id(attempt)
            || !self.state.handoff.as_ref().is_some_and(|h| {
                h.state.as_str() == "unknown"
                    && h.attempt_id.as_ref().map(|v| v.as_str()) == Some(attempt)
            })
        {
            return Err(Error::Conflict);
        }
        let body=json!({"kind":"command","version":VERSION,"sessionId":session,"type":"dispatch.resolve","id":request,
            "expectedRevision":revision,"payload":{"attemptId":attempt,"decision":"closeWithoutRetry","acknowledgeRisk":true}}).to_string();
        let path = format!("sessions/{session}/commands");
        if let Err(
            e @ (Error::Denied | Error::Conflict | Error::RateLimited | Error::Status(400..=499)),
        ) = self
            .wire
            .exchange(&path, Some(body), Some(self.token), 202, Some(request))
            .await
        {
            return Err(e);
        }
        let data = self
            .wire
            .exchange(
                &format!("{path}/{request}"),
                None,
                Some(self.token),
                200,
                None,
            )
            .await?;
        let receipt: Value = http::decode(VERSION, &data)?;
        if receipt["operation"] != "dispatch.resolve"
            || receipt["state"] != "closed"
            || receipt["ack"]
                != json!({"kind":"ack","version":VERSION,"requestId":request,"status":"accepted","revision":revision+1,"handoffAttemptId":attempt})
            || receipt["attempt"]
                != json!({"bindingId":self.state.binding.binding_id.as_str(),"attemptId":attempt,"state":"closed","operation":"handoff.confirm"})
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    pub async fn reserve(&self, draft: &Draft) -> Result<Value, Error> {
        draft.validate()?;
        self.idle(&draft.session_id, draft.expected_revision)?;
        if self.state.handoff.is_some()
            || draft.selection.iter().flatten().any(|key| {
                !self
                    .state
                    .recent_items
                    .iter()
                    .any(|item| item.item_id.as_str() == key)
            })
        {
            return Err(Error::Conflict);
        }
        let mut view = self
            .wire
            .hold(
                self.token,
                &format!("sessions/{}/handoffs", draft.session_id),
                self.state.revision,
                Some(serde_json::to_string(draft)?),
                false,
            )
            .await
            .map_err(refusal)?;
        manifest::validate(&view, self.state, draft)?;
        view["confirmDigest"] = json!(self.fingerprint(&view)?);
        Ok(view)
    }

    pub async fn cancel(&self, ticket: &Ticket) -> Result<Value, Error> {
        ticket.validate()?;
        self.idle(&ticket.session_id, ticket.expected_revision)?;
        let path = format!(
            "sessions/{}/handoffs/{}",
            ticket.session_id, ticket.preview_id
        );
        let reply = self
            .wire
            .hold(self.token, &path, ticket.expected_revision, None, true)
            .await
            .map_err(refusal)?;
        let expected = json!({"state":"cancelled","revision":ticket.expected_revision+1});
        if reply != expected {
            return Err(Error::Protocol);
        }
        Ok(expected)
    }

    pub async fn confirm(
        &self,
        c: &Consent,
        interrupt: impl Future<Output = std::io::Result<()>>,
    ) -> Result<Delivery, Error> {
        c.validate()?;
        self.idle(&c.session_id, c.expected_revision)?;
        let held = self.state.handoff.as_ref().ok_or(Error::Conflict)?;
        let path = format!("sessions/{}/handoffs/{}/verify", c.session_id, c.preview_id);
        let view = self
            .wire
            .hold(self.token, &path, c.expected_revision, None, false)
            .await
            .map_err(refusal)?;
        if view["previewId"] != c.preview_id
            || view["revision"] != c.expected_revision
            || view["sessionId"] != c.session_id
            || view["sourceBindingId"] != self.state.binding.binding_id.as_str()
            || view["targetProfileId"] != held.target_profile_id.as_str()
            || view["transfer"]["mode"] != held.mode.as_str()
            || self.fingerprint(&view)? != c.confirm_digest
        {
            return Err(Error::Conflict);
        }
        let lookup = c.lookup();
        let body=json!({"kind":"command","version":VERSION,"sessionId":c.session_id,"type":"handoff.confirm","id":c.request_id,
            "expectedRevision":c.expected_revision,"payload":{"previewId":c.preview_id}}).to_string();
        Command::decode(
            Route::Http {
                version: VERSION,
                session_id: &c.session_id,
                idempotency_key: Some(&c.request_id),
            },
            (),
            body.as_bytes(),
        )
        .map_err(|_| Error::ScriptUsage)?;
        interrupt.await?;
        let path = format!("sessions/{}/commands", c.session_id);
        let accepted = match self
            .wire
            .exchange(
                &path,
                Some(body),
                Some(self.token),
                202,
                Some(&c.request_id),
            )
            .await
        {
            Ok(raw) => Some(raw),
            Err(
                e @ (Error::Denied
                | Error::Conflict
                | Error::RateLimited
                | Error::Status(400..=499)),
            ) => return Err(refusal(e)),
            Err(_) => None,
        };
        // A missing acknowledgement permits only a read of this request.
        if let Ok(Readback::Handoff(result)) = self.wire.receipt(self.token, &lookup).await
            && result.revision == c.expected_revision + 1
            && result.binding == self.state.binding.binding_id.as_str()
            && accepted.as_ref().is_none_or(|raw| {
                http::decode::<Value>(VERSION, raw).is_ok_and(|ack| ack == result.ack)
            })
        {
            return Ok(result);
        }
        Ok(Delivery {
            state: "unknown",
            binding: String::new(),
            attempt: None,
            revision: 0,
            ack: Value::Null,
        })
    }
}

pub(crate) struct Delivery {
    pub state: &'static str,
    binding: String,
    attempt: Option<String>,
    revision: u64,
    ack: Value,
}
impl Delivery {
    pub fn decode(raw: &[u8], lookup: &Lookup) -> Result<Self, Error> {
        let receipt: Value = http::decode(VERSION, raw)?;
        let ack = &receipt["ack"];
        let attempt = &receipt["attempt"];
        let state = match receipt["state"].as_str() {
            Some("completed") => "completed",
            Some("failed") => "failed",
            Some("unknown") => "unknown",
            Some("closed") => "closed",
            _ => return Err(Error::Protocol),
        };
        let binding = attempt["bindingId"]
            .as_str()
            .filter(|s| id(s))
            .ok_or(Error::Protocol)?;
        let aid = attempt["attemptId"]
            .as_str()
            .filter(|s| id(s))
            .ok_or(Error::Protocol)?;
        let revision = ack["revision"]
            .as_u64()
            .filter(|r| *r <= 9_007_199_254_740_991)
            .ok_or(Error::Protocol)?;
        if receipt["operation"] != "handoff.confirm"
            || *attempt
                != json!({"bindingId":binding,"attemptId":aid,"state":state,"operation":"handoff.confirm"})
            || *ack
                != json!({"kind":"ack","version":VERSION,"requestId":lookup.request_id,"status":"accepted","revision":revision,"handoffAttemptId":aid})
        {
            return Err(Error::Protocol);
        }
        Ok(Self {
            state,
            binding: binding.into(),
            attempt: Some(aid.into()),
            revision,
            ack: ack.clone(),
        })
    }
    pub fn output(self, lookup: &Lookup) -> (Value, u8) {
        let mut out = json!({"state":self.state,"sessionId":lookup.session_id,"requestId":lookup.request_id,"operation":"handoff.confirm"});
        if let Some(a) = self.attempt {
            out["attemptId"] = json!(a);
            out["revision"] = json!(self.revision);
            out["bindingId"] = json!(self.binding);
        }
        let code = match self.state {
            "completed" => 0,
            "failed" => 1,
            _ => 6,
        };
        (out, code)
    }
}
