//! Identity use cases. Keep prompts and hashing outside SQL transactions.
pub(crate) mod login;
pub(crate) mod recovery;
pub(crate) mod stream;

use crate::domain::{IdentityError, Password};
use zeroize::Zeroizing;

type Cause = Box<dyn std::error::Error + Send + Sync>;
pub(crate) type AdminResult<T> = Result<T, AdminError>;

#[derive(thiserror::Error)]
pub(crate) enum AdminError {
    #[error("admin: recovery denied")]
    RecoveryDenied,
    #[error("{0}")]
    Identity(#[from] IdentityError),
    #[error("admin: directory ownership required")]
    Owner(#[source] Cause),
    #[error("admin: interactive terminal required")]
    Terminal,
    #[error("admin: cannot read password")]
    Input(#[source] Cause),
    #[error("admin: credential processing failed")]
    Hash(#[source] Cause),
    #[error("admin: storage operation failed")]
    Storage(#[source] Cause),
    #[error("admin: commit uncertain, verify account before retry")]
    Commit(#[source] Cause),
    #[error("admin: invalid local state")]
    InvalidState,
}

impl std::fmt::Debug for AdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) struct Verifier(pub(crate) Zeroizing<String>);

pub(crate) trait AdminStore {
    /// Verify local ownership and record a denial if already initialized.
    async fn check(&mut self) -> AdminResult<()>;
    /// Recheck ownership and eligibility, then commit user, verifier and audit together.
    async fn create_once(&mut self, verifier: Verifier) -> AdminResult<()>;
}

pub(crate) async fn initialize<F: Future<Output = AdminResult<Password>>>(
    store: &mut impl AdminStore,
    read: impl FnOnce() -> F,
    hash: impl FnOnce(Password) -> AdminResult<Verifier> + Send + 'static,
) -> AdminResult<()> {
    store.check().await?;
    let password = read().await?;
    let verifier = tokio::task::spawn_blocking(move || hash(password))
        .await
        .map_err(|e| AdminError::Hash(Box::new(e)))??;
    store.create_once(verifier).await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Denied;

    impl AdminStore for Denied {
        async fn check(&mut self) -> AdminResult<()> {
            Err(AdminError::Owner(Box::new(std::io::Error::other(
                "private-marker",
            ))))
        }

        async fn create_once(&mut self, _: Verifier) -> AdminResult<()> {
            panic!("owner denial must precede account creation")
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn admin_wrong_owner_cannot_prompt_hash_or_write() {
        let error = initialize(
            &mut Denied,
            || async { panic!("unexpected prompt") },
            |_| panic!("unexpected hash"),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AdminError::Owner(_)));
        assert!(!format!("{error:?}").contains("private-marker"));
    }
}
