//! Share a closed review contract between the workbench and private script pipe.
//! The server is authoritative for every write, including prior-key lookups.
mod confirm;
mod preview;
use crate::{
    Error,
    review::{self, Page, Query, Status},
    sessions::id,
    wire::Wire,
};
use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use yiwocode_protocol::{VERSION, http};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Target {
    pub project_id: String,
    pub workspace_id: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Plan {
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
    WorktreeCreate {
        branch: String,
        expected_oid: String,
    },
    WorktreeRename {
        branch: String,
        new_branch: String,
        expected_oid: String,
        workspace_id: String,
    },
    WorktreeRemove {
        branch: String,
        expected_oid: String,
        workspace_id: String,
    },
}

pub(crate) fn hash(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
pub(crate) fn branch(s: &str) -> bool {
    s.len() <= 128
        && review::valid(s)
        && s != "HEAD"
        && !s.starts_with('-')
        && !s.contains("..")
        && s.split('/')
            .all(|segment| !segment.starts_with('.') && !segment.ends_with(".lock"))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
}
fn key(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(crate) fn unique() -> Result<String, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    Ok(HEXLOWER.encode(&bytes))
}
impl Plan {
    fn revision(&self) -> Option<u64> {
        match self {
            Self::BranchCreate { revision, .. }
            | Self::BranchSwitch { revision, .. }
            | Self::Stage { revision, .. }
            | Self::Unstage { revision, .. }
            | Self::Commit { revision, .. } => Some(*revision),
            _ => None,
        }
    }
    fn valid(&self) -> bool {
        if let Self::Commit { message, .. } = self
            && (message.trim().is_empty()
                || message.len() > 4096
                || message
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n')))
        {
            return false;
        }
        if self.revision().is_some_and(|v| v > 9_007_199_254_740_991) {
            return false;
        }
        match self {
            Self::BranchCreate {
                branch: name,
                start_point,
                ..
            } => branch(name) && (start_point == "HEAD" || branch(start_point)),
            Self::BranchSwitch { branch: name, .. } => branch(name),
            Self::Stage { paths, .. }
            | Self::Unstage { paths, .. }
            | Self::Commit { paths, .. } => {
                (1..=128).contains(&paths.len())
                    && paths.iter().enumerate().all(|(i, path)| {
                        review::valid(path)
                            && !paths[..i].contains(path)
                            && !path.split('/').any(|p| p.eq_ignore_ascii_case(".git"))
                    })
            }
            Self::WorktreeCreate {
                branch: name,
                expected_oid,
            } => branch(name) && hash(expected_oid, 40),
            Self::WorktreeRename {
                branch: name,
                new_branch,
                expected_oid,
                workspace_id,
            } => {
                branch(name)
                    && branch(new_branch)
                    && !name.eq_ignore_ascii_case(new_branch)
                    && hash(expected_oid, 40)
                    && id(workspace_id)
            }
            Self::WorktreeRemove {
                branch: name,
                expected_oid,
                workspace_id,
            } => branch(name) && hash(expected_oid, 40) && id(workspace_id),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tree {
    pub workspace_id: String,
    pub branch: String,
    pub expected_oid: String,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Trees {
    pub items: Vec<Tree>,
}

pub(crate) struct Git<'a> {
    pub wire: &'a Wire,
    pub token: &'a str,
    pub target: Target,
}
impl Git<'_> {
    fn route(&self, action: &str) -> String {
        format!("workspaces/{}/git/{action}", self.target.workspace_id)
    }
    fn trees_route(&self) -> String {
        format!("projects/{}/worktrees", self.target.project_id)
    }
    pub async fn access(&self) -> Result<bool, Error> {
        if !id(&self.target.workspace_id) || !id(&self.target.project_id) {
            return Err(Error::ScriptUsage);
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Grant {
            writable_overlap: bool,
        }
        let path = format!(
            "projects/{}/workspaces/{}/git-write-check",
            self.target.project_id, self.target.workspace_id
        );
        let reply = self
            .wire
            .request(&path, None, Some(self.token), 200)
            .await?;
        Ok(http::decode::<Grant>(VERSION, &reply)?.writable_overlap)
    }
    pub async fn trees(&self) -> Result<Trees, Error> {
        self.access().await?;
        let reply = self
            .wire
            .request(&self.trees_route(), None, Some(self.token), 200)
            .await?;
        let trees: Trees = http::decode(VERSION, &reply)?;
        if trees.items.len() > 32
            || trees.items.iter().enumerate().any(|(i, t)| {
                !id(&t.workspace_id)
                    || t.workspace_id == self.target.workspace_id
                    || !branch(&t.branch)
                    || !hash(&t.expected_oid, 40)
                    || trees.items[..i]
                        .iter()
                        .any(|other| other.workspace_id == t.workspace_id)
            })
        {
            return Err(Error::Protocol);
        }
        self.access().await?;
        Ok(trees)
    }
    pub async fn status(&self) -> Result<Status, Error> {
        let Page::Status(status) = (Query::Status {})
            .load(self.wire, self.token, &self.target.workspace_id)
            .await?
        else {
            return Err(Error::Protocol);
        };
        Ok(status)
    }
}

pub(crate) struct Draft {
    pub request_id: String,
    pub plan: Plan,
}
pub(crate) struct Consent {
    pub draft: Draft,
    pub preview_id: String,
    pub digest: String,
}
pub(crate) struct Review {
    pub consent: Consent,
    pub value: Value,
}
enum Operation {
    Trees,
    Preview(Draft),
    Confirm(Consent),
    Receipt(String),
}
pub(crate) struct Command {
    target: Target,
    operation: Operation,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    project_id: String,
    workspace_id: String,
    #[serde(default, deserialize_with = "provided")]
    request_id: Option<String>,
    plan: Box<serde_json::value::RawValue>,
    #[serde(default, deserialize_with = "provided")]
    preview_id: Option<String>,
    #[serde(default, deserialize_with = "provided")]
    confirm_digest: Option<String>,
}
fn provided<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
fn parse<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, Error> {
    http::decode(VERSION, s.as_bytes()).map_err(|_| Error::ScriptUsage)
}
impl Command {
    pub fn parse(name: &str, raw: &str) -> Result<Self, Error> {
        let (target, operation) = match name {
            "git-trees" => (parse(raw)?, Operation::Trees),
            "git-receipt" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Lookup {
                    project_id: String,
                    workspace_id: String,
                    request_id: String,
                }
                let lookup: Lookup = parse(raw)?;
                if !key(&lookup.request_id) {
                    return Err(Error::ScriptUsage);
                }
                (
                    Target {
                        project_id: lookup.project_id,
                        workspace_id: lookup.workspace_id,
                    },
                    Operation::Receipt(lookup.request_id),
                )
            }
            "git-preview" | "git-confirm" => {
                let input: Input = parse(raw)?;
                let plan: Plan = parse(input.plan.get())?;
                if !plan.valid()
                    || serde_json::to_value(&plan)? != parse::<Value>(input.plan.get())?
                {
                    return Err(Error::ScriptUsage);
                }
                // A receipt does not echo the full plan. Generate the write key here
                // so independent previews cannot accidentally share a readback.
                let operation = match (
                    name,
                    input.request_id,
                    input.preview_id,
                    input.confirm_digest,
                ) {
                    ("git-preview", None, None, None) => Operation::Preview(Draft {
                        request_id: unique()?,
                        plan,
                    }),
                    ("git-confirm", Some(request_id), Some(preview_id), Some(digest))
                        if key(&request_id) && id(&preview_id) && hash(&digest, 64) =>
                    {
                        Operation::Confirm(Consent {
                            draft: Draft { request_id, plan },
                            preview_id,
                            digest,
                        })
                    }
                    _ => return Err(Error::ScriptUsage),
                };
                (
                    Target {
                        project_id: input.project_id,
                        workspace_id: input.workspace_id,
                    },
                    operation,
                )
            }
            _ => return Err(Error::ScriptUsage),
        };
        if !id(&target.workspace_id) || !id(&target.project_id) {
            return Err(Error::ScriptUsage);
        }
        Ok(Self { target, operation })
    }
    pub async fn run(self, wire: &Wire, token: &str) -> Result<(Value, u8), Error> {
        let git = Git {
            wire,
            token,
            target: self.target,
        };
        match self.operation {
            Operation::Trees => Ok((serde_json::to_value(git.trees().await?)?, 0)),
            Operation::Preview(draft) => Ok((git.preview(draft).await?.value, 0)),
            Operation::Confirm(consent) => git.confirm(consent).await,
            Operation::Receipt(key) => git.receipt(&key, None).await,
        }
    }
}
