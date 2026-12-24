//! A personal inbox independent of device delivery and session replay cursors.
use super::{AuthResult, Clock, LoginFlow, LoginStore, PasswordSession};

pub(crate) enum Operation {
    List { cursor: Option<String>, limit: u8 },
    MarkRead(String),
    ReadThrough(String),
}

pub(crate) struct Target {
    pub session_id: String,
    pub seq: i64,
    pub revision: i64,
}

pub(crate) struct Alert {
    pub id: String,
    pub kind: String,
    pub recorded_at: i64,
    pub read: bool,
    pub target: Option<Target>,
}

pub(crate) enum Outcome {
    Page {
        items: Vec<Alert>,
        next: Option<String>,
    },
    Read(String),
    ReadThrough(String),
    Missing,
}

pub(crate) trait NotificationStore: LoginStore {
    async fn notifications(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> AuthResult<Outcome>;
}

impl<S: NotificationStore> LoginFlow<S> {
    pub(crate) async fn notifications(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
    ) -> AuthResult<Outcome> {
        self.require_access(actor, actor.binding)?;
        self.store.notifications(actor, op, &*self.clock).await
    }
}
