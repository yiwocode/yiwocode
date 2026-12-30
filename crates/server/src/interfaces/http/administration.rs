//! Administration pages project only authorized metadata. A cursor never grants access.
use super::{
    Failure, Reply, Result, State,
    context::{bytes, hex},
    projects, public,
    request::single,
    setup,
};
use crate::application::login::{
    PasswordSession, SetupStore,
    administration::{Edit, Operation, Output},
    audit::{AuditCursor, AuditDecision, AuditRecord, AuditResource},
    revocation::{DeviceLoginId, DeviceOwner, ManagementStore, Revocation},
};
use crate::domain::{
    authorization::{ProjectId, Role},
    login::{Client, Denial},
};
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{
    error::{ErrorCode, ErrorCode::*},
    http,
};

pub(super) enum Route<'a> {
    Users,
    Account(&'a str),
    Members(&'a str),
    Devices(Option<&'a str>, Option<&'a str>),
    Audit,
}

pub(super) fn route<'a>(method: &Method, path: &'a str) -> Option<Route<'a>> {
    let mut parts = path.split('/');
    let result = match (
        method,
        parts.next()?,
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (&Method::GET, "users", None, None, None) => Route::Users,
        (&Method::PATCH, "users", Some(id), None, None) => Route::Account(id),
        (&Method::GET, "projects", Some(id), Some("members"), None) => Route::Members(id),
        (&Method::GET, "devices", None, None, None) => Route::Devices(None, None),
        (&Method::GET, "users", Some(id), Some("devices"), None) => Route::Devices(Some(id), None),
        (&Method::DELETE, "devices", Some(login), None, None) => Route::Devices(None, Some(login)),
        (&Method::DELETE, "users", Some(id), Some("devices"), Some(login)) => {
            Route::Devices(Some(id), Some(login))
        }
        (&Method::GET, "audit", None, None, None) => Route::Audit,
        _ => return None,
    };
    parts.next().is_none().then_some(result)
}

fn error(e: Failure) -> ErrorCode {
    match e {
        Failure::Denied(Denial::Invalid) => Forbidden,
        Failure::KeyConflict => IdempotencyConflict,
        _ => public(e),
    }
}

fn id(raw: &str) -> Result<[u8; 16]> {
    bytes(raw).map_err(|_| InvalidArgument)
}

fn client(kind: Client) -> &'static str {
    match kind {
        Client::Web => "web",
        Client::Cli => "cli",
    }
}

fn cursor(c: AuditCursor) -> String {
    format!("{}.{}.{}.{}", c.at, hex(&c.event), c.source, c.query_limit)
}

fn before(raw: &str) -> Result<AuditCursor> {
    let mut parts = raw.split('.');
    let number = |s: Option<&str>| {
        s.and_then(|n| n.parse::<i64>().ok())
            .filter(|n| *n >= 0)
            .ok_or(InvalidArgument)
    };
    let c = AuditCursor {
        at: number(parts.next())?,
        event: id(parts.next().ok_or(InvalidArgument)?)?,
        source: number(parts.next())?,
        query_limit: number(parts.next())?,
    };
    if !(1..=10).contains(&c.source) || cursor(c) != raw {
        return Err(InvalidArgument);
    }
    Ok(c)
}

fn event(e: AuditRecord) -> Value {
    let decision = match e.decision {
        AuditDecision::Allowed => "allowed",
        AuditDecision::Denied => "denied",
        AuditDecision::Restricted => "restricted",
    };
    let mut value = json!({"eventId":hex(&e.event_id),"recordedAt":e.recorded_at,"requestId":hex(&e.request_id),
        "serverId":e.server_id,"actorId":e.actor_id,"action":e.action,"decision":decision,"outcome":e.outcome,"reason":e.reason});
    if let Some(b) = e.binding {
        value["deviceId"] = hex(&b.device).into();
        value["clientKind"] = client(b.client).into();
    }
    let target = match e.resource {
        AuditResource::Membership {
            project_id,
            target_id,
            device_id,
        } => {
            value["projectId"] = project_id.into();
            value["deviceId"] = hex(&device_id).into();
            Some(target_id)
        }
        AuditResource::Server { created_user_id } => created_user_id,
        AuditResource::Account(id) | AuditResource::DeviceList(id) => id,
        AuditResource::DeviceLogin { owner_id, login_id } => {
            if let Some(id) = login_id {
                value["loginId"] = hex(&id.0).into()
            }
            owner_id
        }
        AuditResource::Audit => None,
    };
    if let Some(id) = target {
        value["targetId"] = id.into()
    }
    value
}

fn page(items: Vec<Value>, last: Option<String>, revision: Option<i64>) -> Reply {
    let full = items.len() == 64;
    let mut body = json!({"items":items,"sharedHostRequiresTrust":true});
    if full {
        body["nextCursor"] = last.into()
    }
    if let Some(n) = revision {
        body["aclRevision"] = n.into()
    }
    Response::new(body.to_string())
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Patch {
    Disable { disabled: bool },
    Role { role: String },
}

fn edit(body: &[u8]) -> Result<Edit> {
    match http::decode(http::VERSION, body).map_err(|_| InvalidArgument)? {
        Patch::Disable { disabled: true } => Ok(Edit::Disable),
        Patch::Disable { disabled: false } => Err(InvalidArgument),
        Patch::Role { role } => Ok(Edit::Role(match role.as_str() {
            "Admin" => Role::Admin,
            "Member" => Role::Member,
            "Viewer" => Role::Viewer,
            _ => return Err(InvalidArgument),
        })),
    }
}

fn directory(result: Output) -> Result<Reply> {
    let (items, revision) = match result {
        Output::Denied => return Err(Forbidden),
        Output::Conflict => return Err(Conflict),
        Output::Applied => return Ok(Response::new(json!({"updated":true}).to_string())),
        Output::Users(users) => {
            let mut items = Vec::with_capacity(users.len());
            for user in users {
                let role = match user.role {
                    Role::Admin => "Admin",
                    Role::Member => "Member",
                    Role::Viewer => "Viewer",
                };
                items.push(json!({"userId":user.id,"username":user.name,"role":role,
                    "revision":user.revision,"disabled":user.disabled}));
            }
            (items, None)
        }
        Output::Members { items, revision } => {
            let rows = items
                .into_iter()
                .map(|(user, scope)| json!({"userId":user,"scope":scope.encode()}))
                .collect();
            (rows, Some(revision))
        }
    };
    for item in &items {
        id(item["userId"].as_str().ok_or(StorageUnavailable)?).map_err(|_| StorageUnavailable)?;
    }
    let last = items
        .last()
        .and_then(|item| item["userId"].as_str())
        .map(str::to_owned);
    Ok(page(items, last, revision))
}

impl<S: SetupStore + ManagementStore> State<'_, S> {
    pub(super) async fn administration(
        &mut self,
        actor: &PasswordSession,
        listener: std::net::SocketAddr,
        request: &Request<()>,
        route: Route<'_>,
        body: &[u8],
    ) -> Result<Reply> {
        let after = match request.uri().query() {
            None => None,
            Some(q) if request.method() == Method::GET => {
                Some(q.strip_prefix("cursor=").ok_or(InvalidArgument)?)
            }
            _ => return Err(InvalidArgument),
        };
        let proof = || -> Result<_> {
            Ok(single(request.headers(), "x-recent-auth")?
                .and_then(|raw| setup::proof(actor, raw).ok())
                .filter(|proof| self.contexts.issued_proofs(listener, proof, actor)))
        };
        let operation = match route {
            Route::Audit => {
                let events = self
                    .flow
                    .audit_records(actor, actor.binding, after.map(before).transpose()?)
                    .await
                    .map_err(error)?;
                let next = events.last().map(|e| cursor(e.cursor));
                return Ok(page(events.into_iter().map(event).collect(), next, None));
            }
            Route::Devices(owner, login) => {
                let owner = if let Some(user) = owner {
                    id(user)?;
                    DeviceOwner::Account(user)
                } else {
                    DeviceOwner::Own
                };
                if let Some(key) = login {
                    let proof = Revocation::Remote(projects::key(request)?, proof()?);
                    let _invalidated = self
                        .flow
                        .revoke_with(actor, actor.binding, owner, DeviceLoginId(id(key)?), proof)
                        .await
                        .map_err(error)?;
                    let mut reply = Reply::default();
                    *reply.status_mut() = StatusCode::NO_CONTENT;
                    return Ok(reply);
                }
                let rows = self
                    .flow
                    .list_devices(
                        actor,
                        actor.binding,
                        owner,
                        after.map(id).transpose()?.map(DeviceLoginId),
                    )
                    .await
                    .map_err(error)?;
                let next = rows.last().map(|row| hex(&row.id.0));
                let items = rows.into_iter().map(|row| { json!({"loginId":hex(&row.id.0),"deviceId":hex(&row.binding.device),
                    "clientKind":client(row.binding.client),"createdAt":row.created_at,"expiresAt":row.expires_at,"current":row.current}) }).collect();
                return Ok(page(items, next, None));
            }
            Route::Account(user) => {
                id(user)?;
                Operation::Edit {
                    target: user.to_owned(),
                    key: projects::key(request)?,
                    revision: projects::revision(request)?,
                    change: edit(body)?,
                    proof: proof()?,
                }
            }
            Route::Users | Route::Members(_) => {
                let project = if let Route::Members(raw) = route {
                    Some(ProjectId::decode(raw).ok_or(InvalidArgument)?)
                } else {
                    None
                };
                if let Some(key) = after {
                    id(key)?;
                }
                Operation::List {
                    project,
                    after: after.unwrap_or_default().to_owned(),
                }
            }
        };
        directory(self.flow.directory(actor, operation).await.map_err(error)?)
    }
}
