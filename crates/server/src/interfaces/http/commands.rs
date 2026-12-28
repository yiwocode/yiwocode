//! Decode command intent after device authentication. Return only the public
//! acknowledgement or receipt projection, never the saved payload or digest.

use super::{Result, State, holds, projects::error, request::single, response, response::Reply};
use crate::application::login::{
    PasswordSession,
    commands::Intent,
    commands::{CommandStore, Receipt, valid_request_id},
    projects::Error,
};
use crate::domain::authorization::SessionId;
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use yiwocode_protocol::{VERSION, command::Route, error::ErrorCode::NotFound};

pub(super) fn attempt(a: &crate::application::login::dispatch::Attempt) -> Value {
    let mut value =
        json!({"attemptId":a.id,"operation":a.operation,"bindingId":a.binding,"state":a.state});
    if a.operation != "handoff.confirm" {
        value["turnId"] = json!(a.turn);
    }
    value
}

pub(super) fn ack(receipt: &Receipt) -> Value {
    let mut ack = json!({"version":VERSION,"kind":"ack","requestId":receipt.request_id,"revision":receipt.revision,
        "status":"accepted"});
    if receipt.operation == "handoff.confirm"
        || (receipt.operation == "dispatch.resolve"
            && receipt
                .attempt
                .as_ref()
                .is_none_or(|a| a.operation == "handoff.confirm"))
    {
        ack["handoffAttemptId"] = json!(receipt.turn_id);
    } else if receipt.operation.starts_with("queue.") {
        ack["entryId"] = json!(receipt.turn_id);
    } else {
        ack["turnId"] = json!(receipt.turn_id);
    }
    ack
}

pub(super) async fn handle<S: CommandStore>(
    service: &tokio::sync::Mutex<State<'_, S>>,
    actor: &PasswordSession,
    req: &Request<()>,
    path: &str,
    data: &[u8],
    extended: &std::cell::Cell<u64>,
) -> Result<Reply> {
    let (id, suffix) = path
        .strip_prefix("sessions/")
        .and_then(|s| s.split_once("/commands"))
        .ok_or(NotFound)?;
    match *req.method() {
        Method::POST if suffix.is_empty() => {
            let route = Route::Http {
                version: VERSION,
                session_id: id,
                idempotency_key: single(req.headers(), "idempotency-key")?,
            };
            Ok(submit(service, actor, route, data, Some(extended)).await)
        }
        Method::GET => {
            let session = SessionId::decode(id).ok_or(NotFound)?;
            let key = suffix
                .strip_prefix('/')
                .filter(|s| !s.contains('/'))
                .ok_or(NotFound)?;
            let receipt = service
                .lock()
                .await
                .flow
                .lookup(actor, session, key)
                .await
                .map_err(error)?;
            let mut value =
                json!({"ack":ack(&receipt),"operation":receipt.operation,"state":receipt.state});
            if let Some(dispatch) = receipt.attempt.as_ref() {
                value["attempt"] = attempt(dispatch);
            }
            Ok(Response::new(value.to_string()))
        }
        _ => Err(NotFound),
    }
}

// Read only an unambiguous, printable correlation key for a rejected
// envelope. All business fields still go through the shared strict decoder.
fn rejection(code: yiwocode_protocol::error::ErrorCode, data: &[u8]) -> Reply {
    #[derive(serde::Deserialize)]
    struct Header {
        kind: String,
        id: String,
    }
    if let Ok(header) = yiwocode_protocol::http::decode::<Header>(VERSION, data)
        && header.kind == "command"
        && valid_request_id(&header.id)
    {
        return response::correlated(code, header.id);
    }
    response::error(code)
}

pub(super) async fn submit<S: CommandStore>(
    service: &tokio::sync::Mutex<State<'_, S>>,
    actor: &PasswordSession,
    route: Route<'_>,
    data: &[u8],
    extension: Option<&std::cell::Cell<u64>>,
) -> Reply {
    let mut command = match crate::interfaces::commands::decode(route, data) {
        Ok(command) => command,
        Err(code) => return rejection(code, data),
    };
    // Authenticate and look up the original receipt before consulting a
    // single-use handle. Another request can win while we inspect files.
    let previous = service.lock().await.flow.submit(actor, &command).await;
    use crate::application::login::commands::Queue;
    if matches!(previous, Err(Error::Expired))
        && matches!(
            command.intent,
            Intent::TextStart(None)
                | Intent::Subagent
                | Intent::NativeChoice(_)
                | Intent::Queue(Queue::Add { .. } | Queue::Update { .. })
        )
    {
        let plan = service
            .lock()
            .await
            .flow
            .capability_plan(actor, command.session)
            .await;
        if let (Some(deadline), Ok(authorized)) = (extension, &plan)
            && authorized.scope.provider == crate::domain::native::Provider::Agy
        {
            deadline.set(16);
        }
        let inspection = match plan {
            Ok(mut plan) => plan
                .inspect(
                    if matches!(
                        command.intent,
                        Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::AutoCompactTokens(
                            _
                        ))
                    ) {
                        yiwocode_protocol::native::listing::Lookup::Context
                    } else if matches!(
                        command.intent,
                        Intent::NativeChoice(ref choice) if choice.mcp().is_some()
                    ) {
                        yiwocode_protocol::native::listing::Lookup::Mcp
                    } else if matches!(&command.intent,Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::Local(op)) if op.history_edit()) {
                        yiwocode_protocol::native::listing::Lookup::History
                    } else {
                        Default::default()
                    },
                )
                .await
                .map(|reading| (plan, reading)),
            Err(e) => Err(e),
        };
        let mut state = service.lock().await;
        let checked = match inspection {
            Ok((plan, reading)) => state
                .flow
                .capability_plan(actor, command.session)
                .await
                .and_then(|current| plan.release(current, reading))
                .and_then(|report| report.check(&command)),
            Err(e) => Err(e),
        };
        let failure = match checked {
            Ok(binding) => {
                command.checked_binding = Some(binding);
                None
            }
            Err(e) => Some(e),
        };
        // A competing request may have won during inspection. Consult the
        // authenticated receipt even after a failed or stale host observation.
        return match state.flow.submit(actor, &command).await {
            Ok(receipt) => accepted(&receipt),
            Err(Error::Expired) => rejection(error(failure.unwrap_or(Error::Conflict)), data),
            Err(e) => rejection(error(e), data),
        };
    }
    if matches!(
        command.intent,
        Intent::Composed(None) | Intent::NativeEffort | Intent::TextStart(Some(_))
    ) && matches!(previous, Err(Error::Expired))
    {
        let validation = {
            let mut state = service.lock().await;
            let flow = &mut state.flow;
            flow.store.validation(actor, &command, &*flow.clock).await
        };
        let verified = match validation {
            Ok(check) => S::verify(check).await,
            Err(e) => Err(e),
        };
        // Always repeat authenticated receipt lookup. A concurrent request
        // may have won while the capability or workspace check was pending.
        let failure = match verified {
            Ok(scope) => {
                command.intent = Intent::Composed(Some(Box::new(scope)));
                None
            }
            Err(e) => Some(e),
        };
        return match service.lock().await.flow.submit(actor, &command).await {
            Ok(receipt) => accepted(&receipt),
            Err(Error::Expired) => rejection(error(failure.unwrap_or(Error::Expired)), data),
            Err(e) => rejection(error(e), data),
        };
    }
    if let Intent::Confirm { preview } = &command.intent
        && matches!(previous, Err(Error::Expired))
    {
        if let Some(deadline) = extension {
            deadline.set(120);
        }
        match holds::confirm(service, actor, &command, preview).await {
            // The receiver may have taken seconds to finish. Settlement survives
            // revocation, but exposing its receipt still requires current access.
            Ok(_) => {
                return match service
                    .lock()
                    .await
                    .flow
                    .lookup(actor, command.session, &command.request)
                    .await
                {
                    Ok(receipt) => accepted(&receipt),
                    Err(e) => rejection(error(e), data),
                };
            }
            Err(yiwocode_protocol::error::ErrorCode::PreviewExpired) => {
                return match service.lock().await.flow.submit(actor, &command).await {
                    Ok(receipt) => accepted(&receipt),
                    Err(e) => rejection(error(e), data),
                };
            }
            Err(code) => return rejection(code, data),
        }
    }
    match previous {
        Ok(receipt) => accepted(&receipt),
        Err(failure) => rejection(error(failure), data),
    }
}

pub(super) fn accepted(receipt: &Receipt) -> Reply {
    let mut reply = Response::new(ack(receipt).to_string());
    *reply.status_mut() = StatusCode::ACCEPTED;
    reply
}
