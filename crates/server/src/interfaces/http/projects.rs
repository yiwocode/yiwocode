//! Decode project routes and emit the caller's public metadata only.

use super::{Result, public, request::single, response::Reply};
use crate::application::login::projects::{Error, Operation, Output, Project};
use crate::domain::authorization::ProjectId;
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{
    error::{ErrorCode, ErrorCode::*},
    http,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    name: String,
    root: String,
}

pub(super) fn key(request: &Request<()>) -> Result<String> {
    single(request.headers(), "idempotency-key")?
        .filter(|key| !key.is_empty() && key.len() <= 128)
        .map(str::to_owned)
        .ok_or(InvalidArgument)
}

pub(super) fn revision(request: &Request<()>) -> Result<i64> {
    single(request.headers(), "if-match")?
        .and_then(|v| v.strip_prefix('"')?.strip_suffix('"'))
        .filter(|s| !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .ok_or(InvalidArgument)
}

pub(super) fn decode(request: &Request<()>, path: &str, body: &[u8]) -> Result<Operation> {
    match (request.method(), path) {
        (&Method::POST, "projects") => {
            let input: Register = http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
            Ok(Operation::Register {
                name: input.name,
                root: input.root,
                key: key(request)?,
            })
        }
        (&Method::GET, "projects") => {
            let (mut after, mut limit) = (None, None);
            if let Some(params) = request.uri().query() {
                for pair in params.split('&') {
                    let (name, value) = pair.split_once('=').ok_or(InvalidArgument)?;
                    match name {
                        "cursor" if after.is_none() => {
                            after = Some(ProjectId::decode(value).ok_or(InvalidArgument)?)
                        }
                        "limit" if limit.is_none() => {
                            limit = Some(
                                value
                                    .parse::<u8>()
                                    .ok()
                                    .filter(|n| (1..=100).contains(n))
                                    .ok_or(InvalidArgument)?,
                            )
                        }
                        _ => return Err(InvalidArgument),
                    }
                }
            }
            Ok(Operation::List {
                after,
                limit: limit.unwrap_or(50),
            })
        }
        (&Method::DELETE, path) => {
            let id = path
                .strip_prefix("projects/")
                .and_then(ProjectId::decode)
                .ok_or(NotFound)?;
            Ok(Operation::Remove {
                id,
                key: key(request)?,
                revision: revision(request)?,
            })
        }
        (&Method::GET, path) => {
            let id = path
                .strip_prefix("projects/")
                .and_then(|p| p.strip_suffix("/workspaces"))
                .and_then(ProjectId::decode)
                .ok_or(NotFound)?;
            Ok(Operation::Workspaces(id))
        }
        _ => Err(NotFound),
    }
}

fn view(project: Project) -> Value {
    json!({"id":project.id.encode(),"name":project.name,"revision":project.revision,"workspaceId":project.workspace})
}

pub(super) fn reply(output: Output) -> Reply {
    let (status, body) = match output {
        Output::Registered(project) => (StatusCode::CREATED, view(project).to_string()),
        Output::Listed(page, next) => (
            StatusCode::OK,
            json!({"items":page.into_iter().map(view).collect::<Vec<_>>(),
            "nextCursor":next.map(ProjectId::encode)})
            .to_string(),
        ),
        Output::Default(id) => (
            StatusCode::OK,
            json!({"items":[{"id":id,"default":true}],"nextCursor":null}).to_string(),
        ),
        Output::Removed => (StatusCode::NO_CONTENT, String::new()),
    };
    let mut reply = Response::new(body);
    *reply.status_mut() = status;
    reply
}

pub(super) fn error(error: Error) -> ErrorCode {
    match error {
        Error::Login(e) => public(e),
        Error::Forbidden => Forbidden,
        Error::Invalid | Error::Directory(_) => InvalidArgument,
        Error::Missing => NotFound,
        Error::Conflict => Conflict,
        Error::Key => IdempotencyConflict,
    }
}
