//! Device credentials live beyond the password handler that issued them.

use super::{Account, AuthResult, Clock, Failure, LoginFlow, LoginStore, PasswordSession};
use crate::domain::login::{Action, Binding, Denial, Next};
use std::sync::Arc;
use zeroize::Zeroizing;

/// Opaque access credential. Do not log or persist it in plaintext.
pub struct AccessToken(pub(crate) Zeroizing<[u8; 32]>);

/// Single-use refresh credential. Detected reuse within 128 rotations revokes its family.
pub struct RefreshToken(pub(crate) Zeroizing<[u8; 32]>);

/// Credentials for one login. Both deadlines are exclusive Unix seconds.
pub struct DeviceCredentials {
    pub access: AccessToken,
    pub refresh: RefreshToken,
    pub access_until: i64,
    pub refresh_until: i64,
}

pub(crate) struct DeviceLogin {
    pub(crate) account: Account,
    pub(crate) login_id: Vec<u8>,
    pub(crate) generation: [u8; 32],
    pub(crate) issued: i64,
    pub(crate) expires: i64,
}

pub(crate) trait DeviceStore: LoginStore {
    /// Exchange an authenticated login once, with a final policy check under the writer lock.
    async fn issue_credentials(
        &mut self,
        login: &PasswordSession,
        clock: &Clock,
    ) -> AuthResult<DeviceCredentials>;

    /// Read the credential and current identity from one snapshot.
    async fn access(
        &mut self,
        token: &AccessToken,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<DeviceLogin>;

    /// Check a browser renewal without consuming it or granting access.
    async fn renewable(
        &mut self,
        token: &RefreshToken,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<()>;

    /// Consume the current pair or commit family revocation on replay before returning a denial.
    async fn rotate(
        &mut self,
        token: &RefreshToken,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<DeviceCredentials>;
}

impl<S: DeviceStore> LoginFlow<S> {
    pub(crate) async fn issue_credentials(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
    ) -> AuthResult<DeviceCredentials> {
        if login.next() != Next::Authenticated || login.generation.is_some() {
            return Err(Failure::Denied(Denial::Invalid));
        }
        self.check(login, binding, Action::Refresh).await?;
        self.store.issue_credentials(login, &*self.clock).await
    }

    pub(crate) async fn check_access(
        &mut self,
        token: &AccessToken,
        binding: Binding,
    ) -> AuthResult<PasswordSession> {
        let grant = self.store.access(token, binding, &*self.clock).await?;
        Ok(PasswordSession {
            issuer: Arc::clone(&self.issuer),
            binding,
            login_id: grant.login_id,
            generation: Some(grant.generation),
            user: grant.account.id,
            version: grant.account.version,
            policy: grant.account.policy,
            name: grant.account.name,
            issued: grant.issued,
            expires: grant.expires,
            next: Next::Authenticated,
        })
    }

    pub(crate) async fn refresh(
        &mut self,
        token: &RefreshToken,
        binding: Binding,
    ) -> AuthResult<DeviceCredentials> {
        self.store.rotate(token, binding, &*self.clock).await
    }
}
