//! Read-only projection of server-generated identity and access decisions.

use super::revocation::DeviceLoginId;
use super::{AuthResult, Clock, LoginFlow, LoginStore, PasswordSession};
use crate::domain::login::Binding;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuditDecision {
    Allowed,
    Restricted,
    Denied,
}

/// Unknown or unverified targets stay absent, including on denied calls.
#[derive(PartialEq, Eq)]
pub enum AuditResource {
    Server {
        created_user_id: Option<String>,
    },
    Account(Option<String>),
    DeviceList(Option<String>),
    DeviceLogin {
        owner_id: Option<String>,
        login_id: Option<DeviceLoginId>,
    },
    Membership {
        project_id: String,
        target_id: String,
        device_id: [u8; 16],
    },
    Audit,
}

/// Exclusive continuation key. Possession does not authorize the next page.
#[derive(Clone, Copy)]
pub struct AuditCursor {
    pub(crate) at: i64,
    pub(crate) event: [u8; 16],
    pub(crate) source: i64,
    pub(crate) query_limit: i64,
}

/// A snapshot for the administrator. Never serialize storage rows or log this projection.
pub struct AuditRecord {
    pub recorded_at: i64,
    pub event_id: [u8; 16],
    pub request_id: [u8; 16],
    pub server_id: String,
    /// Verified actor when known. A rejected credential can name a different account.
    pub actor_id: Option<String>,
    pub binding: Option<Binding>,
    pub action: &'static str,
    pub resource: AuditResource,
    pub decision: AuditDecision,
    pub outcome: &'static str,
    pub reason: &'static str,
    pub cursor: AuditCursor,
}

pub(crate) trait AuditStore: LoginStore {
    /// Recheck effective authority and commit the query event before disclosing results.
    async fn page(
        &mut self,
        actor: &PasswordSession,
        before: Option<AuditCursor>,
        clock: &Clock,
    ) -> AuthResult<Vec<AuditRecord>>;
}

impl<S: AuditStore> LoginFlow<S> {
    pub(crate) async fn audit_records(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        before: Option<AuditCursor>,
    ) -> AuthResult<Vec<AuditRecord>> {
        self.require_access(actor, binding)?;
        self.store.page(actor, before, &*self.clock).await
    }
}
