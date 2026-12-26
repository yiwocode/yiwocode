//! The server binds a preview ID to the repository observation. Reconcile it
//! with the selected status and read patches at that same revision.
use super::{Consent, Draft, Error, Git, Plan, Review, hash, id, provided, unique};
use crate::review::{self, Change, Page, Query, Status};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use yiwocode_protocol::{Timestamp, VERSION, http};

fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d)
}
fn distinct(rows: &[Change]) -> bool {
    let mut paths = BTreeSet::new();
    rows.iter().all(|c| paths.insert(&c.path))
}

#[derive(Serialize, Deserialize)]
struct Author {
    name: String,
    email: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    #[serde(skip_serializing)]
    preview_id: String,
    #[serde(skip_serializing)]
    workspace_id: String,
    #[serde(skip_serializing)]
    plan: Value,
    repository_id: String,
    expires_at: Timestamp,
    #[serde(deserialize_with = "nullable")]
    head: Option<String>,
    #[serde(deserialize_with = "nullable")]
    branch: Option<String>,
    #[serde(deserialize_with = "nullable")]
    target_oid: Option<String>,
    index_digest: String,
    worktree_digest: String,
    staged: Vec<Change>,
    changes: Vec<Change>,
    risks: Vec<String>,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    tree_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<Author>,
}
impl Details {
    fn matches(&self, workspace: &str, plan: &Plan, status: &Status) -> Result<bool, Error> {
        if self.workspace_id != workspace
            || !id(&self.preview_id)
            || self.plan != serde_json::to_value(plan)?
            || ![
                &self.repository_id,
                &self.index_digest,
                &self.worktree_digest,
            ]
            .into_iter()
            .all(|s| hash(s, 64))
            || !distinct(&self.changes)
            || !distinct(&self.staged)
            || self.head != status.head
            || self.branch != status.branch
            || self.staged != status.staged
            || self.risks.len() != 2
            || !["externalWriters", "hooksDisabled"]
                .iter()
                .all(|risk| self.risks.iter().any(|s| s == risk))
        {
            return Ok(false);
        }
        let commit = matches!(plan, Plan::Commit { .. });
        if commit {
            if !self.tree_id.as_ref().is_some_and(|s| hash(s, 40))
                || !self
                    .author
                    .as_ref()
                    .is_some_and(|a| !a.name.trim().is_empty() && !a.email.trim().is_empty())
            {
                return Ok(false);
            }
        } else if self.tree_id.is_some() || self.author.is_some() {
            return Ok(false);
        }
        Ok(match plan {
            Plan::Stage { paths, .. }
            | Plan::Unstage { paths, .. }
            | Plan::Commit { paths, .. } => {
                let available = if matches!(plan, Plan::Stage { .. }) {
                    &status.changes
                } else {
                    &status.staged
                };
                self.target_oid == status.head
                    && (!commit || self.changes == status.staged)
                    && self
                        .changes
                        .iter()
                        .eq(available.iter().filter(|c| paths.contains(&c.path)))
                    && self
                        .changes
                        .iter()
                        .all(|c| c.original_path.as_ref().is_none_or(|s| paths.contains(s)))
                    && paths.iter().all(|p| {
                        self.changes
                            .iter()
                            .any(|c| c.path == *p || c.original_path.as_ref() == Some(p))
                    })
            }
            Plan::BranchCreate { .. } | Plan::BranchSwitch { .. } => {
                self.target_oid.as_ref().is_some_and(|s| hash(s, 40))
                    && self.changes.len() <= 2048
                    && self.changes.iter().all(|c| {
                        review::valid(&c.path)
                            && c.original_path.is_none()
                            && matches!(c.change.as_str(), "M" | "A" | "D")
                            && hash(&c.digest, 64)
                    })
            }
            _ => false,
        })
    }
}

impl Git<'_> {
    async fn details(
        &self,
        plan: &Plan,
        revision: u64,
    ) -> Result<(String, Value, Vec<Page>), Error> {
        let status = self.status().await?;
        if status.revision != revision {
            return Err(Error::Conflict);
        }
        let raw = self
            .wire
            .exchange(
                &self.route("preview"),
                Some(serde_json::to_string(plan)?),
                Some(self.token),
                200,
                Some(&unique()?),
            )
            .await?;
        let details: Details = http::decode(VERSION, &raw)?;
        if !details.matches(&self.target.workspace_id, plan, &status)? {
            return Err(Error::Protocol);
        }
        let mut patches = Vec::new();
        let scope = match plan {
            Plan::Stage { .. } => "worktree",
            Plan::Unstage { .. } | Plan::Commit { .. } => "staged",
            _ => {
                return Ok((
                    details.preview_id.clone(),
                    serde_json::to_value(details)?,
                    patches,
                ));
            }
        };
        let mut remaining = 2 * 1024 * 1024_usize;
        for change in &details.changes {
            let page = Query::Diff {
                path: change.path.clone(),
                scope: scope.into(),
                revision,
            }
            .load(self.wire, self.token, &self.target.workspace_id)
            .await?;
            let Page::Diff(diff) = &page else {
                return Err(Error::Protocol);
            };
            remaining = remaining
                .checked_sub(diff.patch.as_ref().map_or(0, String::len))
                .ok_or(Error::Status(413))?;
            patches.push(page);
        }
        Ok((
            details.preview_id.clone(),
            serde_json::to_value(details)?,
            patches,
        ))
    }

    pub async fn preview(&self, draft: Draft) -> Result<Review, Error> {
        if !super::key(&draft.request_id) || !draft.plan.valid() {
            return Err(Error::ScriptUsage);
        }
        let overlap = self.access().await?;
        let (preview_id, details, patches) = if let Some(rev) = draft.plan.revision() {
            self.details(&draft.plan, rev).await?
        } else {
            let trees = self.trees().await?;
            let warning = match &draft.plan {
                Plan::WorktreeCreate { branch, .. }
                    if !trees.items.iter().any(|t| &t.branch == branch) =>
                {
                    "Create a managed sibling yiwo-* from the exact local branch tip.".to_owned()
                }
                Plan::WorktreeRename {
                    branch,
                    new_branch,
                    expected_oid,
                    workspace_id,
                } if trees.items.iter().any(|t| {
                    &t.workspace_id == workspace_id
                        && &t.branch == branch
                        && &t.expected_oid == expected_oid
                }) =>
                {
                    format!(
                        "Rename {branch} to {new_branch} in yiwo-{workspace_id} at {expected_oid}. Only clean, unused trees with a new local branch are eligible. The directory and commit stay unchanged."
                    )
                }
                Plan::WorktreeRemove {
                    branch,
                    expected_oid,
                    workspace_id,
                } if trees.items.iter().any(|t| {
                    &t.workspace_id == workspace_id
                        && &t.branch == branch
                        && &t.expected_oid == expected_oid
                }) =>
                {
                    format!(
                        "Remove yiwo-{workspace_id}. Dirty or occupied trees are refused. Source and Git metadata remain under retired-yiwo-{workspace_id} in private storage and still consume space."
                    )
                }
                _ => return Err(Error::Conflict),
            };
            (
                unique()?,
                json!({
                    "operation":warning,
                    "risks":["externalWriters"],
                    "recovery":"Moves and registration can be partial. On conflict or uncertainty stop. Protect the repository, original and retained directories and database. Verify identities, branch, contents, registrations and audit results. Never force, clean or replay."
                }),
                vec![],
            )
        };
        if self.access().await? != overlap {
            return Err(Error::Conflict);
        }
        let digest = self.digest(&draft, &preview_id, overlap)?;
        let value = json!({"state":"previewed","projectId":self.target.project_id,"workspaceId":self.target.workspace_id,
            "requestId":draft.request_id,"plan":draft.plan,"previewId":preview_id,"confirmDigest":digest,"writableOverlap":overlap,"details":details,"patches":patches});
        Ok(Review {
            consent: Consent {
                draft,
                preview_id,
                digest,
            },
            value,
        })
    }
}
