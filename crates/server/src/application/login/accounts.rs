//! The temporary password can leave the use case only after the write commits.

use super::authorization::AuthorizationStore;
use super::{AuthResult, Clock, Failure, LoginFlow, PasswordSession};
use crate::application::Verifier;
use crate::domain::authorization::{Grants, Request};
use crate::domain::login::{Binding, Denial};
use zeroize::Zeroizing;

pub use crate::domain::accounts::AccountChange;

/// A single delivery. No clone, debug output, serialization or retrieval API.
pub struct TemporaryPassword {
    pub expires_at: i64,
    value: Zeroizing<String>,
}

impl TemporaryPassword {
    pub fn into_password(self) -> Zeroizing<String> {
        self.value
    }
}

pub struct AccountUpdate {
    pub user_id: String,
    pub temporary: Option<TemporaryPassword>,
}

pub(crate) trait AccountStore: AuthorizationStore {
    async fn generate_password(&self) -> AuthResult<(Zeroizing<String>, Verifier)>;

    /// Serialize current authority, last administrator protection, invalidation and audit.
    async fn apply(
        &mut self,
        actor: &PasswordSession,
        grants: &Grants<'_>,
        change: AccountChange<'_>,
        verifier: Option<Verifier>,
        clock: &Clock,
    ) -> AuthResult<(String, i64)>;
}

impl<S: AccountStore> LoginFlow<S> {
    pub(crate) async fn manage_account(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        grants: &Grants<'_>,
        change: AccountChange<'_>,
    ) -> AuthResult<AccountUpdate> {
        self.require_access(actor, binding)?;
        let input = match change {
            AccountChange::Create { name, .. } => name,
            AccountChange::Reissue(id)
            | AccountChange::SetRole(id, _)
            | AccountChange::Disable(id) => id,
        };
        if input.len() > 256 || input.trim().is_empty() || input.chars().any(char::is_control) {
            return Err(Failure::Denied(Denial::Invalid));
        }
        let issue = matches!(
            change,
            AccountChange::Create { .. } | AccountChange::Reissue(_)
        );
        // Do not reserve a hashing slot for unauthorized callers. The writer
        // checks authority again and records valid-session denials.
        let (password, verifier) =
            if issue && actor.policy.role.permits(Request::Administer, grants) {
                let (server, role) = self.store.authority(actor, &*self.clock).await?;
                if actor.permits(&server, role, Request::Administer, grants) {
                    let (password, verifier) = self.store.generate_password().await?;
                    (Some(password), Some(verifier))
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };
        let (user_id, expires_at) = self
            .store
            .apply(actor, grants, change, verifier, &*self.clock)
            .await?;
        Ok(AccountUpdate {
            user_id,
            temporary: password.map(|value| TemporaryPassword { value, expires_at }),
        })
    }
}
