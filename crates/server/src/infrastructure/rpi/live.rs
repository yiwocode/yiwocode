//! One supervised RPi process per authorized open or dispatch. The caller
//! owns the durable attempt and must reconcile uncertain delivery.
mod automatic;
pub(crate) mod branch;
#[cfg(target_os = "linux")]
mod gate;
mod maintenance;
pub(crate) mod offers;
mod process;
mod queue;
mod session;
#[cfg(test)]
mod tests;

use super::{MAX_FRAME, Phase, Rpi, RpiError, StreamEvent, Value};
use crate::infrastructure::{
    coding::{Delivery, Event, Input},
    data, supervisor,
};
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
    #[error("RPi export is too large")]
    ExportSize,
    #[error("RPi not found")]
    Missing,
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

pub(crate) use process::resources::list as resources;
use yiwocode_protocol::native::resource::Resource;
pub(crate) enum Source {
    Import(std::fs::File),
    Prompt(Resource),
}

pub(crate) struct Live {
    selected: Option<Resource>,
    #[cfg(target_os = "linux")]
    tools: Option<gate::Gate>,
    pub(crate) history: Option<String>,
    automatic: automatic::State,
    queue: queue::Queue,
    pub(crate) denied: bool,
    sealing: Option<String>,
    stats: Option<(tokio::time::Instant, u64)>,
    window_limit: Option<u64>,
    maintenance: Option<Box<maintenance::Action>>,
    seal: bool,
    verifying: bool,
    prior: Option<String>,
    entries: usize,
    previous: Vec<String>,
    staged: Option<Zeroizing<Vec<u8>>>,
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
    service: i64,
    accepts_images: bool,
    turn: String,
    thinking: Blocks,
    terminal: Option<Event>,
    outgoing: Zeroizing<Vec<u8>>,
}

struct Content {
    text: Zeroizing<String>,
    images: Zeroizing<Vec<String>>,
}

impl Content {
    fn from_delivery(delivery: &Delivery, accepts_images: bool) -> Result<Self> {
        let Delivery::Message(parts) = delivery else {
            return Err(RpiError::State.into());
        };
        let mut text = Zeroizing::new(String::new());
        let mut images = Zeroizing::new(Vec::new());
        for part in parts {
            match part {
                Input::Text(part) => text.push_str(part),
                Input::Png(bytes) if accepts_images => {
                    images.push(data_encoding::BASE64.encode(bytes))
                }
                Input::Png(_) => return Err(RpiError::Model.into()),
            }
        }
        if !crate::infrastructure::coding::valid_prompt(&text) || text.contains('\0') {
            return Err(RpiError::Limit.into());
        }
        Ok(Self { text, images })
    }
}

pub(crate) fn fits(delivery: &Delivery) -> bool {
    if matches!(delivery, Delivery::Compact) {
        return true;
    }
    let Ok(content) = Content::from_delivery(delivery, true) else {
        return false;
    };
    // The first prompt follows the initial state and history reads.
    Rpi::frame("1-3", "prompt", Some(&content.text), &content.images).is_ok()
}

impl Live {
    /// The host supplies an authorized workspace, unique private directory,
    /// exact target, and any existing binding with its dispatch history.
    pub(crate) async fn open(
        workspace: &Path,
        sessions: &Path,
        model: &str,
        effort: &str,
        service: i64,
        prior: Option<(&str, &[Exchange])>,
        source: Option<Source>,
    ) -> Result<Self> {
        timeout(Duration::from_secs(15), async {
            let mut rpc = process::target(model, effort)?;
            if let Some((id, _)) = prior {
                rpc = rpc.resume(id)?;
            }
            let turns = prior.map_or(&[][..], |(_, history)| history);
            #[cfg(target_os = "linux")]
            let mut tools = None;
            let selected = match &source {
                Some(Source::Prompt(entry)) => Some(entry.clone()),
                _ => None,
            };
            let (child, file) = process::launch(
                workspace,
                sessions,
                model,
                effort,
                prior.map(|(id, history)| (id, !history.is_empty())),
                source,
                #[cfg(target_os = "linux")]
                &mut tools,
            )
            .await?;
            #[cfg(target_os = "linux")]
            {
                rpc.coding = tools.is_some();
            }
            let mut live = Self {
                selected,
                #[cfg(target_os = "linux")]
                tools,
                history: None,
                denied: false,
                automatic: Default::default(),
                queue: Default::default(),
                sealing: None,
                stats: None,
                window_limit: None,
                maintenance: None,
                seal: rpc.coding || matches!(turns.last(), Some(Exchange::Sealed(_))),
                verifying: false,
                prior: None,
                entries: 0,
                previous: vec![],
                staged: None,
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
                service,
                accepts_images: false,
                turn: String::new(),
                thinking: Blocks::default(),
                terminal: None,
                outgoing: Zeroizing::default(),
            };
            live.initialize(sessions, file.as_deref(), turns).await?;
            if live.selected.is_some() {
                live.reply(serde_json::json!({"type":"get_commands","id":"selected"}))
                    .await?;
                let reply = live.read_frame().await?;
                live.verify_resource(&reply)?;
            }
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
        self.accepts_images = data["model"]["input"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == "image"));
        self.file = PathBuf::from(data["sessionFile"].as_str().ok_or(RpiError::Protocol)?);
        session::check_path(dir, &self.native, &self.file)?;
        if expected.is_some_and(|p| p != self.file)
            || process::revision(&data["model"]).unwrap_or(1) != self.service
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
            || !self.history_matches(messages, turns).await?
        {
            return Err(RpiError::Protocol.into());
        }
        #[cfg(target_os = "linux")]
        if matches!(turns.last(), Some(Exchange::Sealed(_)))
            && let Some(gate) = &mut self.tools
        {
            for message in messages {
                self.previous
                    .push(message_digest(message).ok_or(RpiError::Protocol)?);
                gate.catalog(message);
            }
        }
        Ok(())
    }

    pub(crate) fn require_history_seal(&mut self) {
        self.seal = true;
    }

    async fn history_matches(&mut self, messages: &[Value], turns: &[Exchange]) -> Result<bool> {
        if turns.is_empty() {
            return Ok(messages.is_empty());
        }
        self.prior = session::digest(messages);
        self.entries = messages.len();
        if let Some(Exchange::Sealed(digest)) = turns.last() {
            // Older turns sealed only the active messages. Branch operations
            // require a new full seal including compacted entries and names.
            if self.prior.as_ref() == Some(digest) {
                return Ok(true);
            }
            self.reply(serde_json::json!({"type":"get_entries","id":"open-entries"}))
                .await?;
            let response = self.read_frame().await?;
            self.initial_entries(&response)?;
            return Ok(branch::seal(
                &response,
                "open-entries",
                self.prior.as_deref().ok_or(RpiError::Protocol)?,
            )? == *digest);
        }
        Ok(self.legacy_matches(messages, turns))
    }

    fn legacy_matches(&self, messages: &[Value], turns: &[Exchange]) -> bool {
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

    pub(crate) fn reading(&self, turn: &str) -> Option<(u16, Vec<crate::domain::display::Item>)> {
        #[cfg(target_os = "linux")]
        let extensions = self.tools.as_ref().and_then(gate::Gate::reading);
        #[cfg(not(target_os = "linux"))]
        let extensions: Option<(u16, Vec<crate::domain::display::Item>)> = None;
        let (mut revision, mut items) = extensions.unwrap_or_default();
        let usage = self.rpc.readings.live(turn, &mut revision);
        if revision == 1024 {
            items.clear();
        } else {
            items.extend(usage);
        }
        (revision > 0).then_some((revision, items))
    }

    async fn read_frame(&mut self) -> Result<Value> {
        #[cfg(target_os = "linux")]
        for _ in 0..128 {
            let mut frame = self.read_wire().await?;
            if !self
                .tools
                .as_mut()
                .is_some_and(|gate| gate.passive(&mut frame))
            {
                return Ok(frame);
            }
        }
        #[cfg(target_os = "linux")]
        return Err(RpiError::Limit.into());
        #[cfg(not(target_os = "linux"))]
        self.read_wire().await
    }

    async fn read_wire(&mut self) -> Result<Value> {
        // agent_end repeats the turn's messages, including tool output.
        // Apply the history allowance only while expecting that summary.
        let summary = self.rpc.coding && self.rpc.phase == Phase::AgentEnd;
        let normal = if self.rpc.images.is_empty() {
            MAX_FRAME
        } else {
            1024 * 1024
        };
        let limit =
            if self.seal && (summary || self.rpc.phase == Phase::History || self.rpc.ready()) {
                4 * 1024 * 1024
            } else {
                normal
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
        let frame = yiwocode_protocol::checked_json(body).map_err(RpiError::from)?;
        if summary && bytes.len() > normal && frame["type"] != "agent_end" {
            return Err(RpiError::Limit.into());
        }
        Ok(frame)
    }

    // Assemble and serialize before the durable attempt. The one-shot
    // receiver cannot change between this check and the authorized write.
    pub(crate) fn stage_prompt(&mut self, delivery: &Delivery) -> Result<()> {
        if self.maintenance.is_some() {
            return Ok(());
        }
        let content = Content::from_delivery(delivery, self.accepts_images && self.rpc.coding)?;
        self.rpc.images = content.images;
        self.prompt = self.resource_prompt(&content.text)?;
        self.staged = Some(self.rpc.prompt(&self.prompt)?);
        Ok(())
    }

    pub(crate) async fn deliver(&mut self, delivery: &Delivery, turn: &str) -> Result<()> {
        if self.maintenance.is_some() {
            return self
                .begin_action(turn, matches!(delivery, Delivery::Compact))
                .await;
        }
        let frame = self.staged.take().ok_or(RpiError::State)?;
        self.turn = format!("rpi-{turn}");
        self.send(&frame).await
    }

    /// Only after the server's durable attempt. Native RPi has no turn IDs,
    /// so the one-shot process binds its start and abort to the platform turn.
    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        if !self.turn.is_empty() || turn.is_empty() {
            return Err(RpiError::State.into());
        }
        self.prompt = self.resource_prompt(text)?;
        let frame = self.rpc.prompt(&self.prompt)?;
        self.turn = format!("rpi-{turn}");
        self.send(&frame).await
    }

    /// A late cancellation cannot change an already observed native outcome.
    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<()> {
        if self.turn.is_empty() || self.turn != turn || self.rpc.abort_requested {
            return Err(RpiError::State.into());
        }
        if self.waiting_retry() {
            let bytes = self.rpc.encode("abort_retry", None)?;
            self.rpc.abort_requested = true;
            self.rpc.retry_abort = true;
            return self.send(&bytes).await;
        }
        if self.terminal.is_some()
            || matches!(
                self.rpc.phase,
                Phase::TurnEnd | Phase::AgentEnd | Phase::Settle
            )
        {
            return Ok(());
        }
        if self.maintenance.is_some() {
            return self.stop_action().await;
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
        let local = self
            .maintenance
            .as_ref()
            .map(|a| a.waiting(key) && !self.exited());
        async move {
            if let Some(valid) = local {
                return valid;
            }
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
        if self.maintenance.is_some() {
            return self.approve_action(key, allow).await;
        }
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
            // Stop the native process on any uncorrelated operation.
            drop(self.owner.take());
        }
        result
    }

    // A terminal history seal has already succeeded. This optional RPC
    // cannot turn a verified completion into an unknown dispatch. Keep
    // partial I/O and one absolute deadline across cancelled service polls.
    async fn finish_stats(&mut self, deadline: tokio::time::Instant, limit: u64) -> Result<Event> {
        let response = tokio::time::timeout_at(deadline, async {
            while !self.outgoing.is_empty() {
                let n = self.write.write(&self.outgoing).await?;
                if n == 0 {
                    return Err(io::Error::from(io::ErrorKind::WriteZero).into());
                }
                self.outgoing.drain(..n);
            }
            self.read_frame().await
        })
        .await;
        self.stats = None;
        self.rpc.phase = Phase::Closed;
        let mut event = self.terminal.take().ok_or(RpiError::State)?;
        if let Ok(Ok(frame)) = response
            && let Event::Completed(Some(crate::infrastructure::coding::NativeTotals::Rpi {
                window,
                ..
            })) = &mut event
        {
            *window = verified_window(&frame, &self.native, &self.file, limit);
        }
        Ok(event)
    }

    async fn advance(&mut self) -> Result<Event> {
        if let Some((deadline, limit)) = self.stats {
            return self.finish_stats(deadline, limit).await;
        }
        if self.rpc.phase == Phase::Closed
            && let Some(event) = self.terminal.take()
        {
            return Ok(event);
        }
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
            if let Some(action) = &mut self.maintenance
                && let Some(event) = action.events.pop_front()
            {
                return Ok(event);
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
            if let Some(action) = &mut self.maintenance
                && frame["type"] == "response"
                && frame["id"] == "maintenance-stop"
            {
                if !action.consume_stop(&frame) {
                    return Err(RpiError::Protocol.into());
                }
                continue;
            }
            if let Some(action) = &self.maintenance {
                if action.notification(&frame) {
                    continue;
                }
                if self.terminal.is_none() {
                    self.observe_action(&frame)?;
                    continue;
                }
            }
            if self.rpc.coding && self.maintenance.is_none() && self.automatic(&frame)? {
                continue;
            }
            if self.correlated() {
                if self.queue.observe(&frame)? {
                    continue;
                }
                if self.queue.clearing {
                    self.queue.cleared(&frame)?;
                    self.outgoing = self.rpc.probe()?;
                    continue;
                }
                if frame["type"] == "turn_start"
                    && self.rpc.phase == Phase::AgentEnd
                    && self.queue.pending()
                {
                    self.rpc.continue_input()?;
                }
            }
            if let Some(digest) = self.sealing.take() {
                self.check_entries(&frame)?;
                self.history = Some(branch::seal(&frame, "end-entries", &digest)?);
                if self.maintenance.is_none()
                    && matches!(self.terminal, Some(Event::Completed(Some(_))))
                    && let Some(limit) = self.window_limit
                {
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
                    self.stats = Some((deadline, limit));
                    self.outgoing = Zeroizing::new(
                        b"{\"type\":\"get_session_stats\",\"id\":\"window\"}\n".to_vec(),
                    );
                    return self.finish_stats(deadline, limit).await;
                }
                self.rpc.phase = Phase::Closed;
                if let Some(action) = &mut self.maintenance
                    && let Some(text) = action.report.take()
                {
                    return Ok(Event::Text(text));
                }
                return self.terminal.take().ok_or_else(|| RpiError::State.into());
            }
            let event = self.rpc.accept(&frame)?;
            #[cfg(target_os = "linux")]
            if let Some(gate) = &mut self.tools {
                gate.observe(&frame)?;
            }
            if self.correlated()
                && frame["type"] == "message_end"
                && frame["message"]["role"] == "user"
                && let Some(consumed) = self.user_input(&frame["message"])?
            {
                return Ok(consumed);
            }
            if let Some(mut terminal) = self.terminal.take() {
                if self.verifying {
                    let messages = frame["data"]["messages"]
                        .as_array()
                        .ok_or(RpiError::Protocol)?;
                    let valid = if let Some(valid) = self.automatic_history(messages) {
                        valid
                    } else if let Some(action) = &self.maintenance {
                        action.verified(messages, self.prior.as_ref(), self.entries, &self.previous)
                    } else {
                        let prefix = messages.get(..self.entries).ok_or(RpiError::Protocol)?;
                        (self.entries == 0 || session::digest(prefix) == self.prior)
                            && session::verify_new(
                                &messages[self.entries..],
                                &self.prompt,
                                &self.rpc,
                            )
                    };
                    if !self.rpc.ready() || !valid {
                        return Err(RpiError::Protocol.into());
                    }
                    let digest = session::digest(messages).ok_or(RpiError::Protocol)?;
                    if self.rpc.coding {
                        self.sealing = Some(digest);
                        self.outgoing = Zeroizing::new(
                            b"{\"type\":\"get_entries\",\"id\":\"end-entries\"}\n".to_vec(),
                        );
                        self.terminal = Some(terminal);
                        continue;
                    }
                    self.history = Some(digest);
                    self.rpc.phase = Phase::Closed;
                    return Ok(terminal);
                }
                let data = &frame["data"];
                if !self.rpc.ready()
                    || process::revision(&data["model"]).unwrap_or(1) != self.service
                    || self
                        .maintenance
                        .as_ref()
                        .is_some_and(|a| !a.valid_state(data))
                    || data["thinkingLevel"] != self.effort
                    || data["sessionFile"].as_str().map(Path::new) != Some(self.file.as_path())
                {
                    return Err(RpiError::Protocol.into());
                }
                self.window_limit = data["model"]["contextWindow"]
                    .as_u64()
                    .filter(|v| (1..=crate::domain::display::MAX).contains(v));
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
            if self.queue.pending() {
                self.queue.clearing = true;
                self.outgoing =
                    Zeroizing::new(b"{\"type\":\"clear_queue\",\"id\":\"end-queue\"}\n".to_vec());
            } else {
                self.outgoing = self.rpc.probe()?;
            }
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

fn verified_window(frame: &Value, native: &str, file: &Path, limit: u64) -> Option<[u64; 2]> {
    let data = &frame["data"];
    let usage = &data["contextUsage"];
    let used = usage["tokens"].as_u64()?;
    (frame["type"] == "response"
        && frame["id"] == "window"
        && frame["command"] == "get_session_stats"
        && frame["success"] == true
        && data["sessionId"] == native
        && data["sessionFile"].as_str().map(Path::new) == Some(file)
        && usage["contextWindow"].as_u64() == Some(limit)
        && (1..=crate::domain::display::MAX).contains(&limit)
        && used <= limit)
        .then_some([used, limit])
}
