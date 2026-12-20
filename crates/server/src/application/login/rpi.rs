//! Resolve a trusted host selection before reserving a native history.
//! No configuration discovery, account fallback or client-supplied login facts.
use super::{
    Clock, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult},
    writers::WriterLease,
};
use crate::domain::authorization::{ProjectId, SessionId};
use sha2::{Digest, Sha256};

/// Host-verified identity and model. The namespace is a stable alias for
/// the physical configuration, shared by every profile using that store.
/// Use an opaque account alias, never a credential or a raw path.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RpiTarget<'a> {
    pub namespace: &'a str,
    pub account: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
}

/// Current project configuration supplied by the trusted host. The native
/// login observation must come independently from this exact configuration.
#[derive(Clone, Copy)]
pub struct RpiProfile<'a> {
    pub project: ProjectId,
    pub revision: i64,
    pub target: RpiTarget<'a>,
}

fn identifier(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}

impl RpiProfile<'_> {
    /// Stable binding identifier for a preauthorized configuration. This is
    /// not an access token. Invalid or reserved host settings have no key.
    pub fn binding_key(&self) -> Option<String> {
        let target = self.target;
        if !(1..=9_007_199_254_740_991).contains(&self.revision)
            || !target.namespace.strip_prefix("cfg-").is_some_and(|v| {
                !v.is_empty()
                    && v.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
        {
            return None;
        }
        let mut digest = Sha256::new();
        digest.update(b"yiwo/rpi/profile/1");
        digest.update(self.project.encode());
        for field in [
            target.namespace,
            target.account,
            target.provider,
            target.model,
        ] {
            if !identifier(field) {
                return None;
            }
            digest.update([0]);
            digest.update(field.as_bytes());
        }
        use std::fmt::Write;
        let mut key = String::from("rpi-");
        for byte in digest.finalize() {
            write!(&mut key, "{byte:02x}").ok()?;
        }
        Some(key)
    }
}

pub(crate) struct Selection<'a> {
    pub session: SessionId,
    pub profile: RpiProfile<'a>,
    pub key: String,
    pub history: &'a str,
}

pub(crate) trait RpiStore {
    async fn verify_rpi(
        &mut self,
        actor: &PasswordSession,
        selection: Selection<'_>,
        lease: &WriterLease,
        clock: &Clock,
    ) -> ProjectResult<()>;

    async fn reserve_rpi(
        &mut self,
        actor: &PasswordSession,
        selection: Selection<'_>,
        clock: &Clock,
    ) -> ProjectResult<WriterLease>;
}

impl<'a> Selection<'a> {
    fn checked(
        session: SessionId,
        profile: RpiProfile<'a>,
        verified: Option<RpiTarget<'_>>,
        history: &'a str,
    ) -> ProjectResult<Self> {
        if verified != Some(profile.target) || !identifier(history) {
            return Err(Error::Forbidden);
        }
        let key = profile.binding_key().ok_or(Error::Forbidden)?;
        Ok(Self {
            session,
            profile,
            key,
            history,
        })
    }
}

impl<S: RpiStore + super::LoginStore> LoginFlow<S> {
    pub(crate) async fn claim_rpi(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        profile: RpiProfile<'_>,
        verified: Option<RpiTarget<'_>>,
        history: &str,
    ) -> ProjectResult<WriterLease> {
        self.require_access(actor, actor.binding)?;
        let selection = Selection::checked(session, profile, verified, history)?;
        self.store.reserve_rpi(actor, selection, &*self.clock).await
    }

    pub(crate) async fn verify_rpi(
        &mut self,
        actor: &PasswordSession,
        lease: &WriterLease,
        profile: RpiProfile<'_>,
        verified: Option<RpiTarget<'_>>,
        history: &str,
    ) -> ProjectResult<()> {
        self.require_access(actor, actor.binding)?;
        if actor.login_id != lease.login {
            return Err(Error::Forbidden);
        }
        let selection = Selection::checked(lease.session, profile, verified, history)?;
        self.store
            .verify_rpi(actor, selection, lease, &*self.clock)
            .await
    }
}
