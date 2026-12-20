//! Private session metadata only. Never accept a caller-supplied owner.

use super::{Result, projects::key, response::Reply};
use crate::application::login::sessions::{Action, Create, Operation, Output, Session, Transition};
use crate::domain::authorization::{SessionId, WorkspaceId};
use crate::interfaces::commands::overrides;
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{error::ErrorCode::*, http};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    workspace_id: String,
    profile_id: String,
    #[serde(default, deserialize_with = "present")]
    model: Option<String>,
    #[serde(default, deserialize_with = "present")]
    profile_revision: Option<i64>,
    #[serde(default, deserialize_with = "present")]
    overrides: Option<http::OverrideFields>,
    #[serde(default = "default_title")]
    title: String,
}

fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn default_title() -> String {
    "Untitled".into()
}

pub(super) fn decode(request: &Request<()>, path: &str, data: &[u8]) -> Result<Operation> {
    match (request.method(), path) {
        (&Method::PUT, path) => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Change {
                action: String,
            }
            let session = path
                .strip_prefix("sessions/")
                .and_then(|s| s.strip_suffix("/state"))
                .and_then(SessionId::decode)
                .ok_or(NotFound)?;
            let input: Change = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
            let action = match input.action.as_str() {
                "archive" => Action::Archive,
                "reopen" => Action::Reopen,
                "resume" => Action::Resume,
                _ => return Err(InvalidArgument),
            };
            Ok(Operation::Transition(Transition {
                session,
                action,
                key: key(request)?,
                expected: super::projects::revision(request)?,
            }))
        }
        (&Method::POST, "sessions") => {
            let input: Input = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
            if input.profile_id.is_empty()
                || input
                    .profile_revision
                    .is_some_and(|v| !(1..=9_007_199_254_740_991).contains(&v))
                || input.model.as_ref().is_some_and(String::is_empty)
            {
                return Err(InvalidArgument);
            }
            Ok(Operation::Create(Create {
                workspace: WorkspaceId::decode(&input.workspace_id).ok_or(InvalidArgument)?,
                profile: input.profile_id,
                model: input.model,
                profile_revision: input.profile_revision,
                overrides: input
                    .overrides
                    .as_ref()
                    .map(|fields| overrides(&fields.0))
                    .transpose()?,
                title: input.title,
                key: key(request)?,
            }))
        }
        (&Method::POST, path) if path.ends_with("/parameters") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Preview {
                overrides: http::OverrideFields,
            }
            let id = path
                .strip_prefix("sessions/")
                .and_then(|p| p.strip_suffix("/parameters"))
                .and_then(SessionId::decode)
                .ok_or(NotFound)?;
            let body: Preview = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
            Ok(Operation::Preview(id, overrides(&body.overrides.0)?))
        }
        (&Method::GET, "sessions") => {
            let (mut after, mut workspace, mut limit) = (None, None, None);
            if let Some(query) = request.uri().query() {
                for pair in query.split('&') {
                    let (name, value) = pair.split_once('=').ok_or(InvalidArgument)?;
                    match name {
                        "workspaceId" if workspace.is_none() => {
                            workspace = Some(WorkspaceId::decode(value).ok_or(InvalidArgument)?)
                        }
                        "cursor" if after.is_none() => {
                            after = Some(SessionId::decode(value).ok_or(InvalidArgument)?)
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
                workspace,
                after,
                limit: limit.unwrap_or(50),
            })
        }
        (&Method::GET, path) if path.ends_with("/snapshot") || path.ends_with("/events") => {
            let (id, kind) = path
                .strip_prefix("sessions/")
                .and_then(|s| s.split_once('/'))
                .ok_or(NotFound)?;
            let page = match kind {
                "snapshot" => None,
                "events" => Some(super::replay::decode(request.uri().query())?),
                _ => return Err(NotFound),
            };
            Ok(Operation::Recovery(
                SessionId::decode(id).ok_or(NotFound)?,
                page,
            ))
        }
        (&Method::GET, path) => Ok(Operation::Detail(
            path.strip_prefix("sessions/")
                .and_then(SessionId::decode)
                .ok_or(NotFound)?,
        )),
        _ => Err(NotFound),
    }
}

fn view(item: Session) -> Value {
    let mut value = json!({"id":item.id.encode(),"workspaceId":item.workspace.encode(),"title":item.title,"revision":item.revision,"lastSeq":item.last_seq});
    value["state"] = json!(if item.archived { "archived" } else { "active" });
    if let Some((profile, revision, model)) = item.execution {
        value["profileId"] = json!(profile);
        value["profileRevision"] = json!(revision);
        value["model"] = json!(model);
    }
    value
}

pub(super) fn reply(output: Output) -> Result<Reply> {
    let (status, data) = match output {
        Output::Changed(action, revision) => (
            StatusCode::OK,
            json!({"revision":revision,
            "state": if action == Action::Archive { "archived" } else { "active" }}),
        ),
        Output::Recovery(recovery) => (StatusCode::OK, super::replay::view(*recovery)?),
        Output::Preview(launch, restart) => (
            StatusCode::OK,
            json!({
                "model":launch.model(), "reasoning":launch.reasoning(), "restartFields":["model"], "restartRequired":restart
            }),
        ),
        Output::Created(item) => (StatusCode::CREATED, view(item)),
        Output::Detail(item) => (StatusCode::OK, view(item)),
        Output::Listed(page, next) => (
            StatusCode::OK,
            json!({"items":page.into_iter().map(view).collect::<Vec<_>>(),"nextCursor":next.map(SessionId::encode)}),
        ),
    };
    let mut reply = Response::new(data.to_string());
    *reply.status_mut() = status;
    Ok(reply)
}
