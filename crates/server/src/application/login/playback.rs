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
    // Require positive evidence before discarding a resident at rest.
    fn recoverable(&self) -> bool {
        false
    }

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
    async fn pending(
        &mut self,
        after: Option<SessionId>,
    ) -> ProjectResult<Option<(SessionId, String)>>;
    async fn advance(
        &mut self,
        claim: &MockClaim,
        stream: &mut dyn Output,
        clock: &Clock,
    ) -> ProjectResult<bool>;
}

use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[derive(Default, Debug, PartialEq)]
enum Presence {
    #[default]
    Unattached,
    Connected,
    Grace(Instant),
    Interrupting,
}

impl Presence {
    fn observe(&mut self, connected: bool, now: Instant, delay: Option<Duration>) {
        match self {
            Self::Interrupting => (),
            Self::Grace(deadline) if now >= *deadline => *self = Self::Interrupting,
            _ if connected => *self = Self::Connected,
            Self::Connected => {
                *self = match delay {
                    Some(interval) => Self::Grace(now + interval),
                    None => Self::Unattached,
                }
            }
            _ => (),
        }
    }
}

#[test]
fn disconnect_freezes_policy_until_reconnect_and_never_revives_an_expired_turn() {
    let now = Instant::now();
    let delay = Duration::from_secs(10);
    let mut state = Presence::default();
    state.observe(false, now, Some(delay));
    assert_eq!(state, Presence::Unattached);
    state.observe(true, now, None);
    state.observe(false, now, None);
    state.observe(false, now, Some(delay));
    assert_eq!(state, Presence::Unattached);
    state.observe(true, now, None);
    state.observe(false, now, Some(delay));
    state.observe(false, now, None);
    assert_eq!(state, Presence::Grace(now + delay));
    state.observe(true, now, None);
    assert_eq!(state, Presence::Connected);
    state.observe(false, now, Some(delay));
    state.observe(true, now + delay, None);
    state.observe(true, now + delay, None);
    assert_eq!(state, Presence::Interrupting);
}

struct Active {
    presence: Presence,
    controllers: Weak<()>,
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

struct Idle {
    session: SessionId,
    binding: String,
    receiver: MockReceiver,
    since: i64,
    recoverable: bool,
}

/// Only in-process Mock receivers can be suspended by dropping them. A
/// native instance would require independent idle and recovery evidence.
#[derive(Default)]
pub(crate) struct Pool {
    running: VecDeque<Active>,
    idle: VecDeque<Idle>,
    previous: Option<SessionId>,
}

impl Pool {
    // Count a subscription only after an authorized read for this turn.
    // Every new turn starts with a fresh weak reference. A stale cursor
    // awaiting its next authorization check cannot arm a new interrupt.
    pub(crate) fn attach(&mut self, id: SessionId) -> Option<Arc<()>> {
        let job = self
            .running
            .iter_mut()
            .find(|job| job.claim.writer.session == id)?;
        job.presence.observe(true, Instant::now(), None);
        Some(job.controllers.upgrade().unwrap_or_else(|| {
            let token = Arc::new(());
            job.controllers = Arc::downgrade(&token);
            token
        }))
    }

    #[cfg(test)]
    pub(crate) fn connected(&self, id: SessionId) -> bool {
        self.running
            .iter()
            .any(|job| job.claim.writer.session == id && job.controllers.strong_count() > 0)
    }

    pub(crate) fn running(&self) -> usize {
        self.running.len()
    }

    pub(crate) fn residents(&self) -> usize {
        self.running() + self.idle.len()
    }

    fn trim(&mut self, limit: usize) {
        while self.residents() > limit {
            let Some(index) = self.idle.iter().position(|job| job.recoverable) else {
                break;
            };
            self.idle.remove(index);
        }
    }

    fn available(&self, id: SessionId, binding: &str, limit: usize) -> bool {
        let protected = self
            .idle
            .iter()
            .filter(|job| !job.recoverable && !(job.session == id && job.binding == binding))
            .count();
        self.running() + protected < limit
    }

    // Only remove a matching idle receiver after the final authority
    // check succeeds. A rejected attempt leaves its idle age intact.
    fn reserve(&mut self, id: SessionId, binding: &str, limit: usize) -> Option<usize> {
        let index = self
            .idle
            .iter()
            .position(|job| job.session == id && job.binding == binding);
        if index.is_none() {
            self.idle
                .retain(|job| job.session != id || !job.recoverable);
            self.trim(limit - 1);
        }
        index
    }
}

impl<S: PlaybackStore> LoginFlow<S> {
    pub(crate) async fn tick(&mut self, pool: &mut Pool, open: Open) -> ProjectResult<bool> {
        // At most one observation per running turn per tick. Do not release
        // a slot on an interrupt request until the terminal write commits.
        let settings = self.store.runtime_settings().await?;
        let delay = settings.disconnect_grace();
        let started = pool.running();
        self.samples.0.clear();
        for _ in 0..started {
            let mut job = pool.running.pop_front().ok_or(Failure::InvalidState)?;
            job.presence
                .observe(job.controllers.strong_count() > 0, Instant::now(), delay);
            job.claim.disconnected = job.presence == Presence::Interrupting;
            if self
                .store
                .advance(&job.claim, &mut *job.stream, &*self.clock)
                .await?
            {
                pool.idle.push_back(Idle {
                    session: job.claim.writer.session,
                    binding: job.claim.binding,
                    receiver: job.receiver,
                    since: (self.clock)()?,
                    recoverable: job.stream.recoverable(),
                });
            } else {
                self.samples.burst(&mut job);
                pool.running.push_back(job);
            }
        }

        let now = (self.clock)()?;
        pool.idle
            .retain(|job| !job.recoverable || !settings.reclaim_idle(job.since, now));
        let limits = self.limits.resolve(&settings);
        pool.trim(usize::from(limits.residents()));
        if pool.running() >= usize::from(limits.capacity()) {
            return Ok(true);
        }
        // One admission per tick bounds write transactions and gives
        // connected clients a chance to cancel other pending work.
        let Some((id, binding)) = self.store.pending(pool.previous).await? else {
            return Ok(started > 0);
        };
        if !pool.available(id, &binding, usize::from(limits.residents())) {
            pool.previous = Some(id);
            return Ok(started > 0);
        }
        let claim = match self.claim_mock(id).await {
            Err(Error::Forbidden) => {
                pool.previous = Some(id);
                return Ok(true);
            }
            Err(Error::Busy) => return Ok(started > 0),
            other => other?,
        };
        if claim.binding != binding {
            return Err(Failure::InvalidState.into());
        }
        pool.previous = Some(id);
        let index = pool.reserve(id, &claim.binding, usize::from(limits.residents()));
        let mut fresh = MockReceiver::default();
        let candidate = match index {
            Some(i) => &mut pool.idle.get_mut(i).ok_or(Failure::InvalidState)?.receiver,
            None => &mut fresh,
        };
        match self.deliver_mock(&claim, candidate).await {
            Err(Error::Forbidden) => return Ok(true),
            other => other?,
        }
        let mut receiver = match index {
            Some(i) => pool.idle.remove(i).ok_or(Failure::InvalidState)?.receiver,
            None => fresh,
        };
        pool.running.push_back(Active {
            presence: Presence::Unattached,
            controllers: Weak::new(),
            sample: 0,
            claim,
            stream: open(&mut receiver).ok_or(Failure::InvalidState)?,
            receiver,
        });
        Ok(true)
    }
}
