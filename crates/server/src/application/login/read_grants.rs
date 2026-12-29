//! Private session consent. An exact grant consumes the displayed prompt atomically.
use super::{Clock, PasswordSession, commands::Submission, projects::ProjectResult};
use crate::domain::authorization::SessionId;

pub(crate) enum Scope {
    Ask,
    Automatic,
    Action(Submission),
    File(Submission),
    Workspace,
}

pub(crate) struct Change {
    pub binding: String,
    pub revision: i64,
    pub version: i64,
    pub policy: i64,
    pub acl: i64,
    pub project: i64,
    pub scope: Scope,
}

pub(crate) struct Access {
    pub binding: String,
    pub revision: i64,
    pub version: i64,
    pub policy: i64,
    pub acl: i64,
    pub project: i64,
    pub enabled: bool,
    pub actions: bool,
    pub automatic: bool,
    pub action: Option<String>,
    pub optional: Option<String>,
    pub file: Option<String>,
    pub workspace: bool,
    pub pending: Option<String>,
}

pub(crate) trait ReadGrantStore {
    async fn read_grants(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        change: Option<Change>,
        clock: &Clock,
    ) -> ProjectResult<Access>;
}
