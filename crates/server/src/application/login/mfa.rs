//! Authenticate the candidate login before issuing any business-capable session.

use super::step_up::RecentAuth;
use super::{Attempt, AuthResult, Clock, LoginFlow, LoginStore, PasswordSession};
use crate::domain::login::{Action, Binding, Next};
use std::net::IpAddr;
use zeroize::Zeroizing;

/// A single second factor. Enrollment confirmation only accepts a new TOTP.
pub enum FactorCode {
    Totp(Zeroizing<String>),
    Recovery(Zeroizing<String>),
}

/// Pending enrollment bound to one session. Never log the provisioning URI.
pub struct Enrollment {
    pub(crate) scope: super::SessionScope,
    pub(crate) id: Vec<u8>,
    pub(crate) uri: Zeroizing<String>,
    pub(crate) expires: i64,
}

impl Enrollment {
    /// Reveal the secret once for import by the authenticator.
    pub fn take_uri(&mut self) -> Option<Zeroizing<String>> {
        if self.uri.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.uri))
    }

    /// Exclusive deadline in Unix seconds.
    pub fn expires_at(&self) -> i64 {
        self.expires
    }
}

/// One-time response after verification. Store privately and log in again.
pub struct RecoveryCodes(pub(crate) Vec<Zeroizing<String>>);

impl RecoveryCodes {
    /// Consume the response to obtain the new codes. They cannot be fetched again.
    pub fn into_codes(self) -> Vec<Zeroizing<String>> {
        self.0
    }
}

pub(crate) trait FactorStore: LoginStore {
    /// Verify the active factor and remove it in the same transaction as revocation.
    async fn disable_factor(
        &mut self,
        login: &PasswordSession,
        attempt: &Attempt,
        verified: bool,
        factor: &FactorCode,
        clock: &Clock,
    ) -> AuthResult<()>;

    /// Consume a valid enrollment proof and save the encrypted candidate.
    async fn enroll(
        &mut self,
        login: &PasswordSession,
        proof: &RecentAuth,
        clock: &Clock,
    ) -> AuthResult<Enrollment>;
    /// Verify the pending factor and atomically rotate credentials and recovery codes.
    async fn confirm(
        &mut self,
        login: &PasswordSession,
        attempt: &Attempt,
        enrollment: &Enrollment,
        code: &str,
        clock: &Clock,
    ) -> AuthResult<RecoveryCodes>;
    /// Consume the challenge and factor together before advancing the login.
    async fn complete(
        &mut self,
        login: &PasswordSession,
        attempt: &Attempt,
        code: &FactorCode,
        clock: &Clock,
    ) -> AuthResult<(Next, i64)>;
}

impl<S: FactorStore> LoginFlow<S> {
    pub(crate) async fn disable_factor<F: Future<Output = AuthResult<bool>>>(
        &mut self,
        actor: &PasswordSession,
        source: IpAddr,
        factor: FactorCode,
        verify: impl FnOnce(Option<Zeroizing<String>>) -> F,
    ) -> AuthResult<()> {
        self.require_access(actor, actor.binding)?;
        self.check(actor, actor.binding, Action::ReauthenticateEnrollment)
            .await?;
        let attempt = self
            .store
            .reserve(
                &actor.name,
                source,
                actor.binding,
                Some(crate::Purpose::MfaEnroll),
                &*self.clock,
            )
            .await?;
        let verified = verify(attempt.account.as_ref().map(|a| a.verifier.clone())).await?;
        self.store
            .disable_factor(actor, &attempt, verified, &factor, &*self.clock)
            .await
    }

    pub(crate) async fn enroll(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        proof: &RecentAuth,
    ) -> AuthResult<Enrollment> {
        self.check(login, binding, Action::EnrollMfa).await?;
        self.store.enroll(login, proof, &*self.clock).await
    }

    async fn reserve_code(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        action: Action,
    ) -> AuthResult<Attempt> {
        self.check(login, binding, action).await?;
        self.store
            .reserve(&login.name, peer, binding, None, &*self.clock)
            .await
    }

    pub(crate) async fn confirm(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        enrollment: &Enrollment,
        code: &str,
    ) -> AuthResult<RecoveryCodes> {
        let attempt = self
            .reserve_code(login, binding, peer, Action::VerifyEnrollment)
            .await?;
        self.store
            .confirm(login, &attempt, enrollment, code, &*self.clock)
            .await
    }

    pub(crate) async fn verify_login(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        code: FactorCode,
    ) -> AuthResult<PasswordSession> {
        let attempt = self
            .reserve_code(login, binding, peer, Action::VerifyMfa)
            .await?;
        let (next, issued) = self
            .store
            .complete(login, &attempt, &code, &*self.clock)
            .await?;
        self.session(attempt, next, issued, binding)
    }
}
