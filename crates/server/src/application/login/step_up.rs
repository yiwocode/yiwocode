//! Recheck the password before issuing a proof. The store owns each atomic decision.

use super::mfa::FactorCode;
use super::{Account, Attempt, AuthResult, Clock, Failure, LoginFlow, LoginStore, PasswordSession};
use crate::application::Verifier;
use crate::domain::Password;
use crate::domain::login::{Action, Binding, Denial, Purpose};
use std::net::IpAddr;
use zeroize::Zeroizing;

/// Opaque proof for a single action on the issuing login. Keep it out of logs.
pub struct RecentAuth {
    pub(crate) scope: super::SessionScope,
    pub(crate) secret: Zeroizing<[u8; 32]>,
    pub(crate) expires: i64,
}

impl RecentAuth {
    /// Exclusive deadline in Unix seconds. Revocation may invalidate it sooner.
    pub fn expires_at(&self) -> i64 {
        self.expires
    }
}

pub(crate) trait StepUpStore: LoginStore {
    /// Recheck the reserved credential and session and commit the decision with its audit.
    async fn issue(
        &mut self,
        session: &PasswordSession,
        attempt: &Attempt,
        purpose: Purpose,
        verified: bool,
        factor: Option<&FactorCode>,
        clock: &Clock,
    ) -> AuthResult<RecentAuth>;

    /// Reject invalid proofs before spending the password hashing budget.
    async fn inspect(
        &mut self,
        session: &PasswordSession,
        proof: &RecentAuth,
        clock: &Clock,
    ) -> AuthResult<Account>;

    /// Recheck authorization, consume the proof and revoke old credentials with the audit.
    async fn replace(
        &mut self,
        session: &PasswordSession,
        proof: &RecentAuth,
        expected: &Account,
        replacement: Verifier,
        clock: &Clock,
    ) -> AuthResult<()>;
}

impl<S: StepUpStore> LoginFlow<S> {
    pub(crate) async fn reauthenticate<F: Future<Output = AuthResult<bool>>>(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        source: IpAddr,
        purpose: Purpose,
        factor: Option<FactorCode>,
        verify: impl FnOnce(Option<Zeroizing<String>>) -> F,
    ) -> AuthResult<RecentAuth> {
        self.check(session, binding, purpose.action()).await?;
        if matches!(
            purpose,
            Purpose::Settings | Purpose::Role | Purpose::Disable
        ) && !session.active_admin()
        {
            return Err(Failure::Denied(Denial::Invalid));
        }
        let attempt = self
            .store
            .reserve(&session.name, source, binding, Some(purpose), &*self.clock)
            .await?;
        let verified = verify(attempt.account.as_ref().map(|a| a.verifier.clone())).await?;
        self.store
            .issue(
                session,
                &attempt,
                purpose,
                verified,
                factor.as_ref(),
                &*self.clock,
            )
            .await
    }

    pub(crate) async fn change_password<F: Future<Output = AuthResult<Verifier>>>(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        proof: &RecentAuth,
        new_password: Zeroizing<String>,
        prepare: impl FnOnce(Zeroizing<String>, Password) -> F,
    ) -> AuthResult<()> {
        self.check(session, binding, Action::ChangePassword).await?;
        let password =
            Password::validate(new_password).map_err(|_| Failure::Denied(Denial::Invalid))?;
        let current = self.store.inspect(session, proof, &*self.clock).await?;
        let replacement = prepare(current.verifier.clone(), password).await?;
        self.store
            .replace(session, proof, &current, replacement, &*self.clock)
            .await
    }
}
