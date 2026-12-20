//! Private sessions are created for the authenticated principal. Reads may
//! outlive execution rights, but never project access or session ownership.

use super::{
    Clock, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult, ProjectStore},
};
use crate::domain::authorization::{SessionId, WorkspaceId};
use crate::domain::profiles::{Launch, Overrides};

pub(crate) struct Create {
    pub workspace: WorkspaceId,
    pub profile: String,
    pub model: Option<String>,
    pub profile_revision: Option<i64>,
    pub overrides: Option<Overrides>,
    pub title: String,
    pub key: String,
}

pub(crate) enum Operation {
    Create(Create),
    Preview(SessionId, Overrides),
    List {
        workspace: Option<WorkspaceId>,
        after: Option<SessionId>,
        limit: u8,
    },
    Detail(SessionId),
    Recovery(SessionId, Option<super::replay::Page>),
}

pub(crate) struct Session {
    pub id: SessionId,
    pub workspace: WorkspaceId,
    pub title: String,
    pub execution: Option<(String, i64, String)>,
    pub revision: i64,
    pub last_seq: i64,
}

pub(crate) enum Output {
    Created(Session),
    Preview(Launch, bool),
    Detail(Session),
    Recovery(Box<super::replay::Recovery>),
    Listed(Vec<Session>, Option<SessionId>),
}

pub(crate) trait SessionStore: ProjectStore {
    async fn sessions(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output>;
}

impl<S: SessionStore> LoginFlow<S> {
    pub(crate) async fn sessions(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
    ) -> ProjectResult<Output> {
        self.require_access(actor, actor.binding)?;
        if let Operation::Create(input) = &op
            && (input.title.trim().is_empty()
                || input.title.chars().count() > 128
                || input.title.chars().any(char::is_control))
        {
            return Err(Error::Invalid);
        }
        self.store.sessions(actor, op, &*self.clock).await
    }
}
