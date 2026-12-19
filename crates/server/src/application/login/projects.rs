//! Project metadata operations require live access. Every mutation rechecks
//! administrator authority under the same writer lock as the audit and change.

use super::{Clock, Failure, LoginFlow, PasswordSession, authorization::AuthorizationStore};
use crate::domain::authorization::{ProjectId, Role};

pub(crate) enum Operation {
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
    Workspaces(ProjectId),
}

pub(crate) struct Project {
    pub id: ProjectId,
    pub name: String,
    pub workspace: String,
    pub revision: i64,
}

pub(crate) enum Output {
    Registered(Project),
    Removed,
    Listed(Vec<Project>, Option<ProjectId>),
    Default(String),
}

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("project authentication failed")]
    Login(#[from] Failure),
    #[error("project access denied")]
    Forbidden,
    #[error("invalid registration")]
    Invalid,
    #[error("directory unavailable")]
    Directory(#[source] std::io::Error),
    #[error("project not found")]
    Missing,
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
    async fn project(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output>;
}

impl Operation {
    pub(crate) fn authorize(&self, role: Role) -> ProjectResult<()> {
        if matches!(self, Self::Register { .. } | Self::Remove { .. }) && !role.is_admin() {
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
        if let Operation::Register { name, root, .. } = &op
            && (name.trim().is_empty()
                || name.chars().count() > 128
                || name.chars().any(char::is_control)
                || !valid_root(root))
        {
            return Err(Error::Invalid);
        }
        self.store.project(actor, op, &*self.clock).await
    }
}

fn valid_root(root: &str) -> bool {
    root.len() <= 4096
        && root.split('/').count() <= 64
        && root.split('/').all(|part| {
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(['\\', ':'])
                && !part.chars().any(char::is_control)
        })
}
