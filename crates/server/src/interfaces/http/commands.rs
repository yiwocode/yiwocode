//! Decode command intent after device authentication. Return only the public
//! acknowledgement or receipt projection, never the saved payload or digest.

use super::{Result, projects::error, request::single, response, response::Reply};
use crate::application::login::{
    LoginFlow, PasswordSession,
    commands::{CommandStore, Receipt, valid_request_id},
};
use crate::domain::authorization::SessionId;
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use yiwocode_protocol::{VERSION, command::Route, error::ErrorCode::NotFound};

pub(super) fn attempt(a: &crate::application::login::dispatch::Attempt) -> Value {
    json!({"attemptId":a.id,"operation":a.operation,"bindingId":a.binding,"state":a.state,"turnId":a.turn})
}

pub(super) fn ack(receipt: &Receipt) -> Value {
    let mut ack = json!({"version":VERSION,"kind":"ack","requestId":receipt.request_id,"revision":receipt.revision,
        "status":"accepted"});
    if receipt.operation.starts_with("queue.") {
        ack["entryId"] = json!(receipt.turn_id);
    } else {
        ack["turnId"] = json!(receipt.turn_id);
    }
    ack
}

pub(super) async fn handle<S: CommandStore>(
    flow: &mut LoginFlow<S>,
    actor: &PasswordSession,
    req: &Request<()>,
    path: &str,
    data: &[u8],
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
            Ok(submit(flow, actor, route, data).await)
        }
        Method::GET => {
            let session = SessionId::decode(id).ok_or(NotFound)?;
            let key = suffix
                .strip_prefix('/')
                .filter(|s| !s.contains('/'))
                .ok_or(NotFound)?;
            let receipt = flow.lookup(actor, session, key).await.map_err(error)?;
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
    flow: &mut LoginFlow<S>,
    actor: &PasswordSession,
    route: Route<'_>,
    data: &[u8],
) -> Reply {
    let command = match crate::interfaces::commands::decode(route, data) {
        Ok(command) => command,
        Err(code) => return rejection(code, data),
    };
    match flow.submit(actor, &command).await {
        Ok(receipt) => {
            let mut reply = Response::new(ack(&receipt).to_string());
            *reply.status_mut() = StatusCode::ACCEPTED;
            reply
        }
        Err(failure) => rejection(error(failure), data),
    }
}
