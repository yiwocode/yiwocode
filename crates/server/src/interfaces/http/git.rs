//! Convert the strict transport shapes to closed application operations.
use super::{Result, projects::key, response::timestamp, workspace::changes};
use crate::{
    application::login::git::{Action, Plan, Preview, Request, Step},
    domain::authorization::WorkspaceId,
};
use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{
    error::ErrorCode::{InvalidArgument, NotFound},
    http,
};

#[derive(Deserialize)]
#[serde(
    deny_unknown_fields,
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Body {
    BranchCreate {
        revision: u64,
        branch: String,
        start_point: String,
    },
    BranchSwitch {
        revision: u64,
        branch: String,
    },
    Stage {
        revision: u64,
        paths: Vec<String>,
    },
    Unstage {
        revision: u64,
        paths: Vec<String>,
    },
    Commit {
        revision: u64,
        paths: Vec<String>,
        message: String,
    },
}

impl From<Body> for Plan {
    fn from(body: Body) -> Self {
        let (revision, action) = match body {
            Body::BranchCreate {
                revision,
                branch,
                start_point,
            } => (
                revision,
                Action::Create {
                    branch,
                    start: start_point,
                },
            ),
            Body::BranchSwitch { revision, branch } => (revision, Action::Switch(branch)),
            Body::Stage { revision, paths } => (revision, Action::Stage(paths)),
            Body::Unstage { revision, paths } => (revision, Action::Unstage(paths)),
            Body::Commit {
                revision,
                paths,
                message,
            } => (revision, Action::Commit { paths, message }),
        };
        Self { revision, action }
    }
}

pub(super) fn route(path: &str) -> Option<(WorkspaceId, &str)> {
    let (id, path) = path.strip_prefix("workspaces/")?.split_once("/git/")?;
    (matches!(path, "preview" | "actions") || path.starts_with("actions/"))
        .then_some((WorkspaceId::decode(id)?, path))
}

pub(super) fn decode(request: &hyper::Request<()>, path: &str, data: &[u8]) -> Result<Request> {
    let (workspace, resource) = route(path).ok_or(NotFound)?;
    let (key, step) = match (request.method(), resource) {
        (&Method::POST, "preview") => {
            let input: Body = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
            (key(request)?, Step::Preview(input.into()))
        }
        (&Method::POST, "actions") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields, rename_all = "camelCase")]
            struct Confirm {
                preview_id: String,
                plan: Body,
            }
            let input: Confirm = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
            (
                key(request)?,
                Step::Confirm {
                    preview: input.preview_id,
                    plan: input.plan.into(),
                },
            )
        }
        (&Method::GET, path) => (
            path.strip_prefix("actions/").ok_or(NotFound)?.to_owned(),
            Step::Receipt,
        ),
        _ => return Err(NotFound),
    };
    Ok(Request {
        workspace,
        key,
        step,
    })
}

pub(super) fn preview(input: Preview) -> Result<Value> {
    let obs = input.observed;
    let mut risks = vec!["externalWriters", "hooksDisabled"];
    if obs.publish.is_none() {
        risks.push("executionUnavailable");
    }
    let mut plan = json!({"revision":input.plan.revision,"action":input.plan.kind()});
    match input.plan.action {
        Action::Create { branch, start } => {
            plan["branch"] = branch.into();
            plan["startPoint"] = start.into();
        }
        Action::Switch(branch) => plan["branch"] = branch.into(),
        Action::Stage(paths) | Action::Unstage(paths) => plan["paths"] = paths.into(),
        Action::Commit { paths, message } => {
            plan["paths"] = paths.into();
            plan["message"] = message.into();
        }
    }
    let mut body = json!({"previewId":input.id,"workspaceId":input.workspace.encode(),"repositoryId":obs.repository,
        "expiresAt":timestamp(input.expires)?,"plan":plan,"head":obs.head,"branch":obs.branch,"targetOid":obs.target,
        "indexDigest":obs.index,"worktreeDigest":data_encoding::HEXLOWER.encode(&obs.inventory),
        "changes":changes(obs.changes),"staged":changes(obs.staged),"risks":risks});
    if let Some(commit) = obs.commit {
        body["author"] = json!({"name":commit.author,"email":commit.email});
        body["treeId"] = commit.tree.into();
    }
    Ok(body)
}
