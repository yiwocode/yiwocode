//! Assemble a direct server handler under the same exclusive lock as startup.

mod display;
use crate::application::login::accounts::{AccountChange, AccountUpdate};
use crate::application::login::audit::{AuditCursor, AuditRecord};
use crate::application::login::device::{AccessToken, DeviceCredentials, RefreshToken};
use crate::application::login::mfa::{Enrollment, FactorCode, RecoveryCodes};
use crate::application::login::revocation::{
    DeviceInvalidation, DeviceLoginId, DeviceOwner, DeviceSummary,
};
use crate::application::login::step_up::RecentAuth;
use crate::application::login::{Failure, LoginError, LoginFlow, LoginSupport, PasswordSession};
use crate::domain::authorization::{Grants, Request};
use crate::domain::login::{Action, Binding, Exposure, LoginIntent, Purpose};
use crate::infrastructure::{
    data, database,
    login::{Protection, Store, replacement, verify},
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

pub(super) fn flow(db: sqlx::SqliteConnection) -> LoginFlow<Store> {
    let clock = || {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| Failure::Clock(Box::new(e)))?
            .as_secs();
        i64::try_from(seconds).map_err(|e| Failure::Clock(Box::new(e)))
    };
    LoginFlow {
        boot_restart: None,
        limits: crate::MockLimits::default(),
        samples: Default::default(),
        store: Store::new(db, None, None, None),
        clock: Box::new(clock),
        issuer: Arc::new(()),
    }
}

impl PasswordService {
    /// Apply new Mock limits without cancelling running or claimed work.
    /// The caller owns any receivers it created through the direct API.
    pub fn set_mock_limits(&mut self, limits: crate::MockLimits) {
        self.flow.limits = limits;
    }

    /// Local Mock coordinator only. A claim cannot start an external provider.
    pub async fn claim_mock(
        &mut self,
        session: crate::authorization::SessionId,
    ) -> Result<crate::MockClaim, crate::WriterError> {
        self.flow.claim_mock(session).await.map_err(Into::into)
    }

    /// Start at most one synchronous in-memory Mock invocation for this claim.
    pub async fn deliver_mock(
        &mut self,
        claim: &crate::MockClaim,
        receiver: &mut crate::MockReceiver,
    ) -> Result<(), crate::WriterError> {
        self.flow
            .deliver_mock(claim, receiver)
            .await
            .map_err(Into::into)
    }

    /// Reserve an existing RPi binding and prepare a read-only RPC handshake.
    /// Supply only trusted current profile and independent login/model facts.
    /// No launch or inference permission is implied. Stop the peer before
    /// releasing the writer. Reconcile persistent occupancy on cancellation
    /// or uncertain commit instead of retrying.
    pub async fn resume_rpi(
        &mut self,
        actor: &PasswordSession,
        session: crate::authorization::SessionId,
        profile: crate::RpiProfile<'_>,
        verified: Option<crate::RpiTarget<'_>>,
        history: &str,
    ) -> Result<crate::RpiResume, crate::WriterError> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| crate::WriterError::Unavailable)?;
        let nonce = u128::from_be_bytes(bytes);
        let lease = self
            .flow
            .claim_rpi(actor, session, profile, verified, history)
            .await?;
        crate::RpiResume::new(lease, profile.target, history, nonce)
    }

    /// Recheck the original platform login, binding, host observation and
    /// lease before encoding a read for this peer only. The host owns the
    /// transport. On denial or ambiguity stop the peer and reconcile.
    pub async fn rpi_read(
        &mut self,
        actor: &PasswordSession,
        job: &mut crate::RpiResume,
        profile: crate::RpiProfile<'_>,
        verified: Option<crate::RpiTarget<'_>>,
        query: crate::RpiQuery,
    ) -> Result<Zeroizing<Vec<u8>>, crate::WriterError> {
        let history = job.native().ok_or(crate::WriterError::Denied)?;
        self.flow
            .verify_rpi(actor, &job.lease, profile, verified, history)
            .await?;
        job.read(query).map_err(|_| crate::WriterError::Conflict)
    }

    /// Reserve the current private session binding for a server-side writer.
    /// This does not grant permission to launch or resume an external process.
    pub async fn claim_writer(
        &mut self,
        actor: &PasswordSession,
        session: crate::authorization::SessionId,
    ) -> Result<crate::WriterLease, crate::WriterError> {
        self.flow.claim(actor, session).await.map_err(Into::into)
    }

    /// Persist a strictly increasing native checkpoint after rechecking access.
    pub async fn advance_writer(
        &mut self,
        actor: &PasswordSession,
        lease: &crate::WriterLease,
        position: i64,
    ) -> Result<(), crate::WriterError> {
        self.flow
            .advance(actor, lease, position)
            .await
            .map_err(Into::into)
    }

    /// Call only after the worker has stopped. Cleanup needs the original handle.
    pub async fn release_writer(
        &mut self,
        lease: &crate::WriterLease,
    ) -> Result<(), crate::WriterError> {
        use crate::application::login::writers::WriterStore;
        self.flow
            .store
            .release_writer(lease)
            .await
            .map_err(Into::into)
    }

    /// Validate the root, migrate if needed and acquire exclusive use until close.
    /// Local deployment only. Enrolled accounts still require their factor.
    /// Use open_with_mfa to supply the key for enrollment or verification.
    pub async fn open(root: &Path) -> Result<Self, LoginError> {
        let lock = data::lock(root).map_err(|_| LoginError::Unavailable)?;
        let path = database::prepare(root).map_err(|_| LoginError::Unavailable)?;
        let db = database::open(path)
            .await
            .map_err(|_| LoginError::Unavailable)?;
        let mut flow = flow(db);
        if flow.recover_mock().await.is_err() {
            database::close(flow.store.0)
                .await
                .map_err(|_| LoginError::Unavailable)?;
            return Err(LoginError::Unavailable);
        }
        Ok(Self { flow, _lock: lock })
    }

    /// Open with a trusted deployment policy and an independent, persistent
    /// 32-byte random key supplied by the host outside the database.
    pub async fn open_with_mfa(
        root: &Path,
        exposure: Exposure,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self, LoginError> {
        let mut service = Self::open(root).await?;
        service.flow.store.1 = Some(Protection { exposure, key });
        Ok(service)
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
        self.flow
            .password(
                name,
                password,
                peer,
                binding,
                LoginSupport::Complete(LoginIntent::SignIn),
                verify,
            )
            .await
            .map_err(LoginError::from)
    }

    /// Exchange a fully authenticated login once. Use check_access for subsequent operations.
    pub async fn issue_credentials(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
    ) -> Result<DeviceCredentials, LoginError> {
        self.flow
            .issue_credentials(login, binding)
            .await
            .map_err(LoginError::from)
    }

    /// Authenticate this device for one operation. Resource authorization is separate.
    pub async fn check_access(
        &mut self,
        token: &AccessToken,
        binding: Binding,
    ) -> Result<PasswordSession, LoginError> {
        self.flow
            .check_access(token, binding)
            .await
            .map_err(LoginError::from)
    }

    /// Evaluate one operation against a trusted server snapshot. Never take grants
    /// from a client. Recheck with fresh facts at delivery and inside each mutation
    /// or dispatch transaction. Shared execution hosts require mutual trust.
    pub async fn authorize(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        request: Request,
        grants: &Grants<'_>,
    ) -> Result<(), LoginError> {
        self.flow
            .authorize(actor, binding, request, grants)
            .await
            .map_err(LoginError::from)
    }

    /// Apply one administrator action using fresh, trusted server grants.
    /// Never replay on a lost response. Check audit before explicitly reissuing.
    pub async fn manage_account(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        grants: &Grants<'_>,
        change: AccountChange<'_>,
    ) -> Result<AccountUpdate, LoginError> {
        self.flow
            .manage_account(actor, binding, grants, change)
            .await
            .map_err(LoginError::from)
    }

    /// Replace both credentials. Serialize calls and log in again on a lost response.
    /// Reusing one of the last 128 consumed tokens invalidates the entire associated login.
    pub async fn refresh(
        &mut self,
        token: &RefreshToken,
        binding: Binding,
    ) -> Result<DeviceCredentials, LoginError> {
        self.flow
            .refresh(token, binding)
            .await
            .map_err(LoginError::from)
    }

    /// Read up to 64 audit events, newest first. Requires a current administrator
    /// access session. Pass the last event's cursor for an older page.
    pub async fn audit_records(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        before: Option<AuditCursor>,
    ) -> Result<Vec<AuditRecord>, LoginError> {
        self.flow
            .audit_records(actor, binding, before)
            .await
            .map_err(LoginError::from)
    }

    /// List up to 64 unrevoked, unexpired logins. Start with None and continue
    /// after the last ID. Each page independently validates the access session.
    pub async fn list_devices(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        owner: DeviceOwner<'_>,
        after: Option<DeviceLoginId>,
    ) -> Result<Vec<DeviceSummary>, LoginError> {
        self.flow
            .list_devices(session, binding, owner, after)
            .await
            .map_err(LoginError::from)
    }

    /// Revoke exactly one listed login, including all rotations. Dispatch the
    /// returned signal to local consumers. Recheck durable state on lost replies.
    pub async fn revoke_device(
        &mut self,
        session: &PasswordSession,
        binding: Binding,
        owner: DeviceOwner<'_>,
        id: DeviceLoginId,
    ) -> Result<DeviceInvalidation, LoginError> {
        self.flow
            .revoke_device(session, binding, owner, id)
            .await
            .map_err(LoginError::from)
    }

    /// Prove the current password for one purpose using a trusted device and peer.
    /// Enrolled accounts must use reauthenticate_with_factor.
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
            .reauthenticate(
                session,
                binding,
                peer.to_canonical(),
                purpose,
                None,
                |encoded| verify(encoded, password),
            )
            .await
            .map_err(LoginError::from)
    }

    /// Reauthenticate an enrolled account. A fresh factor is required in addition to the password.
    pub async fn reauthenticate_with_factor(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        purpose: Purpose,
        password: Zeroizing<String>,
        factor: FactorCode,
    ) -> Result<RecentAuth, LoginError> {
        if password.len() > 512 {
            return Err(LoginError::Denied);
        }
        self.flow
            .reauthenticate(
                login,
                binding,
                peer.to_canonical(),
                purpose,
                Some(factor),
                |encoded| verify(encoded, password),
            )
            .await
            .map_err(LoginError::from)
    }

    /// Start enrollment or replacement. The original factor remains active until confirmation.
    pub async fn enroll(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        proof: &RecentAuth,
    ) -> Result<Enrollment, LoginError> {
        self.flow
            .enroll(login, binding, proof)
            .await
            .map_err(LoginError::from)
    }

    /// Confirm a candidate TOTP. Success invalidates all prior sessions and requires fresh login.
    pub async fn verify_enrollment(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        enrollment: &Enrollment,
        code: Zeroizing<String>,
    ) -> Result<RecoveryCodes, LoginError> {
        self.flow
            .confirm(login, binding, peer.to_canonical(), enrollment, &code)
            .await
            .map_err(LoginError::from)
    }

    /// Finish a password challenge with one new TOTP or one unused recovery code.
    /// Inspect the resulting session for any remaining setup requirement.
    pub async fn verify_login(
        &mut self,
        login: &PasswordSession,
        binding: Binding,
        peer: IpAddr,
        code: FactorCode,
    ) -> Result<PasswordSession, LoginError> {
        self.flow
            .verify_login(login, binding, peer.to_canonical(), code)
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

    /// Check only the current login stage. Device credentials, purpose-bound proofs,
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
