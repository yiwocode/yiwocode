//! One request on a private pipe. The caller owns the platform device and
//! supplies an access token explicitly scoped to the selected connection.

mod administration;
mod queue;

use crate::{
    Error,
    directory::Directory,
    inputs::{Room, files, handoff, native},
    sessions::{id, key},
    turns::{
        Control, Intent, Lookup, Outcome, Readback, Submission,
        reconcile::{Frozen, RISK, evidence},
    },
    wire::Wire,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Read, Write},
    time::Duration,
};
use yiwocode_protocol::{Text, VERSION, http};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input<'a> {
    identity: String,
    access_token: Text,
    #[serde(borrow)]
    request: &'a serde_json::value::RawValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    workspace_id: String,
    profile_id: String,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendRequest {
    session_id: String,
    request_id: String,
    expected_revision: u64,
    text: String,
    #[serde(default, deserialize_with = "crate::profiles::turn_settings")]
    overrides: crate::profiles::Overrides,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Interrupt {
    session_id: String,
    request_id: String,
    expected_revision: u64,
    turn_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inspect {
    session_id: String,
    #[serde(default, deserialize_with = "present_string")]
    attempt_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Resolve {
    session_id: String,
    request_id: String,
    expected_revision: u64,
    epoch: String,
    through_seq: u64,
    attempt_id: String,
    decision: String,
    acknowledge_risk: bool,
}

fn present_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

enum Operation {
    Administration(Box<administration::Request>),
    Queue(queue::Request),
    Settings,
    Git(Box<crate::git::Command>),
    Review(crate::review::Request),
    Preview(Box<handoff::Draft>),
    Confirm(handoff::Consent),
    Cancel(handoff::Ticket),
    Files(Box<files::Request>, files::Selection),
    Catalog(String),
    Native(native::Query),
    Inspect(Inspect),
    Resolve(Resolve),
    Create(Create),
    Turn(Lookup, Option<Submission>),
}

fn parse<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, Error> {
    http::decode(VERSION, raw.as_bytes()).map_err(|_| Error::ScriptUsage)
}

fn operation(name: &str, request: &str, wait: bool) -> Result<Operation, Error> {
    Ok(match name {
        "user-list" | "user-role" | "user-disable" | "member-list" | "member-grant"
        | "member-remove" | "device-list" | "device-revoke" | "audit" | "settings-update"
            if !wait =>
        {
            Operation::Administration(Box::new(administration::Request::decode(name, request)?))
        }
        "queue-list" | "queue-edit" | "queue-cancel" | "approval-respond" if !wait => {
            Operation::Queue(queue::Request::decode(name, request)?)
        }
        "settings" if !wait => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Empty {}
            let _: Empty = parse(request)?;
            Operation::Settings
        }
        "git-trees" | "git-preview" | "git-confirm" | "git-receipt" if !wait => {
            Operation::Git(Box::new(crate::git::Command::parse(name, request)?))
        }
        "handoff-preview" if !wait => {
            let draft: handoff::Draft = parse(request)?;
            draft.validate()?;
            Operation::Preview(Box::new(draft))
        }
        "handoff-confirm" if !wait => {
            let c: handoff::Consent = parse(request)?;
            c.validate()?;
            Operation::Confirm(c)
        }
        "handoff-cancel" if !wait => {
            let ticket: handoff::Ticket = parse(request)?;
            ticket.validate()?;
            Operation::Cancel(ticket)
        }
        "review" if !wait => {
            let input: crate::review::Request = parse(request)?;
            input
                .query
                .route(&input.target)
                .map_err(|_| Error::ScriptUsage)?;
            Operation::Review(input)
        }
        "files" if !wait => {
            let mut body: files::Request = parse(request)?;
            let selection = body.selection()?;
            Operation::Files(Box::new(body), selection)
        }
        "catalog" if !wait => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Catalog {
                session_id: String,
            }
            let body: Catalog = parse(request)?;
            if !id(&body.session_id) {
                return Err(Error::ScriptUsage);
            }
            Operation::Catalog(body.session_id)
        }
        "native" if !wait => {
            let body: native::Query = parse(request)?;
            if body.command != "/status" || !id(&body.binding_id) {
                return Err(Error::ScriptUsage);
            }
            Lookup {
                session_id: body.session_id.clone(),
                request_id: body.request_id.clone(),
            }
            .validate()?;
            Operation::Native(body)
        }
        "create" if !wait => {
            let body: Create = parse(request)?;
            if !id(&body.workspace_id) || !key(&body.profile_id) || !key(&body.request_id) {
                return Err(Error::ScriptUsage);
            }
            Operation::Create(body)
        }
        "send" => {
            let body: SendRequest = parse(request)?;
            let lookup = Lookup {
                session_id: body.session_id,
                request_id: body.request_id,
            };
            let cmd = lookup.command(
                body.expected_revision,
                Intent::Send(&body.text, &body.overrides),
            )?;
            Operation::Turn(lookup, Some(cmd))
        }
        "interrupt" => {
            let body: Interrupt = parse(request)?;
            let lookup = Lookup {
                session_id: body.session_id,
                request_id: body.request_id,
            };
            let cmd = lookup.command(body.expected_revision, Intent::Interrupt(&body.turn_id))?;
            Operation::Turn(lookup, Some(cmd))
        }
        "inspect" if !wait => {
            let body: Inspect = parse(request)?;
            if !id(&body.session_id) || body.attempt_id.as_deref().is_some_and(|v| !id(v)) {
                return Err(Error::ScriptUsage);
            }
            Operation::Inspect(body)
        }
        "resolve" if !wait => {
            let body: Resolve = parse(request)?;
            if !id(&body.attempt_id)
                || !body.acknowledge_risk
                || body.decision != "closeWithoutRetry"
                || !key(&body.epoch)
            {
                return Err(Error::ScriptUsage);
            }
            Lookup {
                session_id: body.session_id.clone(),
                request_id: body.request_id.clone(),
            }
            .validate()?;
            Operation::Resolve(body)
        }
        "watch" => {
            let lookup: Lookup = parse(request)?;
            lookup.validate()?;
            Operation::Turn(lookup, None)
        }
        _ => return Err(Error::ScriptUsage),
    })
}

fn unknown(request: &str, session: Option<&str>) -> (Value, u8) {
    (
        json!({"state":"unknown","requestId":request,"sessionId":session}),
        6,
    )
}

fn uncertain(error: &Error) -> bool {
    matches!(
        error,
        Error::Transport(_)
            | Error::Timeout(_)
            | Error::Io(_)
            | Error::Protocol
            | Error::Decode(_)
            | Error::Json(_)
            | Error::IncompleteError(_)
            | Error::Status(500..=599)
    )
}

// Receipt reads follow a potentially successful write. A new TLS handshake
// failure cannot tell us whether that write took effect.
fn receipt_uncertain(error: &Error) -> bool {
    matches!(error, Error::Tls(_)) || uncertain(error)
}

async fn watch(
    wire: &Wire,
    token: &str,
    lookup: &Lookup,
    mut prior: Option<Outcome>,
    wait: bool,
) -> Result<(Value, u8), Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(current) = prior.as_ref() {
            let status = match current.state {
                "accepted" if wait => None,
                "accepted" | "completed" | "interrupted" => Some(0),
                "failed" => Some(1),
                _ => Some(6),
            };
            if let Some(status) = status {
                return Ok((current.output(lookup), status));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        match tokio::time::timeout_at(deadline, wire.receipt(token, lookup)).await {
            Err(_) => {
                return Ok(unknown(&lookup.request_id, Some(&lookup.session_id)));
            }
            Ok(Err(e)) if receipt_uncertain(&e) => {
                return Ok(unknown(&lookup.request_id, Some(&lookup.session_id)));
            }
            Ok(Err(e)) => return Err(e),
            Ok(Ok(Readback::Control(ack, state))) => {
                if prior.is_some() {
                    return Ok(unknown(&lookup.request_id, Some(&lookup.session_id)));
                }
                return Ok(queue::output(lookup, &ack, &state));
            }
            Ok(Ok(Readback::Handoff(result))) => {
                if prior.is_some() {
                    return Ok(unknown(&lookup.request_id, Some(&lookup.session_id)));
                }
                return Ok(result.output(lookup));
            }
            Ok(Ok(Readback::Turn(next))) => {
                if prior.as_ref().is_some_and(|old| {
                    old.turn != next.turn
                        || old.revision != next.revision
                        || old.operation != next.operation
                        || (old.attempt.is_some() && old.attempt != next.attempt)
                }) {
                    return Ok(unknown(&lookup.request_id, Some(&lookup.session_id)));
                }
                prior = Some(next);
            }
        }
    }
}

async fn resolve(wire: &Wire, token: &str, body: Resolve) -> Result<(Value, u8), Error> {
    let lookup = Lookup {
        session_id: body.session_id,
        request_id: body.request_id,
    };
    let replay = wire.snapshot(token, &lookup.session_id).await?;
    let state = replay.snapshot();
    let target = Frozen::current(state).ok_or(Error::Conflict)?;
    if state.epoch.as_str() != body.epoch
        || state.revision != body.expected_revision
        || target.through != body.through_seq
        || target.attempt != body.attempt_id
    {
        return Err(Error::Conflict);
    }
    wire.recent_events(token, state).await?;
    let action = Control::Resolve(target);
    let command = lookup.command(state.revision, Intent::Control(&action, &body.attempt_id))?;
    let lost = || unknown(&lookup.request_id, Some(&lookup.session_id));
    let accepted = match wire.submit_turn(token, &lookup, command).await {
        Ok(result) => result,
        Err(e) if uncertain(&e) => return Ok(lost()),
        Err(e) => return Err(e),
    };
    if wire
        .verify_control(
            token,
            &lookup,
            &accepted,
            state.binding.binding_id.as_str(),
            &action,
        )
        .await
        .is_err()
    {
        return Ok(lost());
    }
    Ok((
        json!({"state":"closed","originalOutcome":"unknown","sessionId":lookup.session_id,
        "requestId":lookup.request_id,"attemptId":body.attempt_id,"revision":accepted.revision,"turnId":accepted.turn}),
        0,
    ))
}

async fn execute(
    wire: &Wire,
    token: &str,
    op: Operation,
    wait: bool,
) -> Result<(Value, u8), Error> {
    wire.request("auth/target", None, None, 204).await?;
    wire.request("auth/target", None, Some(token), 204).await?;
    match op {
        Operation::Queue(request) => request.run(wire, token).await,
        Operation::Administration(command) => command.run(wire, token).await,
        Operation::Settings => Ok((serde_json::to_value(wire.settings(token).await?)?, 0)),
        Operation::Git(command) => command.run(wire, token).await,
        Operation::Review(input) => {
            let page = input.query.load(wire, token, &input.target).await?;
            Ok((serde_json::to_value(page)?, 0))
        }
        Operation::Preview(draft) => {
            let replay = wire.snapshot(token, &draft.session_id).await?;
            let room = Room {
                wire,
                token,
                state: replay.snapshot(),
            };
            Ok((room.reserve(&draft).await?, 0))
        }
        Operation::Cancel(ticket) => {
            let replay = wire.snapshot(token, &ticket.session_id).await?;
            let room = Room {
                wire,
                token,
                state: replay.snapshot(),
            };
            Ok((room.cancel(&ticket).await?, 0))
        }
        Operation::Confirm(c) => {
            let replay = wire.snapshot(token, &c.session_id).await?;
            let room = Room {
                wire,
                token,
                state: replay.snapshot(),
            };
            Ok(room
                .confirm(&c, std::future::ready(Ok(())))
                .await?
                .output(&c.lookup()))
        }
        Operation::Catalog(session) => {
            let replay = wire.snapshot(token, &session).await?;
            let room = Room {
                wire,
                token,
                state: replay.snapshot(),
            };
            Ok((room.catalog().await?, 0))
        }
        Operation::Native(query) => {
            let replay = wire.snapshot(token, &query.session_id).await?;
            let room = Room {
                wire,
                token,
                state: replay.snapshot(),
            };
            Ok((room.status(&query).await?, 0))
        }
        Operation::Files(body, selection) => {
            let replay = wire.snapshot(token, &body.session_id).await?;
            let room = Room {
                wire,
                token,
                state: replay.snapshot(),
            };
            match room
                .files(
                    &selection,
                    &body.overrides,
                    body.confirm_digest.as_deref(),
                    std::future::ready(Ok(())),
                )
                .await
            {
                Ok(result) => Ok((result, 0)),
                Err(Error::UploadUnconfirmed(..)) => {
                    Ok(unknown(&body.request_id, Some(&body.session_id)))
                }
                Err(e) => Err(e),
            }
        }
        Operation::Resolve(body) => resolve(wire, token, body).await,
        Operation::Inspect(body) => {
            let replay = wire.snapshot(token, &body.session_id).await?;
            let state = replay.snapshot();
            let target = Frozen::current(state).ok_or(Error::Conflict)?;
            if body
                .attempt_id
                .is_some_and(|attempt| attempt != target.attempt)
            {
                return Err(Error::Conflict);
            }
            let events = wire.recent_events(token, state).await?;
            Ok((
                json!({"state":"unknown","sessionId":body.session_id,"attemptId":target.attempt,
                "turnId":target.turn,"operation":target.operation,"bindingId":target.binding,
                "epoch":state.epoch,"throughSeq":target.through,"revision":state.revision,
                "events":evidence(&events),"risk":RISK}),
                6,
            ))
        }
        Operation::Create(body) => {
            match wire
                .create(
                    token,
                    &body.workspace_id,
                    &body.profile_id,
                    None,
                    None,
                    &body.request_id,
                )
                .await
            {
                Ok(row) => Ok((
                    json!({"state":"created","sessionId":row["id"],"revision":row["revision"],"requestId":body.request_id}),
                    0,
                )),
                Err(e) if uncertain(&e) => Ok(unknown(&body.request_id, None)),
                Err(e) => Err(e),
            }
        }
        Operation::Turn(lookup, body) => {
            let prior = if let Some(body) = body {
                match wire.submit_turn(token, &lookup, body).await {
                    Ok(ack) => Some(ack),
                    Err(e) if uncertain(&e) => {
                        return Ok(unknown(&lookup.request_id, Some(&lookup.session_id)));
                    }
                    Err(e) => return Err(e),
                }
            } else {
                None
            };
            watch(wire, token, &lookup, prior, wait).await
        }
    }
}

pub(crate) fn run(mut args: impl Iterator<Item = OsString>) -> Result<u8, Error> {
    let name = args
        .next()
        .and_then(|n| n.into_string().ok())
        .ok_or(Error::ScriptUsage)?;
    let wait = match args.next() {
        None => false,
        Some(flag) if flag == "--wait" && args.next().is_none() => true,
        _ => return Err(Error::ScriptUsage),
    };
    if io::stdin().is_terminal()
        || !matches!(
            name.as_str(),
            "create"
                | "send"
                | "watch"
                | "interrupt"
                | "inspect"
                | "resolve"
                | "review"
                | "settings"
                | "user-list"
                | "user-role"
                | "user-disable"
                | "member-list"
                | "member-grant"
                | "member-remove"
                | "device-list"
                | "device-revoke"
                | "audit"
                | "settings-update"
                | "queue-list"
                | "queue-edit"
                | "queue-cancel"
                | "approval-respond"
                | "git-trees"
                | "git-preview"
                | "git-confirm"
                | "git-receipt"
                | "files"
                | "catalog"
                | "native"
                | "handoff-preview"
                | "handoff-cancel"
                | "handoff-confirm"
        )
    {
        return Err(Error::ScriptUsage);
    }
    let limit = if name == "files" {
        368 * 1024
    } else {
        32 * 1024
    };
    let mut raw = Zeroizing::new(Vec::with_capacity(limit + 1));
    io::stdin()
        .lock()
        .take((limit + 1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > limit || !raw.trim_ascii_start().starts_with(b"{") {
        return Err(Error::ScriptUsage);
    }
    // Borrow the request from the zeroizing buffer. It may contain a recent proof.
    let input: Input<'_> = serde_json::from_slice(&raw).map_err(|_| Error::ScriptUsage)?;
    let op = operation(&name, input.request.get(), wait)?;
    if (matches!(op, Operation::Preview(_)) || name == "git-preview") && io::stdout().is_terminal()
    {
        return Err(Error::ScriptUsage);
    }
    let book = Directory::open()?.read()?;
    let target = book.selected().ok_or(Error::Conflict)?;
    if input.identity != target.identity() {
        return Err(Error::Conflict);
    }
    let wire = Wire::new(target);
    let (value, code) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(execute(&wire, input.access_token.as_str(), op, wait))?;
    writeln!(
        io::stdout().lock(),
        "{}",
        crate::review::safe_json(&value, true)?
    )?;
    if code == 6 {
        let _ = writeln!(
            io::stderr(),
            "Result unknown. Check the original request before taking further action."
        );
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tls_uncertainty_starts_after_dispatch() {
        let error = Error::Tls(io::ErrorKind::InvalidData.into());
        assert!(!uncertain(&error));
        assert!(receipt_uncertain(&error));
        assert!(!receipt_uncertain(&Error::Denied));
    }

    #[test]
    fn script_disallows_ambiguous_input() {
        let id = "1".repeat(32);
        let duplicate =
            format!(r#"{{"sessionId":"{id}","requestId":"first","requestId":"second"}}"#);
        assert!(operation("watch", &duplicate, false).is_err());
        assert!(operation("watch", &format!(r#"["{id}","first"]"#), false).is_err());
        assert!(operation("interrupt", "{}", true).is_err());
        assert!(operation("create", "{}", true).is_err());
        for invalid in [
            "[]",
            r#"["compact","high"]"#,
            "null",
            r#"{"model":"compact","mod\u0065l":"compact"}"#,
            r#"{"reasoning":null}"#,
        ] {
            let request = format!(
                r#"{{"sessionId":"{id}","requestId":"send","text":"x","expectedRevision":1,"overrides":{invalid}}}"#
            );
            assert!(matches!(
                operation("send", &request, false),
                Err(Error::ScriptUsage)
            ));
        }
    }
}
