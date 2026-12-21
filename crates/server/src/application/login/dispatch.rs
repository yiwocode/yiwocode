//! The coordinator retains exclusive access to the service from final
//! authorization through the first synchronous Mock effect. Never return a
//! reusable delivery permit or enqueue a later, unchecked invocation.

use super::{Clock, LoginFlow, LoginStore, projects::ProjectResult, writers::WriterLease};
use crate::domain::{authorization::SessionId, profiles::Launch};

pub(crate) struct Attempt {
    pub id: String,
    pub binding: String,
    pub operation: String,
    pub state: String,
    pub turn: String,
}

pub type MockClaim = DispatchClaim;

pub struct DispatchClaim {
    pub(crate) disconnected: bool,
    pub(crate) binding: String,
    pub(crate) launch: Launch,
    pub(crate) writer: WriterLease,
    pub(crate) command: String,
}

/// Local deterministic receiver. It cannot launch a process or access files.
#[derive(Default)]
pub struct MockReceiver {
    calls: u64,
    pub(crate) launch: Launch,
    pub(crate) pending: bool,
}

impl MockReceiver {
    pub fn calls(&self) -> u64 {
        self.calls
    }
}

pub(crate) trait DispatchStore: LoginStore {
    async fn recover_mock(
        &mut self,
        clock: &Clock,
    ) -> ProjectResult<Option<crate::domain::settings::Value>>;
    async fn claim_turn(
        &mut self,
        session: SessionId,
        limits: crate::MockLimits,
        clock: &Clock,
    ) -> ProjectResult<DispatchClaim>;
    async fn attempt(&mut self, claim: &DispatchClaim, clock: &Clock) -> ProjectResult<()>;
}

impl<S: DispatchStore> LoginFlow<S> {
    // Bootstrap holds the data-root lock. Call once before serving any request.
    pub(crate) async fn recover_mock(&mut self) -> ProjectResult<()> {
        self.boot_restart = self.store.recover_mock(&*self.clock).await?;
        Ok(())
    }

    pub(crate) async fn claim_mock(&mut self, session: SessionId) -> ProjectResult<MockClaim> {
        self.store
            .claim_turn(session, self.limits, &*self.clock)
            .await
    }
    pub(crate) async fn deliver_mock(
        &mut self,
        claim: &MockClaim,
        receiver: &mut MockReceiver,
    ) -> ProjectResult<()> {
        if receiver.pending {
            return Err(super::projects::Error::Conflict);
        }
        self.store.attempt(claim, &*self.clock).await?;
        receiver.calls = receiver.calls.saturating_add(1);
        receiver.launch = claim.launch;
        receiver.pending = true;
        Ok(())
    }
}
