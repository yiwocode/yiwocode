//! Project metadata operations require live access. Every mutation rechecks
//! administrator authority under the same writer lock as the audit and change.

use super::{Clock, Failure, LoginFlow, PasswordSession, authorization::AuthorizationStore};
use crate::domain::authorization::{ProjectId, Role, SessionId, WorkspaceId};

use crate::domain::profiles::{Alias, Launch, Managed};

pub(crate) struct SaveProfile {
    pub project: ProjectId,
    pub alias: Alias,
    pub name: String,
    pub launch: Launch,
    pub expected_edit: Option<i64>,
    pub key: String,
}

pub(crate) struct Import {
    pub project: ProjectId,
    pub workspace: WorkspaceId,
    pub selector: String,
    pub key: String,
}

pub(crate) enum TreeAction {
    Create,
    Remove(WorkspaceId),
    Rename(WorkspaceId, String),
}

impl TreeAction {
    pub fn workspace(&self) -> Option<WorkspaceId> {
        match self {
            Self::Create => None,
            Self::Remove(id) | Self::Rename(id, _) => Some(*id),
        }
    }

    pub fn destination(&self) -> Option<&str> {
        match self {
            Self::Rename(_, branch) => Some(branch),
            _ => None,
        }
    }
}

pub(crate) struct Worktree {
    pub project: ProjectId,
    pub branch: String,
    pub oid: String,
    pub action: TreeAction,
    pub key: String,
}

pub(crate) struct RegisteredWorktree {
    pub busy: bool,
    pub workspace: WorkspaceId,
    pub branch: String,
    pub oid: String,
}

pub(crate) enum Operation {
    Onboard(Box<super::onboarding::Request>),
    Observed(Box<super::onboarding::Observation>),
    GitGate(Box<super::git::Gate>),
    Published(Box<super::git::Finished>),
    Inspected(Box<super::git::Inspection>),
    Git(super::git::Request),
    Worktree(Worktree),
    Worktrees(ProjectId),
    Import(Import),
    SaveProfile(SaveProfile),
    Register {
        name: String,
        root: String,
        key: String,
    },
    Remove {
        id: ProjectId,
        revision: i64,
        key: String,
    },
    List {
        after: Option<ProjectId>,
        limit: u8,
    },
    Histories(ProjectId),
    Workspaces(ProjectId),
    GitWriteCheck(ProjectId, String),
    Membership(Change),
    Profiles(ProjectId, Option<(String, String)>),
}

pub(crate) struct Change {
    pub id: ProjectId,
    pub target: String,
    pub scope: Option<Scope>,
    pub revision: i64,
    pub key: String,
}

#[derive(Clone, Copy)]
pub(crate) enum Scope {
    View,
    Execute,
    GitWrite,
    ExecuteAndGitWrite,
}

impl Scope {
    pub(crate) fn decode(scope: &str) -> Option<Self> {
        match scope {
            "view" => Some(Self::View),
            "execute" => Some(Self::Execute),
            "gitWrite" => Some(Self::GitWrite),
            "executeAndGitWrite" => Some(Self::ExecuteAndGitWrite),
            _ => None,
        }
    }

    pub(crate) fn encode(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Execute => "execute",
            Self::GitWrite => "gitWrite",
            Self::ExecuteAndGitWrite => "executeAndGitWrite",
        }
    }
    pub(crate) fn can_execute(self, role: Role) -> bool {
        role != Role::Viewer && matches!(self, Self::Execute | Self::ExecuteAndGitWrite)
    }
    pub(crate) fn can_write_git(self, role: Role) -> bool {
        role != Role::Viewer && matches!(self, Self::GitWrite | Self::ExecuteAndGitWrite)
    }
}

pub(crate) struct Workspace {
    pub id: String,
    pub overlap: bool,
    pub execute: bool,
    pub git_write: bool,
    pub owner: bool,
}

impl Workspace {
    pub(crate) fn catalog(
        &self,
        role: Role,
        fixture: Option<crate::domain::profiles::Fixture>,
    ) -> ProjectResult<crate::domain::profiles::Catalog> {
        Self::allowed_profiles(self.execute, self.owner, role, fixture)
    }

    pub(crate) fn allowed_profiles(
        execute: bool,
        owner: bool,
        role: Role,
        fixture: Option<crate::domain::profiles::Fixture>,
    ) -> ProjectResult<crate::domain::profiles::Catalog> {
        if !execute {
            return Err(Error::Forbidden);
        }
        Ok(crate::domain::profiles::Catalog {
            fixture: fixture.filter(|_| owner && role.is_admin()),
        })
    }
}

pub(crate) struct Project {
    pub id: ProjectId,
    pub name: String,
    pub workspace: String,
    pub acl_revision: i64,
    pub revision: i64,
}

pub(crate) enum Output {
    PlanSetup(Box<super::onboarding::Plan>),
    Setup(Box<super::onboarding::Catalog>),
    GitGranted,
    Publishing(Box<super::git::Running>),
    GitJob(Box<super::git::Job>),
    Preview(Box<super::git::Preview>),
    Receipt(super::git::Receipt),
    Worktree(WorkspaceId),
    Worktrees(Vec<RegisteredWorktree>),
    Imported(SessionId, i64),
    Registered(Project),
    Removed,
    Listed(Vec<Project>, Option<ProjectId>),
    Histories(Vec<crate::domain::history::Metadata>),
    Workspaces {
        root: Option<String>,
        primary: Workspace,
        busy: bool,
        trees: Vec<RegisteredWorktree>,
    },
    WriteCheck(bool),
    Granted(i64),
    Revoked,
    Profiles(crate::domain::profiles::Catalog, Vec<Managed>, bool),
    Managed(Managed, bool),
    Profile(crate::domain::profiles::Profile),
}

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("project authentication failed")]
    Login(#[from] Failure),
    #[error("project access denied")]
    Forbidden,
    #[error("invalid registration")]
    Invalid,
    #[error("worktree state unavailable")]
    Worktree(#[source] std::io::Error),
    #[error("directory unavailable")]
    Directory(#[source] std::io::Error),
    #[error("project not found")]
    Missing,
    #[error("transfer exceeds target capacity")]
    TransferTooLarge,
    #[error("unsupported operation")]
    Unsupported,
    #[error("session already active")]
    Busy,
    #[error("preview expired")]
    Expired,
    #[error("cursor expired")]
    Cursor,
    #[error("project conflict")]
    Conflict,
    #[error("key already used")]
    Key,
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) type ProjectResult<T> = Result<T, Error>;

pub(crate) trait ProjectStore: AuthorizationStore {
    async fn workspace_plan(
        &mut self,
        actor: &PasswordSession,
        workspace: WorkspaceId,
        clock: &Clock,
    ) -> ProjectResult<super::workspace::Plan>;

    async fn project(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output>;
}

impl Operation {
    pub(crate) fn authorize(&self, role: Role) -> ProjectResult<()> {
        if matches!(
            self,
            Self::Register { .. }
                | Self::Remove { .. }
                | Self::Import(_)
                | Self::Histories(_)
                | Self::Membership(_)
                | Self::SaveProfile(_)
        ) && !role.is_admin()
        {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}

impl<S: ProjectStore> LoginFlow<S> {
    pub(crate) async fn project(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
    ) -> ProjectResult<Output> {
        self.require_access(actor, actor.binding)?;
        op.authorize(actor.policy.role)?;
        if let Operation::Git(request) = &op
            && !request.valid()
        {
            return Err(Error::Invalid);
        }
        if let Operation::Worktree(plan) = &op
            && (!crate::domain::workspace::valid_branch(&plan.branch, &plan.oid)
                || plan.action.destination().is_some_and(|name| {
                    !crate::domain::workspace::branch_name(name)
                        || name.eq_ignore_ascii_case(&plan.branch)
                }))
        {
            return Err(Error::Invalid);
        }
        if let Operation::Register { name, root, .. } = &op
            && (name.trim().is_empty()
                || name.chars().count() > 128
                || name.chars().any(char::is_control)
                || !crate::domain::workspace::valid_path(root))
        {
            return Err(Error::Invalid);
        }
        if let Operation::SaveProfile(change) = &op
            && !crate::domain::profiles::valid_name(&change.name)
        {
            return Err(Error::Invalid);
        }
        self.store.project(actor, op, &*self.clock).await
    }
}
