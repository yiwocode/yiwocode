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
    // Only trusted, structured observations for the just-completed tool.
    fn file_evidence(&self) -> Vec<(String, crate::domain::changes::Evidence)> {
        Vec::new()
    }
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
    async fn runtime_settings(&mut self) -> ProjectResult<crate::domain::settings::Settings>;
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
    sample: u16,
    claim: MockClaim,
    stream: Box<dyn Output>,
    receiver: MockReceiver,
}

/// Deterministic Mock progress burst. Keep one latest value per running
/// claim, never text. Rebuild after each tick, removing finished sources.
#[derive(Default)]
pub(crate) struct Samples(Vec<(String, u16)>);

impl Samples {
    pub(super) fn current(&self, command: &str) -> Option<u16> {
        self.0.iter().find(|(id, _)| id == command).map(|(_, n)| *n)
    }

    fn publish(&mut self, command: &str, n: u16) {
        if let Some((_, latest)) = self.0.iter_mut().find(|(id, _)| id == command)
            && n > *latest
            && n <= 1024
        {
            *latest = n;
        }
    }

    fn burst(&mut self, job: &mut Active) {
        self.0.push((job.claim.command.clone(), job.sample));
        // Each observation replaces its predecessor before subscriber wake.
        let end = (job.sample + 32).min(1024);
        for n in job.sample + 1..=end {
            self.publish(&job.claim.command, n);
        }
        job.sample = end;
    }
}

#[cfg(test)]
#[test]
fn display_samples_ignore_retired_commands_and_late_producers() {
    let mut samples = Samples(vec![("before".into(), 0)]);
    for n in 1..=32 {
        samples.publish("before", n)
    }
    assert_eq!(samples.current("before"), Some(32));
    samples.0.clear();
    samples.0.push(("after".into(), 0));
    samples.publish("after", 31);
    samples.publish("before", 1024);
    samples.publish("after", 30);
    assert_eq!(samples.current("before"), None);
    assert_eq!(samples.current("after"), Some(31));
    assert_eq!(samples.0.len(), 1);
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
        self.samples.0.clear();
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
                self.samples.burst(&mut job);
                pool.running.push_back(job);
            }
        }
        let limits = self.limits.resolve(&self.store.runtime_settings().await?);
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
            sample: 0,
            claim,
            stream: open(&mut receiver).ok_or(Failure::InvalidState)?,
            receiver,
        });
        Ok(true)
    }
}
