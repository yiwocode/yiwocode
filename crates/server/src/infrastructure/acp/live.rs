//! One supervised ACP v1 peer per private session. The host never reconnects
//! by name or replays a transcript to replace a lost native session.
mod host;
use super::{Acp, AcpAccess, AcpError, AcpEvent, AcpFeatures, AcpLauncher, Line, MAX_FRAME, Phase};
use crate::domain::native::AcpObservations;
use crate::infrastructure::{
    coding::Event,
    supervisor::{self, Owned},
};
use host::Host;
pub(crate) use host::{inspect_connection, probe};
use std::{io, num::NonZeroU64, path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::Semaphore,
    time::timeout,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Error>;
#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("ACP profile missing")]
    Missing,
    #[error("ACP profile mismatch")]
    Profile,
    #[error("ACP peer unavailable")]
    Unavailable,
    #[error("ACP transport failed")]
    Io(#[from] io::Error),
    #[error("ACP deadline expired")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("ACP protocol failed")]
    Protocol(#[from] AcpError),
    #[error("ACP supervisor failed")]
    Process(#[from] supervisor::Error),
    #[error("ACP worker failed")]
    Worker(#[from] tokio::task::JoinError),
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
const POLICY: AcpFeatures = AcpFeatures {
    history: true,
    embedded: false,
    permission: true,
    cancel: true,
    context: true,
};
fn access<'a>(scope: &'a str, session: Option<&'a str>) -> AcpAccess<'a> {
    AcpAccess {
        scope,
        session,
        control: true,
        features: POLICY,
    }
}
// A peer without session/load may reuse session IDs in every process.
// Keep the real ID on the wire. The single-session connection owns a
// distinct storage key outside the namespace of restorable peer IDs.
fn binding_key(loadable: bool, connection: [u8; 16], session: &str) -> String {
    if loadable {
        session.into()
    } else {
        format!("connection/{:032x}", u128::from_be_bytes(connection))
    }
}

#[test]
fn acp_local_ids_are_scoped_to_one_connection_and_never_reloaded() {
    let id = "sess-2-1";
    let first = binding_key(false, [1; 16], id);
    assert_ne!(first, binding_key(false, [2; 16], id));
    assert!(!crate::domain::native::peer_id(&first));
    assert_eq!(binding_key(true, [1; 16], id), id);
    assert_eq!(binding_key(true, [2; 16], id), id);
}

pub(crate) struct Live {
    connection: [u8; 16],
    host: Host,
    observed: AcpObservations,
    version: Option<String>,
    reservation: supervisor::Reservation,
    rpc: Acp,
    scope: String,
    session: Option<String>,
    binding: Option<String>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    guard: supervisor::Guard,
    partial: Line,
    pending: Option<(Line, usize, bool)>,
    denied: bool,
    turn: String,
    started: bool,
    revision: u16,
    remaining: usize,
}
impl Live {
    pub(crate) async fn prepare(path: &Path, model: &str, revision: i64) -> Result<Self> {
        let live = timeout(Duration::from_secs(6), Self::connect(Some(path))).await??;
        if live.host.model.label() != model || live.host.revision != revision {
            return Err(Error::Profile);
        }
        Ok(live)
    }
    async fn connect(path: Option<&Path>) -> Result<Self> {
        static SLOTS: Semaphore = Semaphore::const_new(16);
        let permit = SLOTS.try_acquire().map_err(|_| Error::Unavailable)?;
        let host = tokio::task::spawn_blocking(Host::read).await??;
        let spec = AcpLauncher {
            program: host.program.to_str().ok_or(Error::Profile)?,
            argv: &[],
            cwd: path
                .unwrap_or(&host.program)
                .to_str()
                .ok_or(Error::Profile)?,
            environment: "host-v1",
        };
        let scope = host.name.clone();
        let grant = access(&scope, None);
        let mut rpc = Acp::new(NonZeroU64::MIN, spec, spec, POLICY, grant)?;
        rpc.expected_model = Some(host.model.clone());
        let init = rpc.initialize(grant)?;
        let reservation = supervisor::Reservation::default();
        let child = Owned::launch_reserved(host.command()?, permit, reservation.clone()).await?;
        let mut connection = [0; 16];
        getrandom::fill(&mut connection).map_err(io::Error::other)?;
        let mut live = Self {
            connection,
            host,
            observed: AcpObservations::default(),
            version: None,
            reservation,
            rpc,
            scope,
            session: None,
            binding: None,
            input: child.input.ok_or(Error::Unavailable)?,
            output: BufReader::new(child.output),
            guard: child.guard,
            partial: Zeroizing::default(),
            pending: None,
            denied: false,
            turn: String::new(),
            started: false,
            revision: 0,
            remaining: 4 * 1024 * 1024,
        };
        live.input.write_all(&init).await?;
        let line = live.line().await?;
        let negotiated = live.rpc.receive(1, access(&live.scope, None), &line)?;
        if !matches!(negotiated, Some(AcpEvent::Negotiated(f))
            if f.cancel && f.context && !f.embedded)
        {
            return Err(Error::Profile);
        }
        let info = &serde_json::from_slice::<serde_json::Value>(&line).map_err(AcpError::from)?["result"]
            ["agentInfo"];
        if info["name"] != live.host.name {
            return Err(Error::Profile);
        }
        live.version = info["version"]
            .as_str()
            .and_then(crate::infrastructure::agent_version::label);
        Ok(live)
    }
    pub(crate) fn exited(&self) -> bool {
        self.guard.exited()
    }
    pub(crate) async fn open(&mut self, reservation: std::sync::Arc<()>) -> Result<()> {
        self.reservation
            .set(reservation)
            .map_err(|_| Error::Profile)?;
        let request = self.rpc.open(access(&self.scope, None))?;
        timeout(Duration::from_secs(2), self.input.write_all(&request)).await??;
        Ok(())
    }
    pub(crate) async fn load(
        &mut self,
        slot: std::sync::Arc<()>,
        session: &str,
        messages: Vec<String>,
    ) -> Result<()> {
        self.reservation.set(slot).map_err(|_| Error::Profile)?;
        let request = self
            .rpc
            .restore(access(&self.scope, Some(session)), messages)?;
        self.session = Some(session.into());
        timeout(Duration::from_secs(2), self.input.write_all(&request)).await??;
        Ok(())
    }
    pub(crate) async fn opened(&mut self) -> Result<String> {
        timeout(Duration::from_secs(15), async {
            let (session, line) = loop {
                let line = self.line().await?;
                match self
                    .rpc
                    .receive(1, access(&self.scope, self.session.as_deref()), &line)?
                {
                    Some(AcpEvent::Ready { session, .. }) => break (session, line),
                    None if self.session.is_some() => continue,
                    _ => return Err(Error::Profile),
                }
            };
            let result = &serde_json::from_slice::<serde_json::Value>(&line)
                .map_err(AcpError::from)?["result"];
            if !self.host.model.accepts(result)
                || !result["_meta"]["piAcp"]["startupInfo"].is_null()
                || !crate::domain::native::peer_id(&session)
            {
                return Err(Error::Profile);
            }
            let key = binding_key(self.rpc.peer_load, self.connection, &session);
            self.session = Some(session);
            self.binding = Some(key.clone());
            Ok(key)
        })
        .await?
    }
    async fn line(&mut self) -> Result<Line> {
        let limit = MAX_FRAME - self.partial.len();
        (&mut self.output)
            .take(limit as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        let line = std::mem::take(&mut self.partial);
        if !line.ends_with(b"\n") {
            return Err(Error::Unavailable);
        }
        self.remaining = self
            .remaining
            .checked_sub(line.len())
            .ok_or(AcpError::Limit)?;
        Ok(line)
    }
    pub(crate) async fn verify_profile(revision: i64) -> Result<()> {
        if tokio::task::spawn_blocking(Host::read).await??.revision != revision {
            return Err(Error::Profile);
        }
        Ok(())
    }

    pub(crate) fn revision(&self) -> i64 {
        self.host.revision
    }

    pub(crate) fn matches(&self, session: &str, path: &Path, model: &str) -> bool {
        self.binding.as_deref() == Some(session)
            && self.rpc.phase != Phase::Closed
            && self.session == self.rpc.session
            && path == Path::new(&self.rpc.cwd)
            && model == self.host.model.label()
            && !self.guard.exited()
    }
    pub(crate) fn observations(&self) -> AcpObservations {
        AcpObservations {
            tools: self.rpc.tools.observed(),
            ..self.observed
        }
    }
    pub(crate) fn denied(&self) -> bool {
        self.denied
    }
    pub(crate) fn settled(&self) -> bool {
        self.rpc.settled() && !self.guard.exited()
    }
    pub(crate) fn reading(
        &self,
    ) -> (
        u16,
        Option<crate::domain::display::context::ContextUpdate<'static>>,
    ) {
        (
            self.revision,
            self.rpc
                .context_update(access(&self.scope, self.session.as_deref()))
                .ok(),
        )
    }
    // Never attribute startup notifications or buffered text between prompts
    // to the next dispatch. A stray reply invalidates the resident peer.
    pub(crate) fn drain_idle(&mut self) -> Result<()> {
        use futures_util::FutureExt;
        if self.rpc.settled() {
            self.rpc.phase = Phase::Ready;
            self.rpc.remaining = super::MAX_TEXT;
        }
        while let Some(line) = self.line().now_or_never() {
            let grant = access(&self.scope, self.session.as_deref());
            if self.rpc.receive(1, grant, &line?)?.is_some() {
                return Err(Error::Profile);
            }
        }
        if !self.partial.is_empty() || self.guard.exited() {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        if text.trim_start().starts_with(['/', '!']) {
            return Err(Error::Profile);
        }
        let req = self
            .rpc
            .prompt(access(&self.scope, self.session.as_deref()), text, None)?;
        self.turn = format!("acp-{turn}");
        self.started = false;
        self.denied = false;
        self.revision = 0;
        timeout(Duration::from_secs(2), self.input.write_all(&req)).await??;
        Ok(())
    }
    pub(crate) async fn interrupt(&mut self, id: &str) -> Result<()> {
        if id != self.turn || self.pending.is_some() {
            return Err(Error::Profile);
        }
        let req = self
            .rpc
            .cancel(access(&self.scope, self.session.as_deref()))?;
        timeout(Duration::from_secs(2), self.input.write_all(&req)).await??;
        Ok(())
    }
    pub(crate) async fn next(&mut self) -> Result<Event> {
        if !self.started {
            self.started = true;
            return Ok(Event::Started(self.turn.clone()));
        }
        loop {
            // The scheduler polls once. Preserve the offset across cancelled
            // futures so a partial denial is never repeated or spliced.
            if let Some((reply, offset, denial)) = &mut self.pending {
                let n = self.input.write(&reply[*offset..]).await?;
                if n == 0 {
                    return Err(Error::Unavailable);
                }
                *offset += n;
                if *offset == reply.len() {
                    self.denied |= *denial;
                    self.pending = None
                }
                continue;
            }
            let line = self.line().await?;
            let grant = access(&self.scope, self.session.as_deref());
            let before = self.rpc.context;
            let event = self.rpc.receive(1, grant, &line)?;
            if let Some((ordinal, stage)) = self.rpc.tools.event.take() {
                return Ok(Event::Tool {
                    ordinal,
                    stage,
                    text: String::new(),
                });
            }
            if let Some(text) = self.rpc.thought.take() {
                self.observed.thinking |= !text.is_empty();
                return Ok(Event::Thinking(
                    crate::domain::display::thinking::Signal::Delta(text.to_string()),
                ));
            }
            if self.rpc.context != before && self.rpc.phase == Phase::Prompt {
                self.observed.context |= self.rpc.context.is_some();
                self.revision = self
                    .revision
                    .checked_add(1)
                    .filter(|r| *r < 1024)
                    .ok_or(AcpError::Limit)?;
            }
            match event {
                Some(AcpEvent::Text(text)) if !text.is_empty() => return Ok(Event::Text(text)),
                Some(AcpEvent::Permission(ticket)) => {
                    self.pending = Some((self.rpc.reject(grant, &ticket)?, 0, true));
                    return Ok(Event::Thinking(
                        crate::domain::display::thinking::Signal::Transition,
                    ));
                }
                Some(AcpEvent::Reply(reply)) => self.pending = Some((reply, 0, false)),
                Some(AcpEvent::Completed) => return Ok(Event::Completed(None)),
                Some(AcpEvent::Interrupted) => return Ok(Event::Interrupted),
                Some(AcpEvent::Failed) => return Ok(Event::Failed),
                Some(AcpEvent::Ready { .. } | AcpEvent::Negotiated(_)) => {
                    return Err(Error::Profile);
                }
                None | Some(AcpEvent::Text(_)) => (),
            }
            tokio::task::yield_now().await;
        }
    }
}
