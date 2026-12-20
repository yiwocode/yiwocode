//! A resumed history probe holds its exact writer until the trusted host
//! confirms shutdown. It cannot encode a prompt or launch a process.
use super::{Result, Rpi};
use crate::{WriterError, WriterLease};
use std::num::NonZeroU64;
use zeroize::Zeroizing;

/// Host-only handle. Losing this handle leaves the history occupied.
/// No client projection or implicit lease release is provided.
pub struct RpiResume {
    rpc: Rpi,
    pub(crate) lease: WriterLease,
}

impl RpiResume {
    pub(crate) fn new(
        lease: WriterLease,
        target: crate::RpiTarget<'_>,
        history: &str,
        nonce: u128,
    ) -> std::result::Result<Self, WriterError> {
        // The transaction already checked every field. On a broken invariant
        // after commit, fence the binding for reconciliation.
        let generation = u64::try_from(lease.generation())
            .ok()
            .and_then(NonZeroU64::new)
            .ok_or(WriterError::Uncertain)?;
        let mut rpc = Rpi::new(generation, target.provider, target.model)
            .and_then(|rpc| rpc.resume(history))
            .map_err(|_| WriterError::Uncertain)?;
        // Independent native keys can have identical lease generations.
        rpc.request_prefix = format!("{nonce:032x}-{generation}");
        Ok(Self { rpc, lease })
    }

    /// Correlate this history's process generation with incoming reads.
    pub fn generation(&self) -> u64 {
        self.rpc.generation.get()
    }

    pub(crate) fn native(&self) -> Option<&str> {
        self.rpc.native_id()
    }

    pub(crate) fn read(&mut self, query: RpiQuery) -> Result<Zeroizing<Vec<u8>>> {
        match query {
            RpiQuery::State => self.rpc.probe(),
            RpiQuery::History => self.rpc.history(),
        }
    }

    /// Feed bytes from this handle's own process only. Any error seals the
    /// probe. No native message content is returned.
    pub fn feed(&mut self, generation: u64, bytes: &[u8]) -> Result<()> {
        self.rpc.feed(generation, bytes).map(|_| ())
    }

    /// Whether the RPC peer has confirmed the selected identity and is idle.
    pub fn ready(&self) -> bool {
        self.rpc.ready()
    }

    /// Count from the last completed history read, if any.
    pub fn history_count(&self) -> Option<usize> {
        self.rpc.history_count()
    }

    /// Consume after confirmed process shutdown. Release through the same
    /// server, or retain the lease for reconciliation when shutdown is unclear.
    pub fn stopped(self) -> WriterLease {
        self.lease
    }
}

/// The only read operations allowed on a resumed history probe.
pub enum RpiQuery {
    /// Verify an idle peer with the exact native ID, provider and model.
    State,
    /// Request message counting after the initial handshake.
    History,
}
