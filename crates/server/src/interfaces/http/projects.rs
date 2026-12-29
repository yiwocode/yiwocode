//! Decode project routes and emit the caller's public metadata only.

use super::{Result, public, request::single, response::Reply};
use crate::application::login::discovery::{Login, Report};
use crate::application::login::projects::{Change, Error, Operation, Output, Project, Scope};
use crate::domain::{authorization::ProjectId, profiles::Blocked};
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
    if matches!(path, "projects/directories" | "projects/agents")
        || path
            .strip_prefix("projects/")
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(_, tail)| tail == "native")
    {
        return super::onboarding::decode(request, path, body);
    }
    if super::git::route(path).is_some() {
        return Ok(Operation::Git(super::git::decode(request, path, body)?));
    }
    if request.method() == Method::POST
        && let Some(project) = path
            .strip_prefix("projects/")
            .and_then(|s| s.strip_suffix("/worktrees"))
    {
        use crate::application::login::projects::{TreeAction, Worktree};
        use crate::domain::authorization::WorkspaceId;
        #[derive(Deserialize)]
        #[serde(
            deny_unknown_fields,
            tag = "action",
            rename_all = "camelCase",
            rename_all_fields = "camelCase"
        )]
        enum Body {
            Create {
                branch: String,
                expected_oid: String,
                confirm: bool,
            },
            Rename {
                branch: String,
                expected_oid: String,
                confirm: bool,
                workspace_id: String,
                new_branch: String,
            },
            Remove {
                branch: String,
                expected_oid: String,
                confirm: bool,
                workspace_id: String,
            },
        }
        let (branch, oid, action) =
            match http::decode(http::VERSION, body).map_err(|_| InvalidArgument)? {
                Body::Create {
                    branch,
                    expected_oid,
                    confirm: true,
                } => (branch, expected_oid, TreeAction::Create),
                Body::Rename {
                    branch,
                    expected_oid,
                    workspace_id,
                    new_branch,
                    confirm: true,
                } => (
                    branch,
                    expected_oid,
                    TreeAction::Rename(
                        WorkspaceId::decode(&workspace_id).ok_or(InvalidArgument)?,
                        new_branch,
                    ),
                ),
                Body::Remove {
                    branch,
                    expected_oid,
                    workspace_id,
                    confirm: true,
                } => (
                    branch,
                    expected_oid,
                    TreeAction::Remove(WorkspaceId::decode(&workspace_id).ok_or(InvalidArgument)?),
                ),
                _ => return Err(InvalidArgument),
            };
        return Ok(Operation::Worktree(Worktree {
            project: ProjectId::decode(project).ok_or(NotFound)?,
            branch,
            oid,
            action,
            key: key(request)?,
        }));
    }
    if request.method() == Method::PUT
        && let Some((project, selector)) = path
            .strip_prefix("projects/")
            .and_then(|s| s.split_once("/histories/"))
    {
        use crate::application::login::projects::Import;
        use crate::domain::authorization::WorkspaceId;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct Target {
            workspace_id: String,
        }
        if selector.len() != 64
            || !selector
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(NotFound);
        }
        let input: Target = http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
        return Ok(Operation::Import(Import {
            project: ProjectId::decode(project).ok_or(NotFound)?,
            workspace: WorkspaceId::decode(&input.workspace_id).ok_or(InvalidArgument)?,
            selector: selector.into(),
            key: key(request)?,
        }));
    }
    if request.method() == Method::PUT
        && let Some((project, alias)) = path
            .strip_prefix("projects/")
            .and_then(|p| p.split_once("/profiles/"))
    {
        use crate::application::login::projects::SaveProfile;
        use crate::domain::profiles::{Alias, Launch};
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Settings {
            name: String,
            executable: String,
            model: String,
            environment: String,
        }
        let input: Settings = http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
        return Ok(Operation::SaveProfile(SaveProfile {
            project: ProjectId::decode(project).ok_or(NotFound)?,
            alias: Alias::parse(alias.to_owned()).ok_or(InvalidArgument)?,
            name: input.name,
            launch: Launch::resolve(&input.executable, &input.model, &input.environment)
                .ok_or(InvalidArgument)?,
            expected_edit: request
                .headers()
                .contains_key("if-match")
                .then(|| revision(request))
                .transpose()?,
            key: key(request)?,
        }));
    }
    if let Some((project, user)) = path
        .strip_prefix("projects/")
        .and_then(|p| p.split_once("/members/"))
    {
        let id = ProjectId::decode(project).ok_or(NotFound)?;
        if user.is_empty()
            || user.len() > 128
            || !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(InvalidArgument);
        }
        let scope = match *request.method() {
            Method::PUT => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Grant {
                    scope: String,
                }
                let input: Grant =
                    http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
                Some(Scope::decode(&input.scope).ok_or(InvalidArgument)?)
            }
            Method::DELETE => None,
            _ => return Err(NotFound),
        };
        return Ok(Operation::Membership(Change {
            id,
            target: user.into(),
            scope,
            key: key(request)?,
            revision: revision(request)?,
        }));
    }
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
        (&Method::GET, path) if path.ends_with("/histories") => {
            let id = path
                .strip_prefix("projects/")
                .and_then(|p| p.strip_suffix("/histories"))
                .and_then(ProjectId::decode)
                .ok_or(NotFound)?;
            Ok(Operation::Histories(id))
        }
        (&Method::GET, path) if path.contains("/profiles") => {
            let mut parts = path.strip_prefix("projects/").ok_or(NotFound)?.split('/');
            let id = parts.next().and_then(ProjectId::decode).ok_or(NotFound)?;
            if parts.next() != Some("profiles") {
                return Err(NotFound);
            }
            let selection = match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (None, None, None, None) => None,
                (Some(profile), Some("models"), Some(model), None) => {
                    Some((profile.to_owned(), model.to_owned()))
                }
                _ => return Err(NotFound),
            };
            Ok(Operation::Profiles(id, selection))
        }
        (&Method::GET, path) if path.ends_with("/worktrees") => {
            let id = path
                .strip_prefix("projects/")
                .and_then(|p| p.strip_suffix("/worktrees"))
                .and_then(ProjectId::decode)
                .ok_or(NotFound)?;
            Ok(Operation::Worktrees(id))
        }
        (&Method::GET, path) if path.ends_with("/git-write-check") => {
            let (project, workspace) = path
                .strip_prefix("projects/")
                .and_then(|s| s.strip_suffix("/git-write-check"))
                .and_then(|p| p.split_once("/workspaces/"))
                .ok_or(NotFound)?;
            Ok(Operation::GitWriteCheck(
                ProjectId::decode(project).ok_or(NotFound)?,
                workspace.into(),
            ))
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
    json!({"id":project.id.encode(),"name":project.name,"revision":project.revision,"aclRevision":project.acl_revision,"workspaceId":project.workspace})
}

fn guidance(reason: Blocked) -> &'static str {
    match reason {
        Blocked::Version => "checkVersionOnHost",
        Blocked::Timeout => "retryProbeOnHost",
        Blocked::Executable => "verifyExecutableOnHost",
        Blocked::Login => "signInOnHost",
        Blocked::VerifyLogin => "verifyLoginOnHost",
        Blocked::Model => "configureModelOnHost",
    }
}

pub(super) fn discovery(reports: Vec<Report>) -> Reply {
    let items = reports
        .into_iter()
        .map(|r| {
            let login = match r.login {
                Login::SignedIn => "signedIn",
                Login::SignedOut => "signedOut",
                Login::NotRequired => "notRequired",
                Login::Unknown => "unknown",
            };
            json!({
                "id": r.target.id, "revision": r.target.revision, "fixture": true,
                "version": r.version, "login": login, "account": r.account,
                "quota": r.remaining.map(|n|json!({"remaining":n,"unit":"requests"})),
                "model": r.model, "remedy": r.blocked.map(guidance)
            })
        })
        .collect::<Vec<_>>();
    Response::new(json!({"items": items}).to_string())
}

fn profile_view(profile: crate::domain::profiles::Profile) -> Value {
    use crate::domain::profiles::Profile;
    let remedy = profile.ready().err().map(guidance);
    let adapter = match profile {
        Profile::Mock => "mock",
        Profile::RpiFixture(_) => "rpi",
    };
    let models = if remedy.is_none() {
        vec![profile.model()]
    } else {
        vec![]
    };
    json!({"id":profile.id(),"adapter":adapter,"revision":Profile::REVISION,"models":models,
        "available":remedy.is_none(),"remedy":remedy,"fixture":matches!(profile,Profile::RpiFixture(_))})
}

fn managed_view(p: crate::domain::profiles::Managed, admin: bool) -> Value {
    let mut view = json!({"id":p.alias.id(),"adapter":"mock","revision":p.revision,"name":p.name,
        "models":[p.launch.model()],"available":true,"remedy":null,"fixture":true});
    if admin {
        view["editRevision"] = json!(p.edit);
        view["executable"] = json!("mock");
        view["environment"] = json!(p.launch.environment());
    }
    view
}

pub(super) fn reply(output: Output) -> Result<Reply> {
    let (status, body) = match output {
        Output::PlanSetup(_)=>return Err(StorageUnavailable),
        Output::Setup(catalog)=>(StatusCode::OK,super::onboarding::reply(*catalog)),
        Output::Imported(session, count) => (StatusCode::OK,json!({"sessionId": session.encode(),"itemCount":count}).to_string()),
        Output::Histories(items) => {
            use crate::domain::history::State;
            let entries = items.into_iter().map(|item| {
                let state = match item.state {
                    State::Available => "available",
                    State::External => "external",
                    State::Unsupported => "unsupported",
                    State::Unverified => "unverified",
                };
                if let Some(p)=item.preview {json!({"id":item.id,"source":item.source,"state":state,"fixture":false,"title":p.title,"note":p.note,"root":p.root,"updatedAt":p.updated,"model":p.model,"sessionId":p.session})} else {json!({"id":item.id,"source":item.source,"state":state,"fixture":true})}
            }).collect::<Vec<_>>();
            (StatusCode::OK, json!({"items":entries}).to_string())
        }
        Output::Managed(p,admin) => (StatusCode::OK,managed_view(p,admin).to_string()),
        Output::Profiles(catalog,managed,admin) => (StatusCode::OK,json!({"items":catalog.profiles().map(profile_view).chain(managed.into_iter().map(|p|managed_view(p,admin))).collect::<Vec<_>>(),"nextCursor":null}).to_string()),
        Output::Profile(profile) => (StatusCode::OK,profile_view(profile).to_string()),
        Output::GitGranted | Output::Publishing(_) | Output::GitJob(_)=>return Err(StorageUnavailable),
        Output::Preview(input)=>(StatusCode::OK,super::git::preview(*input)?.to_string()),
        Output::Receipt(receipt) => {
            let mut body = json!({"requestId":receipt.key,"state":receipt.state,"revision":receipt.revision});
            if let Some(id) = receipt.commit_id {
                body["commitId"] = id.into();
            }
            (StatusCode::OK, body.to_string())
        }
        Output::Worktree(workspace) => (StatusCode::OK,json!({"workspaceId":workspace.encode()}).to_string()),
        Output::Worktrees(trees) => {
            let items = trees.into_iter().map(|tree| json!({
                "workspaceId":tree.workspace.encode(),"branch":tree.branch,"expectedOid":tree.oid
            })).collect::<Vec<_>>();
            (StatusCode::OK, json!({"items":items}).to_string())
        }
        Output::Registered(project) => (StatusCode::CREATED, view(project).to_string()),
        Output::Listed(page, next) => (
            StatusCode::OK,
            json!({"items":page.into_iter().map(view).collect::<Vec<_>>(),
            "nextCursor":next.map(ProjectId::encode)})
            .to_string(),
        ),
        Output::Workspaces {primary:ws,busy,trees,root} => {
            let mut items=vec![json!({"id":ws.id,"default":true,"busy":busy,"writableOverlap":ws.overlap,"execute":ws.execute,"gitWrite":ws.git_write})];
            if let Some(root) = root {
                items[0]["root"] = json!(root);
            }
            items.extend(trees.into_iter().map(|tree|json!({"id":tree.workspace.encode(),"default":false,
                "branch":tree.branch,"expectedOid":tree.oid,"busy":tree.busy,
                "writableOverlap":ws.overlap,"execute":ws.execute,"gitWrite":ws.git_write})));
            (StatusCode::OK,json!({"items":items,"nextCursor":null}).to_string())
        },
        Output::Granted(revision) => (StatusCode::OK,json!({"aclRevision":revision}).to_string()),
        Output::WriteCheck(overlap) => (StatusCode::OK,json!({"writableOverlap":overlap}).to_string()),
        Output::Removed | Output::Revoked => (StatusCode::NO_CONTENT, String::new()),
    };
    let mut reply = Response::new(body);
    *reply.status_mut() = status;
    Ok(reply)
}

pub(super) fn error(error: Error) -> ErrorCode {
    match error {
        Error::Login(e) => public(e),
        Error::Forbidden => Forbidden,
        Error::Invalid | Error::Directory(_) => InvalidArgument,
        Error::Missing => NotFound,
        Error::TransferTooLarge => PayloadTooLarge,
        Error::Unsupported => UnsupportedCapability,
        Error::Busy => SessionBusy,
        Error::Expired => PreviewExpired,
        Error::Cursor => CursorExpired,
        Error::Conflict | Error::Worktree(_) => Conflict,
        Error::Key => IdempotencyConflict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_is_still_a_valid_membership_target() {
        let path = "projects/0123456789abcdef0123456789abcdef/members/native";
        for method in [Method::PUT, Method::DELETE] {
            let request = Request::builder()
                .method(method)
                .header("If-Match", "\"1\"")
                .header("Idempotency-Key", "change")
                .body(())
                .unwrap();
            assert!(matches!(
                decode(&request, path, br#"{"scope":"view"}"#),
                Ok(Operation::Membership(Change { target, .. })) if target == "native"
            ));
        }
    }
}
