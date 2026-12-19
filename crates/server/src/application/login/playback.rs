//! Single-slot local coordinator. A connection never owns a turn. Storage
//! failures stop scheduling and leave durable evidence for startup recovery.
use super::{
    Clock, Failure, LoginFlow,
    dispatch::{DispatchStore, MockClaim, MockReceiver},
    projects::{Error, ProjectResult},
};
use crate::{application::stream::StreamEvent, domain::authorization::SessionId};

/// Pure, bounded, synchronous fixture only. No I/O or external dispatch here.
pub(crate) trait Output: Iterator<Item = StreamEvent> {
    fn cancel(&mut self);
}
pub(crate) type Open = fn(&mut MockReceiver) -> Option<Box<dyn Output>>;

pub(crate) trait PlaybackStore: DispatchStore {
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    type Probe;
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    async fn connect_probe(&mut self) -> ProjectResult<Option<Self::Probe>>;
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    async fn poll_probe(&mut self, peer: &mut Self::Probe, clock: &Clock) -> ProjectResult<bool>;
    async fn pending(&mut self) -> ProjectResult<Option<SessionId>>;
    async fn advance(
        &mut self,
        claim: &MockClaim,
        stream: &mut dyn Output,
        clock: &Clock,
    ) -> ProjectResult<bool>;
}

pub(crate) struct Active {
    claim: MockClaim,
    stream: Box<dyn Output>,
}

impl<S: PlaybackStore> LoginFlow<S> {
    pub(crate) async fn tick(
        &mut self,
        active: &mut Option<Active>,
        open: Open,
    ) -> ProjectResult<bool> {
        if let Some(mut job) = active.take() {
            if !self
                .store
                .advance(&job.claim, &mut *job.stream, &*self.clock)
                .await?
            {
                *active = Some(job);
            }
            return Ok(true);
        }
        let Some(id) = self.store.pending().await? else {
            return Ok(false);
        };
        let claim = match self.claim_mock(id).await {
            Err(Error::Forbidden) => return Ok(true),
            other => other?,
        };
        let mut receiver = MockReceiver::default();
        match self.deliver_mock(&claim, &mut receiver).await {
            Err(Error::Forbidden) => return Ok(true),
            other => other?,
        }
        *active = Some(Active {
            claim,
            stream: open(&mut receiver).ok_or(Failure::InvalidState)?,
        });
        Ok(true)
    }
}
