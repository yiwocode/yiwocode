//! A random handle identifies an immutable query in this listener only.
//! No workspace read runs with the service mutex held.
use super::{Reply, Result, State, handoff, hex, projects, random, response};
use crate::application::login::{
    commands::Submission,
    delivery::{Capture, Confirmation, Outcome, Stage},
};
use crate::{
    PasswordSession,
    application::login::{
        handoff::Query,
        holds::{LIMIT, Reservation, TTL, Token},
        projects::ProjectResult,
        sessions::SessionStore,
    },
    domain::authorization::SessionId,
};
use hyper::{Method, Request};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use yiwocode_protocol::error::ErrorCode::*;

pub(super) type Cache = HashMap<Token, Cached>;
pub(super) struct Cached {
    query: Query,
    login: Vec<u8>,
    device: [u8; 16],
    user: String,
    revision: i64,
    digest: [u8; 32],
    started: Instant,
    expires: i64,
}

#[derive(Clone, Copy)]
pub(super) enum Route<'a> {
    Draft,
    Create,
    Ticket(SessionId, &'a str, bool),
}

pub(super) fn route<'a>(method: &Method, path: &'a str) -> Option<Route<'a>> {
    let (session, tail) = path.strip_prefix("sessions/")?.split_once('/')?;
    let session = SessionId::decode(session)?;
    match (method, tail) {
        (&Method::POST, "handoffs") => Some(Route::Create),
        (&Method::POST, "handoffs/preview") => Some(Route::Draft),
        _ => {
            let id = tail.strip_prefix("handoffs/")?;
            let (id, cancel) = match *method {
                Method::DELETE => (id, true),
                Method::POST => (id.strip_suffix("/verify")?, false),
                _ => return None,
            };
            (id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
            .then_some(Route::Ticket(session, id, cancel))
        }
    }
}

impl<S: SessionStore> State<'_, S> {
    pub(super) async fn sweep(&mut self) -> ProjectResult<bool> {
        if self.holds.is_empty() {
            return Ok(false);
        }
        let expected: Vec<_> = self
            .holds
            .iter()
            .filter_map(|(key, c)| {
                (c.expires != 0 && c.started.elapsed() < Duration::from_secs(TTL as u64))
                    .then_some((*key, c.digest))
            })
            .collect();
        let live = self
            .flow
            .store
            .sweep_previews(&expected, &*self.flow.clock)
            .await?;
        let count = self.holds.len();
        self.holds.retain(|key, _| live.contains(key));
        Ok(count != self.holds.len())
    }

    fn ticket(
        &self,
        actor: &PasswordSession,
        session: SessionId,
        key: Token,
        revision: i64,
    ) -> Result<&Cached> {
        let cached = self.holds.get(&key).ok_or(PreviewExpired)?;
        if cached.login != actor.login_id
            || cached.device != actor.binding.device
            || cached.user != actor.user
            || cached.query.inputs.session != session
        {
            return Err(NotFound);
        }
        if cached.revision != revision {
            return Err(Conflict);
        }
        Ok(cached)
    }

    async fn release(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        key: Token,
        revision: i64,
        cancel: bool,
    ) -> Result<Reply> {
        let next = self
            .flow
            .store
            .release_preview(
                actor,
                &session.encode(),
                key,
                revision,
                cancel,
                &*self.flow.clock,
            )
            .await
            .map_err(projects::error)?;
        self.holds.remove(&key);
        if !cancel {
            return Err(PreviewExpired);
        }
        Ok(Reply::new(
            json!({"state":"cancelled","revision":next}).to_string(),
        ))
    }
}

fn held(mut view: Value, id: &str, expires: i64) -> Result<Reply> {
    view["previewId"] = json!(id);
    view["state"] = json!("previewed");
    view["expiresAt"] = json!(response::timestamp(expires)?);
    view["heldEntryIds"] = view["queueEntryIds"].clone();
    Ok(Reply::new(view.to_string()))
}

pub(super) async fn handle<S: SessionStore>(
    service: &Mutex<State<'_, S>>,
    actor: &PasswordSession,
    request: &Request<()>,
    route: Route<'_>,
    path: &str,
    data: &[u8],
) -> Result<Reply> {
    let revision = if matches!(route, Route::Draft) {
        0
    } else {
        projects::revision(request)?
    };
    process(service, actor, route, revision, path, data, None).await
}

pub(super) async fn confirm<S: SessionStore>(
    service: &Mutex<State<'_, S>>,
    actor: &PasswordSession,
    command: &Submission,
    id: &str,
) -> Result<Reply> {
    process(
        service,
        actor,
        Route::Ticket(command.session, id, false),
        command.expected_revision,
        "",
        &[],
        Some(command),
    )
    .await
}

async fn process<S: SessionStore>(
    service: &Mutex<State<'_, S>>,
    actor: &PasswordSession,
    route: Route<'_>,
    revision: i64,
    path: &str,
    data: &[u8],
    command: Option<&Submission>,
) -> Result<Reply> {
    let mut state = service.lock().await;
    if command.is_some() {
        state.sweep().await.map_err(projects::error)?;
    }
    let query = match route {
        Route::Ticket(session, id, cancel) => {
            let token = Sha256::digest(id).into();
            let cached = state.ticket(actor, session, token, revision)?;
            if cancel {
                return state.release(actor, session, token, revision, true).await;
            }
            cached.query.clone()
        }
        _ => handoff::decode(path, data)?,
    };
    let reserve = matches!(route, Route::Create);
    let first = state
        .flow
        .handoff_plan(actor, &query)
        .await
        .map_err(projects::error);
    if reserve
        && first
            .as_ref()
            .is_ok_and(|p| p.inputs.target.revision != revision)
    {
        return Err(Conflict);
    }
    let launch = if command.is_some() && query.native.is_some() && first.is_ok() {
        let limits = state.flow.limits;
        Some(
            state
                .flow
                .store
                .launch_plan(&query, limits)
                .await
                .map_err(projects::error)?,
        )
    } else {
        None
    };
    drop(state);
    // The target has no conversation input until the fresh authorization and durable fence.
    let receiver = if let Some(plan) = launch {
        match S::open_receiver(plan).await {
            Ok(receiver) => Some(receiver),
            Err(error) => {
                S::receiver_failure(Stage::Prepare, &error);
                None
            }
        }
    } else {
        None
    };
    let checked = async {
        let plan = first?;
        let files = plan
            .inputs
            .inspect(&query.inputs)
            .await
            .map_err(projects::error)?;
        Ok((plan, files))
    }
    .await;
    let mut state = service.lock().await;
    let projection = async {
        let (plan, files) = checked?;
        let current = state
            .flow
            .handoff_plan(actor, &query)
            .await
            .map_err(projects::error)?;
        let preview = plan
            .release(&current, query.clone(), files, reserve)
            .map_err(projects::error)?;
        let (view, digest) = handoff::project(preview)?;
        let digest = if matches!(route, Route::Draft) {
            digest
        } else {
            current.history.hold_digest(digest)
        };
        Ok((view, digest, current))
    }
    .await;
    if let Route::Ticket(session, id, false) = route {
        let token = Sha256::digest(id).into();
        state.sweep().await.map_err(projects::error)?;
        let cached = state.ticket(actor, session, token, revision)?;
        return match projection {
            Ok((view, digest, current)) if digest == cached.digest => {
                let Some(command) = command else {
                    return held(view, id, cached.expires);
                };
                let confirmation = Confirmation {
                    request: Reservation {
                        query: &query,
                        current: &current,
                        token,
                        digest,
                    },
                    command,
                    deadline: cached.started + Duration::from_secs(TTL as u64),
                    expires: cached.expires,
                };
                let receive = state.receive;
                let bytes = zeroize::Zeroizing::new(view["transfer"].to_string());
                if query.native.is_some() {
                    let (receipt, pending) = state
                        .flow
                        .start_native(actor, confirmation, &bytes, receiver)
                        .await
                        .map_err(projects::error)?;
                    state.holds.remove(&token);
                    drop(state);
                    if let Some(peer) = pending {
                        let outcome =
                            match S::observe_receiver(peer, Capture::of(bytes.as_bytes())).await {
                                Ok(outcome) => outcome,
                                Err(error) => {
                                    S::receiver_failure(Stage::Observe, &error);
                                    Outcome::Uncertain
                                }
                            };
                        service
                            .lock()
                            .await
                            .flow
                            .settle(&receipt.turn_id, outcome)
                            .await
                            .map_err(projects::error)?;
                    }
                    return Ok(super::commands::accepted(&receipt));
                }
                let receipt = state
                    .flow
                    .deliver(actor, confirmation, bytes.as_bytes(), receive)
                    .await
                    .map_err(projects::error)?;
                state.holds.remove(&token);
                Ok(super::commands::accepted(&receipt))
            }
            Err(e @ (StorageUnavailable | OutcomeUnknown | CapacityExceeded | AuthRequired)) => {
                Err(e)
            }
            _ => state.release(actor, session, token, revision, false).await,
        };
    }
    let (view, digest, current) = projection?;
    if !reserve {
        return Ok(Reply::new(view.to_string()));
    }
    let id = hex(&random::<32>()?);
    let token = Sha256::digest(&id).into();
    if state.holds.len() >= LIMIT || state.holds.contains_key(&token) {
        return Err(CapacityExceeded);
    }
    // Install before awaiting COMMIT. If this future drops, the next
    // sweep invalidates the unacknowledged reservation.
    state.holds.insert(
        token,
        Cached {
            query: query.clone(),
            login: actor.login_id.clone(),
            device: actor.binding.device,
            user: actor.user.clone(),
            revision: revision + 1,
            digest,
            started: Instant::now(),
            expires: 0,
        },
    );
    let flow = &mut state.flow;
    let expires = flow
        .store
        .reserve_preview(
            actor,
            Reservation {
                query: &query,
                current: &current,
                token,
                digest,
            },
            &*flow.clock,
        )
        .await
        .map_err(projects::error)?;
    state
        .holds
        .get_mut(&token)
        .ok_or(StorageUnavailable)?
        .expires = expires;
    held(view, &id, expires)
}
