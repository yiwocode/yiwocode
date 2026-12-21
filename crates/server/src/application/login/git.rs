//! Closed Git plans. The HTTP adapter supplies data, never a command line.
use super::workspace::GitChange;
use crate::domain::{
    authorization::{ProjectId, WorkspaceId},
    workspace::{branch_name, valid_path},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone)]
pub(crate) enum Action {
    Create { branch: String, start: String },
    Switch(String),
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Commit { paths: Vec<String>, message: String },
}

#[derive(Clone)]
pub(crate) struct Plan {
    pub revision: u64,
    pub action: Action,
}

pub(crate) struct Request {
    pub workspace: WorkspaceId,
    pub key: String,
    pub step: Step,
}

pub(crate) enum Step {
    Preview(Plan),
    Confirm { preview: String, plan: Plan },
    Receipt,
}

pub(crate) struct Observation {
    pub repository: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub target: Option<String>,
    pub index: String,
    pub inventory: [u8; 32],
    pub changes: Vec<GitChange>,
    pub staged: Vec<GitChange>,
    pub commit: Option<Commit>,
    pub publish: Option<Publish>,
}

pub(crate) struct Commit {
    pub id: String,
    pub author: String,
    pub email: String,
    pub tree: String,
}

pub(crate) struct Preview {
    pub id: String,
    pub expires: i64,
    pub workspace: WorkspaceId,
    pub plan: Plan,
    pub observed: Observation,
}

pub(crate) struct Receipt {
    pub commit_id: Option<String>,
    pub key: String,
    pub revision: i64,
    pub state: &'static str,
}

fn safe_paths(paths: &[String]) -> bool {
    (1..=128).contains(&paths.len())
        && paths
            .iter()
            .all(|p| valid_path(p) && !p.split('/').any(|part| part.eq_ignore_ascii_case(".git")))
        && paths.iter().collect::<BTreeSet<_>>().len() == paths.len()
}

pub(crate) fn key(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

impl Request {
    pub(crate) fn valid(&self) -> bool {
        key(&self.key)
            && match &self.step {
                Step::Receipt => true,
                Step::Preview(plan) => plan.valid(),
                Step::Confirm { preview, plan } => {
                    preview.len() == 32
                        && preview
                            .bytes()
                            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
                        && plan.valid()
                }
            }
    }
}

impl Plan {
    fn valid(&self) -> bool {
        if self.revision > 9_007_199_254_740_991 {
            return false;
        }
        match &self.action {
            Action::Create { branch, start } => {
                branch_name(branch) && (start == "HEAD" || branch_name(start))
            }
            Action::Switch(branch) => branch_name(branch),
            Action::Stage(paths) | Action::Unstage(paths) => safe_paths(paths),
            Action::Commit { paths, message } => {
                safe_paths(paths)
                    && !message.trim().is_empty()
                    && message.len() <= 4096
                    && !message
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
            }
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self.action {
            Action::Create { .. } => "branchCreate",
            Action::Switch(_) => "branchSwitch",
            Action::Stage(_) => "stage",
            Action::Unstage(_) => "unstage",
            Action::Commit { .. } => "commit",
        }
    }

    pub(crate) fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(self.revision.to_be_bytes());
        let mut field = |text: &str| {
            hash.update((text.len() as u64).to_be_bytes());
            hash.update(text.as_bytes());
        };
        field(self.kind());
        match &self.action {
            Action::Create { branch, start } => {
                field(branch);
                field(start);
            }
            Action::Switch(branch) => field(branch),
            Action::Stage(paths) | Action::Unstage(paths) => paths.iter().for_each(|p| field(p)),
            Action::Commit { paths, message } => {
                field(message);
                paths.iter().for_each(|p| field(p));
            }
        }
        hash.finalize().into()
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Scope {
    pub actor: String,
    pub device: [u8; 16],
    pub login: Vec<u8>,
    pub server: String,
    pub project: ProjectId,
    pub root: String,
    pub identity: String,
    pub revision: i64,
    pub acl: i64,
}

type Inspect = Box<dyn FnOnce(&dyn Fn() -> bool) -> std::io::Result<Observation> + Send>;

pub(crate) struct Job {
    pub req: Request,
    pub original: Scope,
    pub inspect: Inspect,
}

pub(crate) struct Inspection {
    pub req: Request,
    pub original: Scope,
    pub observed: std::io::Result<Observation>,
}

impl Job {
    pub(crate) async fn run(self) -> super::projects::ProjectResult<Inspection> {
        use tokio::sync::{Semaphore, oneshot};
        static SLOTS: Semaphore = Semaphore::const_new(2);
        let permit = SLOTS.try_acquire().map_err(|_| super::Failure::Busy)?;
        let (signal, _owner) = oneshot::channel::<()>();
        let Self {
            req,
            original,
            inspect,
        } = self;
        let observed = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            inspect(&|| signal.is_closed())
        })
        .await
        .map_err(|e| super::Failure::Storage(Box::new(e)))?;
        Ok(Inspection {
            req,
            original,
            observed,
        })
    }
}

/// Publication is handed to an already running worker after the attempt is
/// durable. No queued worker may start an old authorization later.
pub(crate) type Publish = Box<dyn FnOnce(&[u8], &dyn Fn() -> bool) -> std::io::Result<bool> + Send>;

pub(crate) struct Gate {
    pub original: std::sync::Arc<Scope>,
    pub workspace: WorkspaceId,
    pub preview: String,
    pub allow: std::sync::mpsc::SyncSender<()>,
}

pub(crate) struct Running {
    pub gates: tokio::sync::mpsc::Receiver<Gate>,
    pub attempt: Vec<u8>,
    pub commit_id: Option<String>,
    pub request: Request,
    pub worker: tokio::task::JoinHandle<std::io::Result<bool>>,
}

pub(crate) struct Finished {
    pub attempt: Vec<u8>,
    pub commit_id: Option<String>,
    pub request: Request,
    pub result: std::io::Result<bool>,
}

impl Running {
    pub(crate) async fn finish(self) -> super::projects::ProjectResult<Finished> {
        let result = self
            .worker
            .await
            .map_err(|e| super::Failure::Storage(Box::new(e)))?;
        Ok(Finished {
            attempt: self.attempt,
            commit_id: self.commit_id,
            request: self.request,
            result,
        })
    }
}
