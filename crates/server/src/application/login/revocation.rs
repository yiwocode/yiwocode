//! Device management requires a current access session, including for administrators.

use super::{AuthResult, Clock, Failure, LoginFlow, LoginStore, PasswordSession};
use crate::domain::login::{Binding, Denial};

/// Select an account by its stable server ID, never by a display name.
#[derive(Clone, Copy)]
pub enum DeviceOwner<'a> {
    Own,
    Account(&'a str),
}

pub use crate::domain::authorization::DeviceLoginId;

/// A credential family in the current account version. Times are Unix seconds.
/// Presence here does not grant access or imply a live network connection.
pub struct DeviceSummary {
    pub id: DeviceLoginId,
    pub binding: Binding,
    pub current: bool,
    pub created_at: i64,
    pub expires_at: i64,
}

/// Service-local notification for consumers of the revoked login. Revalidate
/// on every operation even if no notification was received.
#[must_use]
pub struct DeviceInvalidation {
    id: DeviceLoginId,
    owner: String,
}

impl DeviceInvalidation {
    pub fn invalidates(&self, session: &PasswordSession) -> bool {
        self.id.0 == session.login_id.as_slice() && self.owner == session.user
    }
}

pub(crate) enum Revocation {
    Trusted,
    Remote(String, Option<super::step_up::RecentAuth>),
}

pub(crate) trait ManagementStore: LoginStore {
    /// Recheck the actor and owner scope in the same transaction as the query.
    async fn list(
        &mut self,
        actor: &PasswordSession,
        owner: &str,
        after: Option<DeviceLoginId>,
        clock: &Clock,
    ) -> AuthResult<Vec<DeviceSummary>>;

    /// Recheck the caller, revoke and audit. Success requires a completed commit.
    async fn revoke(
        &mut self,
        actor: &PasswordSession,
        owner: &str,
        id: DeviceLoginId,
        proof: Revocation,
        clock: &Clock,
    ) -> AuthResult<()>;
}

impl<S: ManagementStore> LoginFlow<S> {
    fn subject<'a>(
        &self,
        actor: &'a PasswordSession,
        binding: Binding,
        owner: DeviceOwner<'a>,
    ) -> AuthResult<&'a str> {
        let id = match owner {
            DeviceOwner::Own => &actor.user,
            DeviceOwner::Account(id) => id,
        };
        self.require_access(actor, binding)?;
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            return Err(Failure::Denied(Denial::Invalid));
        }
        Ok(id)
    }

    pub(crate) async fn logout(
        &mut self,
        actor: &PasswordSession,
    ) -> AuthResult<DeviceInvalidation> {
        let id = actor
            .login_id
            .as_slice()
            .try_into()
            .map_err(|_| Failure::InvalidState)?;
        self.revoke_device(actor, actor.binding, DeviceOwner::Own, DeviceLoginId(id))
            .await
    }

    pub(crate) async fn list_devices(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        owner: DeviceOwner<'_>,
        after: Option<DeviceLoginId>,
    ) -> AuthResult<Vec<DeviceSummary>> {
        let owner = self.subject(actor, binding, owner)?;
        self.store.list(actor, owner, after, &*self.clock).await
    }

    pub(crate) async fn revoke_device(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        owner: DeviceOwner<'_>,
        id: DeviceLoginId,
    ) -> AuthResult<DeviceInvalidation> {
        self.revoke_with(actor, binding, owner, id, Revocation::Trusted)
            .await
    }

    pub(crate) async fn revoke_with(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        owner: DeviceOwner<'_>,
        id: DeviceLoginId,
        proof: Revocation,
    ) -> AuthResult<DeviceInvalidation> {
        let owner = self.subject(actor, binding, owner)?;
        self.store
            .revoke(actor, owner, id, proof, &*self.clock)
            .await?;
        Ok(DeviceInvalidation {
            id,
            owner: owner.to_owned(),
        })
    }
}
