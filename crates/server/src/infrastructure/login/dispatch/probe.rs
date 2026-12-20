//! Disposable acceptance service. The trusted host supplies an already isolated
//! native RPC channel. No endpoint, login, filesystem or executable comes from a client.
use super::{Clock, DispatchClaim, DispatchStore, Error, Failure, ProjectResult, SessionId, Store};
use crate::{
    application::{
        login::playback::{Output, PlaybackStore},
        stream::StreamEvent,
    },
    domain::profiles::Fixture,
    infrastructure::rpi::Rpi,
};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    num::NonZeroU64,
    os::{fd::AsFd, unix::net::UnixStream},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const SAMPLE: &str = "Count slowly from one to four hundred.";

fn failed(e: impl std::error::Error + Send + Sync + 'static) -> Failure {
    Failure::Probe(Box::new(e))
}

pub(crate) fn validate(body: &[u8]) -> ProjectResult<()> {
    let value: serde_json::Value = serde_json::from_slice(body).map_err(failed)?;
    if value["payload"]["content"] != serde_json::json!([{"type":"text","text":SAMPLE}]) {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Default)]
struct Batch {
    events: VecDeque<StreamEvent>,
    cancel: bool,
}
impl Iterator for Batch {
    type Item = StreamEvent;
    fn next(&mut self) -> Option<Self::Item> {
        self.events.pop_front()
    }
}
impl Output for Batch {
    fn cancel(&mut self) {
        self.cancel = true;
    }
}

struct Job {
    claim: DispatchClaim,
    batch: Batch,
    deadline: Instant,
    aborted: bool,
    terminal: Option<StreamEvent>,
}

pub(crate) struct Host {
    wire: UnixStream,
    rpc: Rpi,
    active: Option<Job>,
    turns: usize,
    expires: Instant,
}

impl Host {
    fn write(&mut self, bytes: &[u8]) -> ProjectResult<()> {
        // A short or ambiguous write ends this generation. Never replay a prompt.
        if self.wire.write(bytes).map_err(failed)? != bytes.len() {
            return Err(Failure::InvalidState.into());
        }
        Ok(())
    }
    // There is no valid unsolicited input between turns, even a partial frame.
    fn require_idle(&mut self) -> ProjectResult<()> {
        if !self.rpc.ready() {
            return Err(Failure::InvalidState.into());
        }
        match self.wire.read(&mut [0u8; 1]) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(failed(e).into()),
            Ok(0) => Err(failed(self.rpc.exited(false)).into()),
            Ok(_) => Err(Failure::InvalidState.into()),
        }
    }

    fn poll(&mut self) -> ProjectResult<Vec<StreamEvent>> {
        let mut bytes = Zeroizing::new([0u8; 8192]);
        match self.wire.read(&mut bytes[..]) {
            Ok(0) => Err(failed(self.rpc.exited(false)).into()),
            Ok(n) => Ok(self.rpc.feed(1, &bytes[..n]).map_err(failed)?),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(Vec::new()),
            Err(e) => Err(failed(e).into()),
        }
    }
    pub(crate) async fn connect(store: &mut Store) -> ProjectResult<Option<Self>> {
        if store.3 != Some(Fixture::Isolated) {
            return Ok(None);
        }
        // A new process must never infer that it owns an existing native history.
        if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM sessions)")
            .fetch_one(&mut store.0)
            .await?
        {
            return Err(Error::Conflict);
        }
        let model = std::env::var("YIWOCODE_TEST_MODEL").map_err(failed)?;
        let rpc = Rpi::new(NonZeroU64::MIN, "openai", &model).map_err(failed)?;
        let wire = UnixStream::from(io::stdin().as_fd().try_clone_to_owned().map_err(failed)?);
        wire.peer_addr().map_err(failed)?;
        wire.set_nonblocking(true).map_err(failed)?;
        let mut host = Self {
            wire,
            rpc,
            active: None,
            turns: 0,
            expires: Instant::now() + Duration::from_secs(300),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        for history in [false, true] {
            let request = if history {
                host.rpc.history()
            } else {
                host.rpc.probe()
            }
            .map_err(failed)?;
            host.write(&request)?;
            while !host.rpc.ready() {
                if Instant::now() > deadline || !host.poll()?.is_empty() {
                    return Err(Failure::InvalidState.into());
                }
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
        }
        if !host.rpc.matches_lab_history(0) {
            return Err(Error::Conflict);
        }
        Ok(Some(host))
    }

    async fn start(&mut self, store: &mut Store, clock: &Clock) -> ProjectResult<bool> {
        self.require_idle()?;
        let job: Option<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT c.session_id,c.canonical FROM commands c
             JOIN bindings b USING(binding_id) JOIN outbox o USING(command_id)
             WHERE b.profile_id='rpi-probe' AND b.namespace='rpi-isolated' AND o.state='queued'
             AND c.operation='turn.start' LIMIT 1",
        )
        .fetch_optional(&mut store.0)
        .await?;
        let Some((id, body)) = job else {
            return Ok(false);
        };
        if self.turns >= 2 || !self.rpc.matches_lab_history(self.turns) {
            return Err(Error::Conflict);
        }
        validate(&Zeroizing::new(body))?;
        let sid = SessionId::decode(&id).ok_or(Failure::InvalidState)?;
        let claim = match store
            .claim_turn(sid, crate::MockLimits::default(), clock)
            .await
        {
            Err(Error::Forbidden) => return Ok(true),
            other => other?,
        };
        // The caller owns the service lock through final grant validation, durable
        // attempt and one nonblocking write. No SQLite transaction spans RPC.
        store.attempt(&claim, clock).await?;
        if Instant::now() >= self.expires {
            return Err(Error::Forbidden);
        }
        self.require_idle()?;
        let data = self.rpc.prompt(SAMPLE).map_err(failed)?;
        self.write(&data)?;
        self.turns += 1;
        self.active = Some(Job {
            claim,
            batch: Batch::default(),
            deadline: Instant::now() + Duration::from_secs(60),
            aborted: false,
            terminal: None,
        });
        Ok(true)
    }

    pub(crate) async fn tick(&mut self, store: &mut Store, clock: &Clock) -> ProjectResult<bool> {
        if Instant::now() >= self.expires {
            return Err(Error::Forbidden);
        }
        let Some(mut job) = self.active.take() else {
            return self.start(store, clock).await;
        };
        if Instant::now() >= job.deadline {
            return Err(Failure::InvalidState.into());
        }
        if job.batch.events.is_empty() {
            for event in self.poll()? {
                if matches!(
                    event,
                    StreamEvent::TurnFailed
                        | StreamEvent::TurnCompleted
                        | StreamEvent::TurnInterrupted
                ) {
                    job.terminal = Some(event);
                    let request = self.rpc.probe().map_err(failed)?;
                    self.write(&request)?;
                } else {
                    job.batch.events.push_back(event);
                }
            }
        }
        // Observe a stable ID and history count before releasing the writer fence.
        if job.terminal.is_some() && self.rpc.ready() {
            match self.rpc.history_count() {
                None => {
                    let request = self.rpc.history().map_err(failed)?;
                    self.write(&request)?;
                }
                Some(_) if self.rpc.matches_lab_history(self.turns) => {
                    job.batch
                        .events
                        .push_back(job.terminal.take().ok_or(Failure::InvalidState)?);
                }
                _ => return Err(Failure::InvalidState.into()),
            }
        }
        let changed = !job.batch.events.is_empty();
        if !store.advance(&job.claim, &mut job.batch, clock).await? {
            if job.batch.cancel
                && !job.aborted
                && job.terminal.is_none()
                && self.rpc.outstanding()
                && self.rpc.can_interrupt()
            {
                let data = self.rpc.interrupt().map_err(failed)?;
                self.write(&data)?;
                job.aborted = true;
            }
            self.active = Some(job);
        }
        Ok(changed)
    }
}
