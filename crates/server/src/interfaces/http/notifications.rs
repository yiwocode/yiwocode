//! Opaque per-recipient IDs. No user, device, session or prompt text in requests.
use super::{Reply, Result, State, context::bytes, projects, public};
use crate::application::login::{
    PasswordSession, SetupStore,
    notifications::{Alert, Operation, Outcome},
};
use hyper::{Method, Request, Response};
use serde_json::{Value, json};
use yiwocode_protocol::error::ErrorCode::*;

pub(super) fn target(path: &str) -> Option<&str> {
    let tail = path.strip_prefix("notifications/")?;
    tail.strip_suffix("/read")
        .or_else(|| tail.strip_suffix("/read-through"))
        .filter(|id| !id.contains('/'))
}

fn id(value: &str) -> Result<String> {
    bytes::<16>(value).map_err(|_| InvalidArgument)?;
    Ok(value.to_owned())
}

fn operation(request: &Request<()>, path: &str) -> Result<Operation> {
    let query = request.uri().query();
    if request.method() == Method::POST {
        if query.is_some() {
            return Err(InvalidArgument);
        }
        projects::key(request)?;
        let anchor = id(target(path).ok_or(NotFound)?)?;
        return Ok(if path.ends_with("/read-through") {
            Operation::ReadThrough(anchor)
        } else {
            Operation::MarkRead(anchor)
        });
    }
    let mut cursor = None;
    let mut limit = None;
    if let Some(query) = query {
        for pair in query.split('&') {
            match pair.split_once('=').ok_or(InvalidArgument)? {
                ("cursor", value) if cursor.is_none() => cursor = Some(id(value)?),
                ("limit", value)
                    if limit.is_none() && value.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    let n = value.parse::<u8>().map_err(|_| InvalidArgument)?;
                    if !(1..=100).contains(&n) {
                        return Err(InvalidArgument);
                    }
                    limit = Some(n);
                }
                _ => return Err(InvalidArgument),
            }
        }
    }
    Ok(Operation::List {
        cursor,
        limit: limit.unwrap_or(50),
    })
}

fn item(alert: Alert) -> Value {
    let mut data =
        json!({"id":alert.id,"kind":alert.kind,"recordedAt":alert.recorded_at,"read":alert.read});
    if let Some(target) = alert.target {
        data["sessionId"] = target.session_id.into();
        data["seq"] = target.seq.into();
        data["revision"] = target.revision.into();
    }
    data
}

impl<S: SetupStore> State<'_, S> {
    pub(super) async fn notifications(
        &mut self,
        actor: &PasswordSession,
        request: &Request<()>,
        path: &str,
    ) -> Result<Reply> {
        let outcome = self
            .flow
            .notifications(actor, operation(request, path)?)
            .await
            .map_err(public)?;
        let body = match outcome {
            Outcome::Missing => return Err(NotFound),
            Outcome::ReadThrough(id) => json!({"through":id,"read":true}),
            Outcome::Read(id) => json!({"id":id,"read":true}),
            Outcome::Page { items, next } => json!({
                "items":items.into_iter().map(item).collect::<Vec<_>>(), "nextCursor":next
            }),
        };
        Ok(Response::new(body.to_string()))
    }
}
