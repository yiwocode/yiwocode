//! Only supported model settings and a versioned slot cross this boundary.
//! No raw provider, environment or absolute directory information is returned.
use super::{Result, projects::key};
use crate::application::login::{
    onboarding::{Catalog, Intent, Request},
    projects::Operation,
};
use crate::domain::{
    authorization::{ProjectId, WorkspaceId},
    native::{Profile, Status},
};
use hyper::Method;
use serde::Deserialize;
use serde_json::json;
use yiwocode_protocol::{error::ErrorCode::*, http};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Choice {
    action: String,
    workspace_id: String,
    slot: u8,
    service_revision: Option<i64>,
    revision: i64,
    name: String,
    model: String,
    effort: String,
}

pub(super) fn decode(request: &hyper::Request<()>, path: &str, body: &[u8]) -> Result<Operation> {
    use crate::domain::native::Provider;
    let (mut provider, mut selected) = (None, None);
    if let Some(query) = request.uri().query() {
        if request.method() != Method::GET {
            return Err(InvalidArgument);
        }
        for pair in query.split('&') {
            match pair.split_once('=') {
                Some(("provider", "codex")) if path == "projects/agents" && provider.is_none() => {
                    provider = Some(Provider::Codex)
                }
                Some(("provider", "rpi")) if provider.is_none() => provider = Some(Provider::Rpi),
                Some(("provider", "acp")) if provider.is_none() => provider = Some(Provider::Acp),
                Some(("provider", "pi")) if provider.is_none() => provider = Some(Provider::Pi),
                Some(("provider", "agy")) if provider.is_none() => provider = Some(Provider::Agy),
                Some(("provider", "grok")) if provider.is_none() => provider = Some(Provider::Grok),
                Some(("provider", "claude")) if provider.is_none() => {
                    provider = Some(Provider::Claude)
                }
                Some(("workspaceId", id)) if selected.is_none() => {
                    selected = Some(WorkspaceId::decode(id).ok_or(InvalidArgument)?)
                }
                _ => return Err(InvalidArgument),
            }
        }
    }
    let op = if path == "projects/agents" {
        if request.method() != Method::GET || selected.is_some() {
            return Err(InvalidArgument);
        }
        Request::Agent(provider.ok_or(InvalidArgument)?)
    } else if path == "projects/directories" && request.method() == Method::PUT {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Browse {
            path: String,
        }
        let input: Browse = http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
        Request::Browse(input.path)
    } else {
        let id = path
            .strip_prefix("projects/")
            .and_then(|s| s.strip_suffix("/native"))
            .and_then(ProjectId::decode)
            .ok_or(NotFound)?;
        let intent = match *request.method() {
            Method::GET => Intent::Inspect(provider.unwrap_or(Provider::Codex), selected),
            Method::PUT => {
                let input: Choice =
                    http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
                let workspace = WorkspaceId::decode(&input.workspace_id).ok_or(InvalidArgument)?;
                let profile = Profile {
                    slot: input.slot,
                    service_revision: input.service_revision,
                    revision: input.revision,
                    name: input.name,
                    model: input.model,
                    effort: input.effort,
                };
                let key = key(request)?;
                match input.action.as_str() {
                    "save" => Intent::Save(workspace, profile, key),
                    "select" => Intent::Select(workspace, profile),
                    _ => return Err(InvalidArgument),
                }
            }
            _ => return Err(NotFound),
        };
        Request::Native(id, intent)
    };
    Ok(Operation::Onboard(Box::new(op)))
}

pub(super) fn reply(catalog: Catalog) -> String {
    let Catalog {
        provider,
        agy_agents,
        grok_host,
        workspace_tools,
        grant,
        directory,
        probe,
        profiles,
    } = catalog;
    let Some(probe) = probe else {
        return json!({
            "host": directory.host, "path": grant.root,
            "git": directory.git, "directories": directory.directories
        })
        .to_string();
    };
    let status = match probe.status {
        Status::Ready => "ready",
        Status::Missing => "missing",
        Status::MissingModel => "missingModel",
        Status::SignedOut => "signedOut",
        Status::UnsupportedLogin => "unsupportedLogin",
        Status::Unsupported => "unsupported",
        Status::Unavailable => "unavailable",
    };
    if grant.workspace.is_none() {
        use crate::domain::native::Provider;
        let (name, login) = match provider {
            Provider::Codex => ("codex", Some("codex login")),
            Provider::Claude => ("claude", Some("claude auth login")),
            Provider::Rpi => ("rpi", Some("rpi auth login <provider>")),
            Provider::Pi => ("pi", Some("pi auth login <provider>")),
            Provider::Agy => ("agy", Some("agy login")),
            Provider::Grok => ("grok", Some("grok login")),
            Provider::Acp => ("acp", None),
        };
        return json!({
            "host": directory.host, "provider": name, "status": status,
            "modelCount": probe.models.len(), "login": login
        })
        .to_string();
    }
    let models = probe
        .models
        .into_iter()
        .map(|m| {
            let mut model = json!({
                "id": m.id, "inputs": m.inputs,
                "efforts": m.efforts, "defaultEffort": m.default_effort
            });
            if let Some(revision) = m.service_revision {
                model["serviceRevision"] = json!(revision);
            }
            model
        })
        .collect::<Vec<_>>();
    let profiles = profiles
        .into_iter()
        .map(|p| {
            let mut item = json!({
                "slot": p.slot, "name": p.name, "revision": p.revision,
                "model": p.model, "effort": p.effort
            });
            if let Some(revision) = p.service_revision {
                item["serviceRevision"] = json!(revision);
            }
            item
        })
        .collect::<Vec<_>>();
    let mut response = json!({
        "host": directory.host, "root": grant.root, "workspaceId": grant.workspace,
        "git": directory.git, "canManage": grant.manage, "version": probe.version,
        "status": status, "models": models, "profiles": profiles,
        "composer": super::native::composer(provider)
    });
    match agy_agents {
        Some(items) if !items.is_empty() => response["agyAgents"] = json!(items),
        None => response["agyRoleCheckFailed"] = json!(true),
        _ => (),
    }
    if let Some(summary) = grok_host {
        response["grokHost"] = json!(summary);
    }
    if let Some(available) = workspace_tools {
        response["workspaceTools"] = json!(available);
    }
    if let Some(revision) = probe.profile_revision {
        response["profileRevision"] = json!(revision);
    }
    response.to_string()
}
