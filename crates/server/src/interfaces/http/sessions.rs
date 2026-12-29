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
struct Origin {
    #[serde(default)]
    clear: bool,
    #[serde(default, deserialize_with = "present")]
    position: Option<u32>,
    session_id: String,
    binding_id: String,
    revision: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    #[serde(default, deserialize_with = "present")]
    fork_from: Option<Origin>,
    workspace_id: String,
    profile_id: String,
    #[serde(default, deserialize_with = "present")]
    model: Option<String>,
    #[serde(default, deserialize_with = "present")]
    profile_revision: Option<i64>,
    #[serde(default, deserialize_with = "present")]
    overrides: Option<http::OverrideFields>,
    #[serde(default, deserialize_with = "present")]
    effort: Option<String>,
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
    if path
        .strip_suffix("/lookup")
        .and_then(super::attachments::collection)
        .is_some()
        || super::attachments::collection(path).is_some()
        || super::attachments::item(path).is_some()
    {
        return super::attachments::decode(request, path, data);
    }
    if let Some((id, target)) = path
        .strip_prefix("sessions/")
        .and_then(|p| p.split_once("/members/"))
    {
        use crate::application::login::sessions::Share;
        if target.is_empty()
            || target.len() > 128
            || !target
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(InvalidArgument);
        }
        let (grant, control) = match *request.method() {
            Method::PUT => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct View {
                    scope: String,
                    approve: bool,
                }
                let view: View = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
                match view.scope.as_str() {
                    "view" if !view.approve => (true, None),
                    "control" => (true, Some(view.approve)),
                    _ => return Err(InvalidArgument),
                }
            }
            Method::DELETE => (false, None),
            _ => return Err(NotFound),
        };
        return Ok(Operation::Share(Share {
            session: SessionId::decode(id).ok_or(NotFound)?,
            target: target.into(),
            grant,
            control,
            key: key(request)?,
            revision: super::projects::revision(request)?,
        }));
    }
    match (request.method(), path) {
        (&Method::GET, path) if path.ends_with("/members") => Ok(Operation::Members(
            path.strip_prefix("sessions/")
                .and_then(|p| p.strip_suffix("/members"))
                .and_then(SessionId::decode)
                .ok_or(NotFound)?,
        )),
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
            if (input.fork_from.is_some()
                && !matches!(
                    input.profile_id.as_str(),
                    "codex" | "codex-1" | "codex-2" | "claude" | "grok" | "pi" | "rpi"
                ))
                || input.profile_id.is_empty()
                || input
                    .profile_revision
                    .is_some_and(|v| !(1..=9_007_199_254_740_991).contains(&v))
                || input.model.as_ref().is_some_and(String::is_empty)
            {
                return Err(InvalidArgument);
            }
            let create = Create {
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
            };
            if let Some(effort) = input.effort {
                Ok(Operation::Coding(
                    crate::application::login::coding::Selection {
                        origin: input
                            .fork_from
                            .map(|source| {
                                Ok::<_, yiwocode_protocol::error::ErrorCode>(
                                    crate::application::login::coding::Origin {
                                        session: SessionId::decode(&source.session_id)
                                            .ok_or(InvalidArgument)?,
                                        binding: source.binding_id,
                                        clear: source.clear,
                                        position: source.position,
                                        revision: source.revision,
                                    },
                                )
                            })
                            .transpose()?,
                        input: create,
                        effort,
                    },
                ))
            } else if matches!(
                create.profile.as_str(),
                "codex" | "codex-1" | "codex-2" | "rpi" | "claude" | "pi" | "grok" | "agy" | "acp"
            ) {
                Err(InvalidArgument)
            } else {
                Ok(Operation::Create(create))
            }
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
        (&Method::GET, path) if path.ends_with("/changes") => {
            let session = path
                .strip_prefix("sessions/")
                .and_then(|p| p.strip_suffix("/changes"))
                .and_then(SessionId::decode)
                .ok_or(NotFound)?;
            let after = match request.uri().query() {
                Some("view=turns") => return Ok(Operation::TurnChanges(session)),
                None => 0,
                Some(q) => q
                    .strip_prefix("cursor=")
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|n| (0..=9007199254740991).contains(n))
                    .ok_or(InvalidArgument)?,
            };
            Ok(Operation::Changes(session, after))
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
            let id = SessionId::decode(id).ok_or(NotFound)?;
            if let Some(header) = super::request::single(request.headers(), "yiwo-display-kinds")? {
                if header.len() > 512 {
                    return Err(InvalidArgument);
                }
                let names: Vec<_> = header.split(',').map(|v| v.trim().to_string()).collect();
                Ok(Operation::Display(id, page, super::display::kinds(&names)?))
            } else {
                Ok(Operation::Recovery(id, page))
            }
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
    if let Some(updated) = item.updated_at {
        value["updatedAt"] = json!(updated);
    }
    if let Some(project) = item.project {
        value["projectId"] = json!(project.encode());
    }
    value["state"] = json!(if item.archived { "archived" } else { "active" });
    if item.shared_revision.is_some() {
        value["shared"] = json!(true);
    }
    if let Some((profile, revision, model)) = item.execution {
        if let Some(activity) = item.activity {
            value["activity"] = json!(activity);
        }
        value["profileId"] = json!(profile);
        value["profileRevision"] = json!(revision);
        value["model"] = json!(model);
    }
    value
}

pub(super) fn reply(output: Output) -> Result<Reply> {
    let (status, data) = match output {
        Output::Attachment {
            session,
            id,
            object,
            offset,
            created,
        } => {
            let mut metadata = json!({"sessionId":session.encode(),"attachmentId":id.encode(),"state":"ready",
                "name":object.name(),"mediaType":object.media(),"size":object.content().len(),"sha256":super::hex(object.digest())});
            if let Some(start) = offset {
                metadata["offset"] = json!(start);
                metadata["data"] =
                    json!(data_encoding::BASE64.encode(object.page(start).ok_or(InvalidArgument)?));
                (StatusCode::OK, metadata)
            } else {
                (
                    if created {
                        StatusCode::CREATED
                    } else {
                        StatusCode::OK
                    },
                    metadata,
                )
            }
        }
        Output::Members(revision, ids, imported) => {
            let mut data = json!({"aclRevision":revision,
            "items":ids.into_iter().map(|(id,control)|json!({"userId":id,"scope":if control.is_some() {"control"} else {"view"},"approve":control.unwrap_or(false)})).collect::<Vec<_>>() });
            if imported {
                data["imported"] = json!(true);
            }
            (StatusCode::OK, data)
        }
        Output::Granted(revision) => (StatusCode::OK, json!({"aclRevision":revision})),
        Output::Revoked | Output::RemovedUpload => {
            let mut reply = Response::new(String::new());
            *reply.status_mut() = StatusCode::NO_CONTENT;
            return Ok(reply);
        }
        Output::Changed(action, revision) => (
            StatusCode::OK,
            json!({"revision":revision,
            "state": if action == Action::Archive { "archived" } else { "active" }}),
        ),
        Output::TurnChanges(rows, partial) => {
            let items: Vec<_> = rows.into_iter().map(|row| {
                let files: Vec<_> = row.files.into_iter().map(|(path,patch)| json!({"path":path,"patch":patch})).collect();
                json!({"turnId":row.turn,"seq":row.seq,"bindingId":row.binding,"source":"toolReported","files":files})
            }).collect();
            (StatusCode::OK, json!({"items":items,"partial":partial}))
        }
        Output::Changes(rows, next) => {
            use crate::domain::changes::Source;
            let items: Vec<_> = rows.into_iter().map(|row| {
                let source = match row.change.source() {
                    Source::ToolReported => "toolReported",
                    Source::External => "external",
                    Source::Unknown => "unknown",
                };
                let evidence:Vec<_>=row.change.evidence.into_iter().map(|kind|kind.label()).collect();
                let mut value = json!({"fixture":row.fixture,"seq":row.seq,"path":row.change.path,"source":source,"evidence":evidence});
                if let Some(binding)=row.binding {
                    value["bindingId"]=json!(binding);
                }
                value
            }).collect();
            (
                StatusCode::OK,
                json!({"items":items,"nextCursor":next.map(|seq|seq.to_string())}),
            )
        }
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
