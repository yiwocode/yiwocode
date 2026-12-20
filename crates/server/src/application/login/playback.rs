//! Bounded local coordinator. A connection never owns a turn. Storage
//! failures stop scheduling and leave durable evidence for startup recovery.
use super::{
    Clock, Failure, LoginFlow,
    dispatch::{DispatchStore, MockClaim, MockReceiver},
    projects::{Error, ProjectResult},
};
use crate::{application::stream::StreamEvent, domain::authorization::SessionId};

pub(crate) enum Reply {
    Approval(bool),
    Input(zeroize::Zeroizing<String>),
}

/// Pure, bounded, synchronous fixture only. No I/O or external dispatch here.
pub(crate) trait Output: Iterator<Item = StreamEvent> {
    fn cancel(&mut self);
    fn native_queue(&mut self) -> Option<&mut dyn super::follow_up::NativeQueue> {
        None
    }
    fn interactive(&self) -> bool {
        false
    }
    fn reply(&mut self, _reply: Reply) -> bool {
        false
    }
}
pub(crate) type Open = fn(&mut MockReceiver) -> Option<Box<dyn Output>>;

pub(crate) trait PlaybackStore: DispatchStore {
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    type Probe;
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    async fn connect_probe(&mut self) -> ProjectResult<Option<Self::Probe>>;
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    async fn poll_probe(&mut self, peer: &mut Self::Probe, clock: &Clock) -> ProjectResult<bool>;
    async fn pending(&mut self, after: Option<SessionId>) -> ProjectResult<Option<SessionId>>;
    async fn advance(
        &mut self,
        claim: &MockClaim,
        stream: &mut dyn Output,
        clock: &Clock,
    ) -> ProjectResult<bool>;
}

use std::collections::VecDeque;

struct Active {
    claim: MockClaim,
    stream: Box<dyn Output>,
    receiver: MockReceiver,
}

/// Only in-process Mock receivers can be suspended by dropping them. A
/// native instance would require independent idle and recovery evidence.
#[derive(Default)]
pub(crate) struct Pool {
    running: VecDeque<Active>,
    idle: VecDeque<(SessionId, String, MockReceiver)>,
    previous: Option<SessionId>,
}

impl Pool {
    pub(crate) fn running(&self) -> usize {
        self.running.len()
    }

    pub(crate) fn residents(&self) -> usize {
        self.running() + self.idle.len()
    }

    fn trim(&mut self, limit: usize) {
        while self.residents() > limit && !self.idle.is_empty() {
            self.idle.pop_front();
        }
    }

    // A stable platform session can outlive multiple native contexts.
    // Discard its old receiver even on a return to the same profile.
    fn acquire(&mut self, id: SessionId, binding: &str, limit: usize) -> MockReceiver {
        if let Some(index) = self.idle.iter().position(|(session, ..)| *session == id)
            && let Some((_, previous, receiver)) = self.idle.remove(index)
            && previous == binding
        {
            return receiver;
        }
        self.trim(limit - 1);
        MockReceiver::default()
    }
}

impl<S: PlaybackStore> LoginFlow<S> {
    pub(crate) async fn tick(&mut self, pool: &mut Pool, open: Open) -> ProjectResult<bool> {
        // At most one observation per running turn per tick. Do not release
        // a slot on an interrupt request until the terminal write commits.
        let started = pool.running();
        for _ in 0..started {
            let mut job = pool.running.pop_front().ok_or(Failure::InvalidState)?;
            if self
                .store
                .advance(&job.claim, &mut *job.stream, &*self.clock)
                .await?
            {
                pool.idle
                    .push_back((job.claim.writer.session, job.claim.binding, job.receiver));
            } else {
                pool.running.push_back(job);
            }
        }
        let limits = self.limits;
        pool.trim(usize::from(limits.residents()));
        if pool.running() >= usize::from(limits.capacity()) {
            return Ok(true);
        }
        // One admission per tick bounds write transactions and gives
        // connected clients a chance to cancel other pending work.
        let Some(id) = self.store.pending(pool.previous).await? else {
            return Ok(started > 0);
        };
        let claim = match self.claim_mock(id).await {
            Err(Error::Forbidden) => {
                pool.previous = Some(id);
                return Ok(true);
            }
            Err(Error::Busy) => return Ok(started > 0),
            other => other?,
        };
        pool.previous = Some(id);
        let mut receiver = pool.acquire(id, &claim.binding, usize::from(limits.residents()));
        match self.deliver_mock(&claim, &mut receiver).await {
            Err(Error::Forbidden) => return Ok(true),
            other => other?,
        }
        pool.running.push_back(Active {
            claim,
            stream: open(&mut receiver).ok_or(Failure::InvalidState)?,
            receiver,
        });
        Ok(true)
    }
}
