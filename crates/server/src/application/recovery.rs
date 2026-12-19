//! Host-only recovery. The caller must hold the local instance lock.

use super::login::{Account, AuthResult, Failure};
use super::{AdminError, AdminResult, Verifier};
use crate::domain::Password;
use zeroize::Zeroizing;

pub(crate) trait RecoveryStore {
    /// Verify ownership and eligibility before asking for a secret.
    async fn recovery_target(&mut self) -> AdminResult<Account>;

    /// Recheck the snapshot and commit the decision with all invalidations.
    /// A missing replacement denotes rejection of the old password.
    async fn finish_recovery(
        &mut self,
        expected: &Account,
        replacement: Option<Verifier>,
    ) -> AdminResult<()>;
}

pub(crate) async fn recover(
    store: &mut impl RecoveryStore,
    read: impl AsyncFnOnce() -> AdminResult<Password>,
    replace: impl AsyncFnOnce(Zeroizing<String>, Password) -> AuthResult<Verifier>,
) -> AdminResult<()> {
    let target = store.recovery_target().await?;
    let password = read().await?;
    let replacement = match replace(target.verifier.clone(), password).await {
        Ok(next) => Some(next),
        Err(Failure::Denied(_)) => None,
        Err(error) => return Err(AdminError::Hash(Box::new(error))),
    };
    store.finish_recovery(&target, replacement).await
}
