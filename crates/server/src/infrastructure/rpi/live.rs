//! One supervised RPi process per authorized open or dispatch. The caller
//! owns the durable attempt and must reconcile uncertain delivery.
#[cfg(target_os = "linux")]
mod gate;
pub(crate) mod offers;
mod process;
mod session;
#[cfg(test)]
mod tests;

use super::{MAX_FRAME, Phase, Rpi, RpiError, StreamEvent, Value};
use crate::infrastructure::{coding::Event, data, supervisor};
#[cfg(target_os = "linux")]
pub(crate) use process::available;
pub(crate) use process::probe;
pub(crate) use session::Exchange;
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::timeout,
};
use zeroize::Zeroizing;

pub(super) fn message_digest(message: &Value) -> Option<String> {
    session::digest(std::slice::from_ref(message))
}

type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("RPi not found")]
    Missing,
    #[error("unsupported RPi version")]
    Unsupported,
    #[error("RPi has no available models")]
    MissingModel,
    #[error("RPi operation failed")]
    Protocol(#[from] RpiError),
    #[error("RPi transport or file operation failed")]
    Io(#[from] io::Error),
    #[error("RPi deadline exceeded")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("RPi process failed")]
    Process(#[from] supervisor::Error),
    #[error("RPi session directory is not private")]
    Directory(#[from] data::DirectoryError),
    #[error("RPi host inspection failed")]
    Worker(#[from] tokio::task::JoinError),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) struct Live {
    #[cfg(target_os = "linux")]
    tools: Option<gate::Gate>,
    pub(crate) history: Option<String>,
    seal: bool,
    verifying: bool,
    prior: Option<String>,
    entries: usize,
    prompt: Zeroizing<String>,
    rpc: Rpi,
    read: BufReader<Box<dyn AsyncRead + Send + Sync + Unpin>>,
    write: Box<dyn AsyncWrite + Send + Sync + Unpin>,
    owner: Option<supervisor::Guard>,
    partial: Zeroizing<Vec<u8>>,
    remaining: usize,
    native: String,
    file: PathBuf,
    effort: String,
    turn: String,
    thinking: Blocks,
    terminal: Option<Event>,
    outgoing: Zeroizing<Vec<u8>>,
}

impl Live {
    /// The host supplies an authorized workspace, unique private directory,
    /// exact target, and any existing binding with its dispatch history.
    pub(crate) async fn open(
        workspace: &Path,
        sessions: &Path,
        model: &str,
        effort: &str,
        prior: Option<(&str, &[Exchange])>,
        writer: Option<std::fs::File>,
    ) -> Result<Self> {
        timeout(Duration::from_secs(15), async {
            let mut rpc = process::target(model, effort)?;
            if let Some((id, _)) = prior {
                rpc = rpc.resume(id)?;
            }
            let turns = prior.map_or(&[][..], |(_, history)| history);
            #[cfg(target_os = "linux")]
            let mut tools = None;
            let (child, file) = process::launch(
                workspace,
                sessions,
                model,
                effort,
                prior.map(|(id, history)| (id, !history.is_empty())),
                writer,
                #[cfg(target_os = "linux")]
                &mut tools,
            )
            .await?;
            #[cfg(target_os = "linux")]
            {
                rpc.coding = tools.is_some();
            }
            let mut live = Self {
                #[cfg(target_os = "linux")]
                tools,
                history: None,
                seal: rpc.coding || matches!(turns.last(), Some(Exchange::Sealed(_))),
                verifying: false,
                prior: None,
                entries: 0,
                prompt: Zeroizing::default(),
                rpc,
                read: BufReader::new(Box::new(child.output)),
                write: Box::new(child.input.ok_or(RpiError::State)?),
                owner: Some(child.guard),
                partial: Zeroizing::default(),
                remaining: 16 * 1024 * 1024,
                native: String::new(),
                file: PathBuf::new(),
                effort: effort.into(),
                turn: String::new(),
                thinking: Blocks::default(),
                terminal: None,
                outgoing: Zeroizing::default(),
            };
            live.initialize(sessions, file.as_deref(), turns).await?;
            Ok(live)
        })
        .await?
    }

    pub(crate) fn native_id(&self) -> &str {
        &self.native
    }

    pub(crate) fn exited(&self) -> bool {
        self.owner.as_ref().is_some_and(supervisor::Guard::exited)
    }

    async fn initialize(
        &mut self,
        dir: &Path,
        expected: Option<&Path>,
        turns: &[Exchange],
    ) -> Result<()> {
        let probe = self.rpc.probe()?;
        self.send(&probe).await?;
        #[cfg(target_os = "linux")]
        if self.tools.is_some() {
            let startup = self.read_frame().await?;
            if !self.tools.as_ref().is_some_and(|gate| gate.ready(&startup)) {
                return Err(RpiError::Protocol.into());
            }
        }
        let frame = self.read_frame().await?;
        self.rpc.accept(&frame)?;
        let data = &frame["data"];
        self.native = self.rpc.native_id().ok_or(RpiError::Protocol)?.into();
        self.file = PathBuf::from(data["sessionFile"].as_str().ok_or(RpiError::Protocol)?);
        session::check_path(dir, &self.native, &self.file)?;
        if expected.is_some_and(|p| p != self.file)
            || data["thinkingLevel"] != self.effort
            || !data["model"]["input"]
                .as_array()
                .is_some_and(|v| v.iter().any(|s| s == "text"))
        {
            return Err(RpiError::Protocol.into());
        }
        let history = self.rpc.history()?;
        self.send(&history).await?;
        let history = self.read_frame().await?;
        self.rpc.accept(&history)?;
        let messages = history["data"]["messages"]
            .as_array()
            .ok_or(RpiError::Protocol)?;
        if !self.rpc.ready()
            || data["messageCount"] != messages.len()
            || self.rpc.history_count() != Some(messages.len())
            || !self.history_matches(messages, turns)
        {
            return Err(RpiError::Protocol.into());
        }
        #[cfg(target_os = "linux")]
        if matches!(turns.last(), Some(Exchange::Sealed(_)))
            && let Some(gate) = &mut self.tools
        {
            for message in messages {
                gate.catalog(message);
            }
        }
        Ok(())
    }

    pub(crate) fn require_history_seal(&mut self) {
        self.seal = true;
    }

    fn history_matches(&mut self, messages: &[Value], turns: &[Exchange]) -> bool {
        if turns.is_empty() {
            return messages.is_empty();
        }
        self.prior = session::digest(messages);
        self.entries = messages.len();
        if let Some(Exchange::Sealed(digest)) = turns.last() {
            return self.prior.as_ref() == Some(digest);
        }
        let Some((system, history)) = messages.split_first() else {
            return false;
        };
        let (pairs, extra) = history.as_chunks::<2>();
        system["role"] == "system"
            && system["content"] == ""
            && system["sections"]["preamble"] == process::PREAMBLE
            && pairs.len() == turns.len()
            && extra.is_empty()
            && pairs
                .iter()
                .zip(turns)
                .all(|([user, assistant], expected)| {
                    assistant["provider"] == self.rpc.provider
                        && assistant["model"] == self.rpc.model
                        && expected.matches(user, assistant)
                })
    }

    // Never make a prompt available again after a short or cancelled write.
    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        let phase = std::mem::replace(&mut self.rpc.phase, Phase::Closed);
        if phase == Phase::Closed || self.exited() {
            return Err(RpiError::State.into());
        }
        timeout(Duration::from_secs(2), self.write.write_all(bytes)).await??;
        self.rpc.phase = phase;
        Ok(())
    }

    async fn read_frame(&mut self) -> Result<Value> {
        let limit = if self.seal && self.rpc.phase == Phase::History {
            4 * 1024 * 1024
        } else {
            MAX_FRAME
        };
        let budget = limit - self.partial.len();
        (&mut self.read)
            .take(budget as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        self.remaining = self
            .remaining
            .checked_sub(self.partial.len())
            .ok_or(RpiError::Limit)?;
        let bytes = std::mem::take(&mut self.partial);
        let body = bytes.strip_suffix(b"\n").ok_or(RpiError::Protocol)?;
        Ok(yiwocode_protocol::checked_json(body).map_err(RpiError::from)?)
    }

    /// Only after the server's durable attempt. Native RPi has no turn IDs,
    /// so the one-shot process binds its start and abort to the platform turn.
    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        if !self.turn.is_empty() || turn.is_empty() {
            return Err(RpiError::State.into());
        }
        let frame = self.rpc.prompt(text)?;
        self.prompt = Zeroizing::new(text.into());
        self.turn = format!("rpi-{turn}");
        self.send(&frame).await
    }

    /// A late cancellation cannot change an already observed native outcome.
    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<()> {
        if self.turn.is_empty() || self.turn != turn || self.rpc.abort_requested {
            return Err(RpiError::State.into());
        }
        if self.terminal.is_some()
            || matches!(
                self.rpc.phase,
                Phase::TurnEnd | Phase::AgentEnd | Phase::Settle
            )
        {
            return Ok(());
        }
        let frame = self.rpc.interrupt()?;
        self.send(&frame).await?;
        // RPi's abort and its extension UI waiter are independent.
        #[cfg(target_os = "linux")]
        if let Some(gate) = &mut self.tools {
            if !gate.check_batch().await {
                return Err(RpiError::State.into());
            }
            if let Some(cancel) = gate.cancel() {
                self.reply(cancel).await?;
            }
        }
        Ok(())
    }

    pub(crate) fn bind(&mut self, reader: crate::infrastructure::roots::inputs::Workspace) {
        #[cfg(target_os = "linux")]
        if let Some(gate) = &mut self.tools {
            gate.reader = Some(reader);
        }
        #[cfg(not(target_os = "linux"))]
        drop(reader);
    }

    pub(crate) fn inventory(&self) -> (&[String], bool) {
        #[cfg(target_os = "linux")]
        if let Some(gate) = &self.tools {
            return gate.inventory();
        }
        (&[], false)
    }

    pub(crate) fn check_approval(
        &self,
        key: u64,
    ) -> impl Future<Output = bool> + Send + Sync + use<> {
        #[cfg(target_os = "linux")]
        let check = self
            .tools
            .as_ref()
            .filter(|_| !self.exited())
            .map(|gate| gate.check(key));
        async move {
            #[cfg(target_os = "linux")]
            if let Some(check) = check {
                return check.await;
            }
            let _ = key;
            false
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<()> {
        if (allow && !self.check_approval(key).await)
            || (!allow
                && !self
                    .tools
                    .as_ref()
                    .ok_or(RpiError::State)?
                    .check_batch()
                    .await)
        {
            return Err(RpiError::State.into());
        }
        let frame = self
            .tools
            .as_mut()
            .ok_or(RpiError::State)?
            .decision(key, allow)?;
        self.reply(frame).await
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<()> {
        let gate = self.tools.as_mut().ok_or(RpiError::State)?;
        if !gate.check_batch().await {
            return Err(RpiError::State.into());
        }
        let frame = gate.answer(key, value)?;
        self.reply(frame).await
    }

    #[cfg(target_os = "linux")]
    async fn reply(&mut self, value: Value) -> Result<()> {
        let mut line = Zeroizing::new(serde_json::to_vec(&value).map_err(RpiError::from)?);
        line.push(b'\n');
        self.send(&line).await
    }

    /// Retain partial reads and the terminal verification request across
    /// cancelled polls. The dispatch loop owns inactivity and stop deadlines.
    pub(crate) async fn next(&mut self) -> Result<Event> {
        let result = self.advance().await;
        if result.is_err() {
            self.rpc.phase = Phase::Closed;
            // In particular, stop the native process on any retry notice.
            drop(self.owner.take());
        }
        result
    }

    async fn advance(&mut self) -> Result<Event> {
        if self.turn.is_empty() || self.rpc.phase == Phase::Closed {
            return Err(RpiError::State.into());
        }
        // Keep the service responsive even if a peer floods the pipe with
        // hidden thinking updates. The byte budget spans all polls.
        let mut frames = 0;
        while self.remaining > 0 {
            if frames == 32 {
                tokio::task::yield_now().await;
                frames = 0;
            }
            if !self.outgoing.is_empty() {
                #[cfg(target_os = "linux")]
                if let Some(gate) = &mut self.tools {
                    gate.check_cancellation().await?;
                }
                let n = self.write.write(&self.outgoing).await?;
                if n == 0 {
                    return Err(io::Error::from(io::ErrorKind::WriteZero).into());
                }
                self.outgoing.drain(..n);
                continue;
            }
            #[cfg(target_os = "linux")]
            if let Some(tools) = &mut self.tools
                && let Some(event) = tools.poll().await?
            {
                return Ok(event);
            }
            let frame = self.read_frame().await?;
            frames += 1;
            #[cfg(target_os = "linux")]
            if frame["type"] == "extension_ui_request"
                && let Some(gate) = &mut self.tools
            {
                if self.rpc.abort_requested {
                    // A fresh dispatch poll can drop this future at any await.
                    // Persist both the authorization check and the unsent bytes.
                    self.outgoing = gate.defer_cancellation(&frame)?;
                } else {
                    gate.extension(frame)?;
                }
                continue;
            }
            let event = self.rpc.accept(&frame)?;
            #[cfg(target_os = "linux")]
            if let Some(gate) = &mut self.tools {
                gate.observe(&frame)?;
            }
            if let Some(mut terminal) = self.terminal.take() {
                if self.verifying {
                    let messages = frame["data"]["messages"]
                        .as_array()
                        .ok_or(RpiError::Protocol)?;
                    let prefix = messages.get(..self.entries).ok_or(RpiError::Protocol)?;
                    if !self.rpc.ready()
                        || (self.entries != 0 && session::digest(prefix) != self.prior)
                        || !session::verify_new(&messages[self.entries..], &self.prompt, &self.rpc)
                    {
                        return Err(RpiError::Protocol.into());
                    }
                    self.history = Some(session::digest(messages).ok_or(RpiError::Protocol)?);
                    self.rpc.phase = Phase::Closed;
                    return Ok(terminal);
                }
                let data = &frame["data"];
                if !self.rpc.ready()
                    || data["thinkingLevel"] != self.effort
                    || data["sessionFile"].as_str().map(Path::new) != Some(self.file.as_path())
                {
                    return Err(RpiError::Protocol.into());
                }
                if let Event::Completed(totals) = &mut terminal {
                    *totals = self
                        .rpc
                        .take_usage()
                        .and_then(crate::infrastructure::coding::NativeTotals::rpi);
                }
                if self.seal {
                    self.verifying = true;
                    self.outgoing = self.rpc.history()?;
                    self.terminal = Some(terminal);
                    continue;
                }
                self.rpc.phase = Phase::Closed;
                return Ok(terminal);
            }
            // The verified RPC stream has indexed deltas. End content is
            // cumulative and must never be appended a second time.
            if frame["type"] == "message_update"
                && let Some(signal) = self.thinking.observe(&frame)
            {
                return Ok(Event::Thinking(signal));
            }
            let terminal = match event {
                None | Some(StreamEvent::MessageStarted | StreamEvent::MessageCompleted) => {
                    continue;
                }
                Some(StreamEvent::TurnStarted) => return Ok(Event::Started(self.turn.clone())),
                Some(StreamEvent::Text(s)) => return Ok(Event::Text(s)),
                Some(StreamEvent::TurnCompleted) => Event::Completed(None),
                Some(StreamEvent::TurnInterrupted) => Event::Interrupted,
                Some(StreamEvent::TurnFailed) => Event::Failed,
                _ => return Err(RpiError::Protocol.into()),
            };
            #[cfg(target_os = "linux")]
            if self.tools.as_ref().is_some_and(|t| !t.idle()) {
                return Err(RpiError::Protocol.into());
            }
            self.terminal = Some(terminal);
            self.outgoing = self.rpc.probe()?;
        }
        Err(RpiError::Limit.into())
    }
}

// RPi 0.1.11 sends bare indexed starts and deltas. Latch an explicit
// redaction or a conflicting snapshot through the end of that index,
// including across interleaved text and duplicate start records.
#[derive(Default)]
struct Blocks(std::collections::BTreeMap<usize, bool>);

impl Blocks {
    fn observe(&mut self, frame: &Value) -> Option<crate::domain::display::thinking::Signal> {
        use crate::domain::display::thinking::Signal;
        let update = &frame["assistantMessageEvent"];
        let index = usize::try_from(update["contentIndex"].as_u64()?).ok()?;
        if index >= 1024 {
            return None;
        }
        let kind = update["type"].as_str()?;
        if kind == "thinking_end" {
            self.0.remove(&index);
            return Some(Signal::End);
        }
        if !matches!(kind, "thinking_start" | "thinking_delta") {
            return None;
        }
        let snapshots = [frame.get("message"), update.get("partial")];
        let verified = snapshots.iter().any(Option::is_some);
        let visible = frame.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "type" | "usage" | "assistantMessageEvent" | "message"
            )
        }) && update
            .as_object()?
            .keys()
            .all(|key| matches!(key.as_str(), "type" | "contentIndex" | "delta" | "partial"))
            && snapshots.into_iter().flatten().all(|snapshot| {
                let block = &snapshot["content"][index];
                block["type"] == "thinking" && block.get("redacted").is_none_or(|v| v == false)
            });
        if kind == "thinking_start" {
            let prior = self.0.get(&index).copied();
            self.0.insert(index, visible && prior.unwrap_or(true));
            return prior.is_none().then_some(Signal::Start);
        }
        if !visible {
            self.0.insert(index, false);
            return None;
        }
        if !self.0.get(&index).copied().unwrap_or(verified) {
            return None;
        }
        Some(Signal::Delta(update["delta"].as_str()?.into()))
    }
}
