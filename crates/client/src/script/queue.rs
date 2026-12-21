//! Metadata-only listing and one explicit, versioned mutation per private pipe.
use super::{Control, Error, Intent, Lookup, Outcome, Value, Wire, id, json, parse, unknown};
use serde::Deserialize;
use yiwocode_protocol::events::snapshot::Snapshot;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Edit {
    session_id: String,
    request_id: String,
    expected_revision: u64,
    entry_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cancel {
    session_id: String,
    request_id: String,
    expected_revision: u64,
    entry_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Decision {
    session_id: String,
    request_id: String,
    expected_revision: u64,
    approval_id: String,
    decision: String,
}

pub(super) enum Request {
    List(String),
    Write(Lookup, u64, Change),
}

pub(super) enum Change {
    Edit(String, String),
    Cancel(String),
    Decide(String, bool),
}

impl Request {
    pub fn decode(name: &str, raw: &str) -> Result<Self, Error> {
        let (session_id, request_id, revision, change) = match name {
            "queue-list" => {
                let list: List = parse(raw)?;
                if !id(&list.session_id) {
                    return Err(Error::ScriptUsage);
                }
                return Ok(Self::List(list.session_id));
            }
            "queue-edit" => {
                let e: Edit = parse(raw)?;
                if !id(&e.entry_id) || e.text.trim().is_empty() {
                    return Err(Error::ScriptUsage);
                }
                (
                    e.session_id,
                    e.request_id,
                    e.expected_revision,
                    Change::Edit(e.entry_id, e.text),
                )
            }
            "queue-cancel" => {
                let c: Cancel = parse(raw)?;
                if !id(&c.entry_id) {
                    return Err(Error::ScriptUsage);
                }
                (
                    c.session_id,
                    c.request_id,
                    c.expected_revision,
                    Change::Cancel(c.entry_id),
                )
            }
            "approval-respond" => {
                let d: Decision = parse(raw)?;
                if !id(&d.approval_id) {
                    return Err(Error::ScriptUsage);
                }
                let allow = match d.decision.as_str() {
                    "allow" => true,
                    "deny" => false,
                    _ => return Err(Error::ScriptUsage),
                };
                (
                    d.session_id,
                    d.request_id,
                    d.expected_revision,
                    Change::Decide(d.approval_id, allow),
                )
            }
            _ => return Err(Error::ScriptUsage),
        };
        let lookup = Lookup {
            session_id,
            request_id,
        };
        lookup.validate()?;
        if !(1..9_007_199_254_740_991).contains(&revision) {
            return Err(Error::ScriptUsage);
        }
        Ok(Self::Write(lookup, revision, change))
    }

    pub async fn run(self, wire: &Wire, token: &str) -> Result<(Value, u8), Error> {
        let (lookup, revision, change) = match self {
            Self::List(sid) => {
                let replay = wire.snapshot(token, &sid).await?;
                return Ok((list(replay.snapshot())?, 0));
            }
            Self::Write(lookup, revision, change) => (lookup, revision, change),
        };
        let conflict = || {
            (
                json!({"sessionId":lookup.session_id,"requestId":lookup.request_id,
            "state":"conflict","expectedRevision":revision}),
                4,
            )
        };
        let (control, text) = match change {
            Change::Edit(entry, text) => (Control::Replace(entry), text),
            Change::Cancel(entry) => (Control::Cancel(entry), String::new()),
            Change::Decide(prompt, allow) => {
                let replay = wire.snapshot(token, &lookup.session_id).await?;
                let state = replay.snapshot();
                let Some(current) = state
                    .approvals
                    .iter()
                    .find(|a| a.approval_id.as_str() == prompt)
                else {
                    if state.shared {
                        return Err(Error::Denied);
                    }
                    return Ok(conflict());
                };
                if !current.can_respond {
                    return Err(Error::Denied);
                }
                let choice = if allow { "allow" } else { "deny" };
                if state.revision != revision
                    || state.state.as_str() != "active"
                    || !state.active_turn.as_ref().is_some_and(|t| {
                        t.turn_id == current.turn_id
                            && matches!(t.state.as_str(), "waiting_approval" | "waiting_input")
                    })
                    || !current
                        .options
                        .as_ref()
                        .is_some_and(|opts| opts.iter().any(|opt| opt.as_str() == choice))
                {
                    return Ok(conflict());
                }
                (
                    Control::Approval {
                        turn: current.turn_id.as_str().into(),
                        prompt,
                        allow,
                    },
                    String::new(),
                )
            }
        };
        let command = lookup.command(revision, Intent::Control(&control, &text))?;
        match wire.submit_turn(token, &lookup, command).await {
            Ok(ack) => Ok(output(&lookup, &ack, "accepted")),
            Err(Error::Conflict) => Ok(conflict()),
            Err(e @ (Error::Denied | Error::RateLimited | Error::Status(400 | 404 | 422))) => {
                Err(e)
            }
            Err(_) => Ok(unknown(&lookup.request_id, Some(&lookup.session_id))),
        }
    }
}

fn list(state: &Snapshot) -> Result<Value, Error> {
    let mut queue = Vec::new();
    for entry in &state.queue {
        if state.shared
            || !id(entry.entry_id.as_str())
            || !id(entry.binding_id.as_str())
            || !matches!(
                entry.state.as_str(),
                "queued" | "claimed" | "blocked" | "attempting" | "unknown"
            )
            || !(1..=state.revision).contains(&entry.revision)
        {
            return Err(Error::Protocol);
        }
        queue.push(
            json!({"entryId":entry.entry_id,"bindingId":entry.binding_id,
            "revision":entry.revision,"state":entry.state}),
        );
    }
    let mut approvals = Vec::new();
    for a in &state.approvals {
        if !id(a.approval_id.as_str())
            || !id(a.turn_id.as_str())
            || a.options.as_ref().is_some_and(|items| {
                items
                    .iter()
                    .any(|s| !matches!(s.as_str(), "allow" | "deny"))
            })
        {
            return Err(Error::Protocol);
        }
        let mut view =
            json!({"approvalId":a.approval_id,"turnId":a.turn_id,"canRespond":a.can_respond});
        if let Some(options) = &a.options {
            view["options"] = json!(options);
        }
        approvals.push(view);
    }
    Ok(
        json!({"sessionId":state.session_id,"revision":state.revision,"queue":queue,"approvals":approvals}),
    )
}

pub(super) fn output(lookup: &Lookup, ack: &Outcome, state: &str) -> (Value, u8) {
    let target = if ack.operation.starts_with("queue.") {
        "entryId"
    } else {
        "turnId"
    };
    let status = match state {
        "unknown" | "closed" => 6,
        "failed" => 1,
        _ => 0,
    };
    (
        json!({"sessionId":lookup.session_id,"requestId":lookup.request_id,
        "revision":ack.revision,"operation":ack.operation,"state":state,(target):ack.turn}),
        status,
    )
}
