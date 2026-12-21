//! Bounded administrative metadata. Never return credential material.
use super::{
    AuthResult, Clock, LoginFlow, LoginStore, PasswordSession, projects::Scope, step_up::RecentAuth,
};
use crate::domain::authorization::{ProjectId, Role};

pub(crate) struct User {
    pub id: String,
    pub name: String,
    pub disabled: bool,
    pub role: Role,
    pub revision: i64,
}

pub(crate) enum Edit {
    Role(Role),
    Disable,
}

pub(crate) enum Operation {
    List {
        project: Option<ProjectId>,
        after: String,
    },
    Edit {
        target: String,
        key: String,
        revision: i64,
        change: Edit,
        proof: Option<RecentAuth>,
    },
}

pub(crate) enum Output {
    Users(Vec<User>),
    Members {
        revision: i64,
        items: Vec<(String, Scope)>,
    },
    Applied,
    Denied,
    Conflict,
}

pub(crate) trait DirectoryStore: LoginStore {
    async fn directory(
        &mut self,
        actor: &PasswordSession,
        operation: Operation,
        clock: &Clock,
    ) -> AuthResult<Output>;
}

impl<S: DirectoryStore> LoginFlow<S> {
    pub(crate) async fn directory(
        &mut self,
        actor: &PasswordSession,
        operation: Operation,
    ) -> AuthResult<Output> {
        self.require_access(actor, actor.binding)?;
        self.store.directory(actor, operation, &*self.clock).await
    }
}
