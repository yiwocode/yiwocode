//! A receipt is read only after rechecking the administrator in the same transaction.
use super::{AuthResult, Clock, LoginFlow, LoginStore, PasswordSession, step_up::RecentAuth};
use crate::domain::settings::{Changes, Settings};

pub(crate) struct Save {
    pub revision: i64,
    pub key: String,
    pub changes: Changes,
    pub proof: Option<RecentAuth>,
}

pub(crate) enum Decision {
    Read(Settings),
    Replay { saved: Settings, current: Settings },
    Denied,
    Invalid,
    Conflict,
    KeyConflict,
}

pub(crate) trait SettingsStore: LoginStore {
    async fn settings(
        &mut self,
        actor: &PasswordSession,
        save: Option<Save>,
        clock: &Clock,
    ) -> AuthResult<Decision>;
}

impl<S: SettingsStore> LoginFlow<S> {
    pub(crate) async fn settings(
        &mut self,
        actor: &PasswordSession,
        save: Option<Save>,
    ) -> AuthResult<Decision> {
        self.require_access(actor, actor.binding)?;
        self.store.settings(actor, save, &*self.clock).await
    }
}

impl PasswordSession {
    pub(crate) fn settings_admin(&self) -> bool {
        self.policy.role.is_admin() && self.generation.is_some()
    }
}
