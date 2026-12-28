//! Password checks and in-process authorization. Never accept a client-claimed login state.

pub(crate) mod accounts;
pub(crate) mod administration;
pub(crate) mod audit;
pub(crate) mod authorization;
pub(crate) mod capabilities;
pub(crate) mod coding;
pub(crate) mod commands;
pub(crate) mod composer;
pub(crate) mod delivery;
pub(crate) mod device;
pub(crate) mod discovery;
pub(crate) mod dispatch;
pub(crate) mod display;
pub(crate) mod follow_up;
pub(crate) mod git;
pub(crate) mod handoff;
pub(crate) mod holds;
pub(crate) mod mfa;
pub(crate) mod native;
pub(crate) mod notifications;
pub(crate) mod onboarding;
pub(crate) mod playback;
pub(crate) mod preflight;
pub(crate) mod projects;
pub(crate) mod read_grants;
pub(crate) mod replay;
pub(crate) mod revocation;
pub(crate) mod rpi;
pub(crate) mod sessions;
pub(crate) mod settings;
pub(crate) mod step_up;
pub(crate) mod workspace;
pub(crate) mod writers;

use crate::domain::login::{Action, Binding, Denial, LoginIntent, Next, Policy, Purpose};
use std::net::IpAddr;
use std::sync::Arc;
use zeroize::Zeroizing;

/// Public failures omit account existence, policy, retry counters and storage details.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LoginError {
    #[error("authentication denied")]
    Denied,
    #[error("authentication unavailable")]
    Unavailable,
}

type Cause = Box<dyn std::error::Error + Send + Sync>;
#[derive(thiserror::Error)]
pub(crate) enum Failure {
    #[error("authentication denied")]
    Denied(Denial),
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    #[error("native test channel unavailable")]
    Probe(#[source] Cause),
    #[error("native operation unavailable")]
    Native(#[source] Cause),
    #[error("login storage failed")]
    Storage(#[source] Cause),
    #[error("login commit uncertain")]
    Commit(#[source] Cause),
    #[error("invalid credential state")]
    InvalidState,
    #[error("administrative request key conflict")]
    KeyConflict,
    #[error("password verification failed")]
    Verification(#[source] Cause),
    #[error("password verification busy")]
    Busy,
    #[error("factor protection failed")]
    Protection(#[source] Cause),
    #[error("proof generation failed")]
    Random(#[source] Cause),
    #[error("login clock unavailable")]
    Clock(#[source] Cause),
}

impl std::fmt::Debug for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl From<Failure> for LoginError {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Denied(_) => Self::Denied,
            _ => Self::Unavailable,
        }
    }
}

pub(crate) type AuthResult<T> = Result<T, Failure>;
pub(crate) type Clock = dyn Fn() -> AuthResult<i64> + Send + Sync;

#[derive(PartialEq, Eq)]
pub(crate) struct Account {
    pub(crate) name: String,
    pub(crate) id: String,
    pub(crate) version: i64,
    pub(crate) policy: Policy,
    pub(crate) verifier: Zeroizing<String>,
}

pub(crate) struct Attempt {
    pub(crate) id: Vec<u8>,
    pub(crate) at: i64,
    pub(crate) account: Option<Account>,
}

pub(crate) trait LoginStore {
    /// Reserve both budgets before doing expensive work, including for an unknown name.
    async fn reserve(
        &mut self,
        name: &str,
        source: IpAddr,
        binding: Binding,
        purpose: Option<Purpose>,
        clock: &Clock,
    ) -> AuthResult<Attempt>;
    /// Recheck the original snapshot, consume temporary eligibility and record the
    /// outcome atomically. Return the effective time and decision only after commit.
    async fn finish(
        &mut self,
        attempt: &Attempt,
        verified: Option<LoginIntent>,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<(Next, i64)>;
    async fn current(&mut self, session: &PasswordSession, clock: &Clock) -> AuthResult<bool>;
}

/// Opaque, non-serializable result bound to one service instance and candidate device.
/// Its next step is informational. Recheck the login gate on each protected operation.
pub struct PasswordSession {
    issuer: Arc<()>,
    pub(crate) binding: Binding,
    pub(crate) login_id: Vec<u8>,
    pub(crate) generation: Option<[u8; 32]>,
    pub(crate) user: String,
    pub(crate) version: i64,
    name: String,
    policy: Policy,
    issued: i64,
    expires: i64,
    next: Next,
}

// A durable login ID can survive reopening the service or rotating tokens.
// Temporary proofs and enrollment challenges must not cross either boundary.
pub(crate) struct SessionScope {
    issuer: Arc<()>,
    generation: Option<[u8; 32]>,
}

impl SessionScope {
    pub(crate) fn matches(&self, session: &PasswordSession) -> bool {
        Arc::ptr_eq(&self.issuer, &session.issuer) && self.generation == session.generation
    }
}

impl PasswordSession {
    pub(crate) fn has_factor(&self) -> bool {
        self.policy.has_factor
    }

    pub(crate) fn account_name(&self) -> &str {
        &self.name
    }

    /// Confirm the account of a verified device before scripted use.
    pub(crate) fn matches_name(&self, expected: &str) -> bool {
        self.name == expected
    }

    pub(crate) fn scope(&self) -> SessionScope {
        SessionScope {
            issuer: Arc::clone(&self.issuer),
            generation: self.generation,
        }
    }

    pub(crate) fn accepts(&self, account: &Account, now: i64) -> bool {
        (self.issued..self.expires).contains(&now)
            && self.user == account.id
            && self.name == account.name
            && self.version == account.version
            && self.policy == account.policy
    }

    /// Return the only required setup step, or completion of authentication.
    pub fn next(&self) -> Next {
        self.next
    }

    /// Exclusive deadline in Unix seconds.
    pub fn expires_at(&self) -> i64 {
        self.expires
    }
}

/// Host capabilities for completing restricted authentication over HTTP.
pub(crate) trait SetupStore:
    administration::DirectoryStore
    + read_grants::ReadGrantStore
    + audit::AuditStore
    + notifications::NotificationStore
    + settings::SettingsStore
    + mfa::FactorStore
    + step_up::StepUpStore
{
    fn factor_support(&self) -> bool;
    fn project_root_configured(&self) -> bool;
    async fn matches_server(&mut self, expected: &str) -> AuthResult<bool>;
    async fn replacement(
        encoded: Zeroizing<String>,
        password: crate::domain::Password,
    ) -> AuthResult<super::Verifier>;
}

pub(crate) struct LoginFlow<S> {
    pub(crate) boot_restart: Option<crate::domain::settings::Value>,
    pub(crate) samples: playback::Samples,
    pub(crate) limits: crate::MockLimits,
    pub(crate) store: S,
    pub(crate) clock: Box<Clock>,
    pub(crate) issuer: Arc<()>,
}

#[derive(Clone, Copy)]
pub(crate) enum LoginSupport {
    PasswordOnly,
    Complete(LoginIntent),
}

impl<S: LoginStore> LoginFlow<S> {
    pub(crate) async fn password(
        &mut self,
        name: &str,
        password: Zeroizing<String>,
        peer: IpAddr,
        binding: Binding,
        support: LoginSupport,
        verify: impl AsyncFnOnce(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
    ) -> AuthResult<PasswordSession> {
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
            || password.len() > 512
        {
            return Err(Failure::Denied(Denial::Invalid));
        }
        self.login_supported(
            &name.to_ascii_lowercase(),
            peer.to_canonical(),
            binding,
            support,
            |encoded| verify(encoded, password),
        )
        .await
    }

    #[cfg(test)]
    pub(crate) async fn login<F: Future<Output = AuthResult<bool>>>(
        &mut self,
        name: &str,
        source: IpAddr,
        binding: Binding,
        verify: impl FnOnce(Option<Zeroizing<String>>) -> F,
    ) -> AuthResult<PasswordSession> {
        self.login_supported(
            name,
            source,
            binding,
            LoginSupport::Complete(LoginIntent::SignIn),
            verify,
        )
        .await
    }

    async fn login_supported<F: Future<Output = AuthResult<bool>>>(
        &mut self,
        name: &str,
        source: IpAddr,
        binding: Binding,
        support: LoginSupport,
        verify: impl FnOnce(Option<Zeroizing<String>>) -> F,
    ) -> AuthResult<PasswordSession> {
        let attempt = self
            .store
            .reserve(name, source, binding, None, &*self.clock)
            .await?;
        // Do not consume a one-use password or create an MFA challenge on a
        // transport that cannot yet complete that flow. Keep the dummy hash,
        // rate limits and denied audit identical to an unknown account.
        let candidate = attempt.account.as_ref().filter(|a| {
            matches!(support, LoginSupport::Complete(_))
                || (a.policy.temporary_until.is_none() && !a.policy.has_factor)
        });
        let verified = verify(candidate.map(|a| a.verifier.clone())).await? && candidate.is_some();
        let intent = match support {
            LoginSupport::PasswordOnly => LoginIntent::SignIn,
            LoginSupport::Complete(intent) => intent,
        };
        let (next, issued) = self
            .store
            .finish(&attempt, verified.then_some(intent), binding, &*self.clock)
            .await?;
        self.session(attempt, next, issued, binding)
    }

    fn session(
        &self,
        attempt: Attempt,
        next: Next,
        issued: i64,
        binding: Binding,
    ) -> AuthResult<PasswordSession> {
        let mut account = attempt.account.ok_or(Failure::InvalidState)?;
        let mut expires = issued
            .checked_add(next.lifetime())
            .ok_or(Failure::InvalidState)?;
        if let Some(until) = account.policy.temporary_until {
            expires = expires.min(until);
            if next == Next::ChangePassword {
                account.policy.consumed_at = Some(issued);
            }
        }
        Ok(PasswordSession {
            issuer: Arc::clone(&self.issuer),
            binding,
            user: account.id,
            name: account.name,
            login_id: attempt.id,
            generation: None,
            version: account.version,
            policy: account.policy,
            issued,
            expires,
            next,
        })
    }

    fn require_access(&self, actor: &PasswordSession, binding: Binding) -> AuthResult<()> {
        if !Arc::ptr_eq(&self.issuer, &actor.issuer)
            || actor.binding != binding
            || actor.next() != Next::Authenticated
            || actor.generation.is_none()
        {
            return Err(Failure::Denied(Denial::Invalid));
        }
        Ok(())
    }

    pub(crate) async fn check(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        action: Action,
    ) -> AuthResult<()> {
        if !Arc::ptr_eq(&self.issuer, &session.issuer)
            || binding != session.binding
            || !session.next.permits(action)
        {
            return Err(Failure::Denied(Denial::Invalid));
        }
        if !self.store.current(session, &*self.clock).await? {
            return Err(Failure::Denied(Denial::Changed));
        }
        Ok(())
    }
}
