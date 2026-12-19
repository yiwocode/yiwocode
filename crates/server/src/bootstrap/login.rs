//! Assemble a direct server handler under the same exclusive lock as startup.

use crate::application::login::step_up::RecentAuth;
use crate::application::login::{Failure, LoginError, LoginFlow, PasswordSession};
use crate::domain::login::{Action, Binding, Purpose};
use crate::infrastructure::{
    data, database,
    login::{Store, replacement, verify},
};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Server-side password handler for a single private root. Requires a Tokio runtime.
/// This direct entry owns the instance lock. It never binds a network listener.
pub struct PasswordService {
    flow: LoginFlow<Store>,
    _lock: std::fs::File,
}

impl PasswordService {
    /// Validate the root, migrate if needed and acquire exclusive use until close.
    /// A running server or a different owner prevents opening the same root.
    pub async fn open(root: &Path) -> Result<Self, LoginError> {
        let lock = data::lock(root).map_err(|_| LoginError::Unavailable)?;
        let path = database::prepare(root).map_err(|_| LoginError::Unavailable)?;
        let db = database::open(path)
            .await
            .map_err(|_| LoginError::Unavailable)?;
        let clock = || {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| Failure::Clock(Box::new(e)))?
                .as_secs();
            i64::try_from(seconds).map_err(|e| Failure::Clock(Box::new(e)))
        };
        Ok(Self {
            flow: LoginFlow {
                store: Store(db),
                clock: Box::new(clock),
                issuer: Arc::new(()),
            },
            _lock: lock,
        })
    }

    /// Check a password using a trusted peer address and server-established binding.
    /// Cancellation can consume retry budget or a temporary login. Never replay automatically.
    pub async fn login(
        &mut self,
        name: &str,
        password: Zeroizing<String>,
        peer: IpAddr,
        binding: Binding,
    ) -> Result<PasswordSession, LoginError> {
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
            || password.len() > 512
        {
            return Err(LoginError::Denied);
        }
        self.flow
            .login(
                &name.to_ascii_lowercase(),
                peer.to_canonical(),
                binding,
                |encoded| verify(encoded, password),
            )
            .await
            .map_err(LoginError::from)
    }

    /// Prove the current password for one purpose using a trusted device and peer.
    /// Temporary credentials work only inside their original restricted login.
    pub async fn reauthenticate(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        purpose: Purpose,
        password: Zeroizing<String>,
    ) -> Result<RecentAuth, LoginError> {
        if password.len() > 512 {
            return Err(LoginError::Denied);
        }
        self.flow
            .reauthenticate(session, binding, peer.to_canonical(), purpose, |encoded| {
                verify(encoded, password)
            })
            .await
            .map_err(LoginError::from)
    }

    /// Replace the password and invalidate every login for the account.
    /// Start a fresh login on success. Never replay an uncertain submission.
    pub async fn change_password(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        proof: &RecentAuth,
        new_password: Zeroizing<String>,
    ) -> Result<(), LoginError> {
        self.flow
            .change_password(session, binding, proof, new_password, replacement)
            .await
            .map_err(LoginError::from)
    }

    /// Check only the password stage. Device credentials, purpose-bound proofs,
    /// resource authorization and transactional rechecks remain the caller's responsibility.
    pub async fn check(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        action: Action,
    ) -> Result<(), LoginError> {
        self.flow
            .check(session, binding, action)
            .await
            .map_err(LoginError::from)
    }

    /// Close SQLite before releasing the instance lock. Previously returned sessions expire with this service.
    pub async fn close(self) -> Result<(), LoginError> {
        database::close(self.flow.store.0)
            .await
            .map_err(|_| LoginError::Unavailable)
    }
}

#[cfg(test)]
mod tests;
