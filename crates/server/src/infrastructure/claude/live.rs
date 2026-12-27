//! One supervised print process per delivery. A continuation has a fresh
//! turn, and only the bound UUID can select its native history.
mod budget;
mod clear;
mod compact;
pub(crate) use clear::Clear;
mod checks;
mod control;
mod cron;
#[cfg(target_os = "linux")]
mod diagnostics;
mod direct;
mod elicitation;
mod files;
mod findings;
mod local;
use crate::infrastructure::coding::changes::Report;
mod goal;
pub(crate) mod handoff;
mod history;
mod hooks;
mod identity;
#[cfg(target_os = "linux")]
mod inspection;
mod job;
#[cfg(target_os = "linux")]
mod layers;
mod listing;
mod mcp;
mod prediction;
pub(crate) use prediction::WriteLoss;
mod results;
mod retry;
mod search;
mod shutdown;
mod tasks;
mod text;
mod wake;
use crate::infrastructure::roots::inputs::Workspace;
use std::collections::VecDeque;
mod picker;
mod planning;
pub(crate) use picker::picker;
mod notebook;
#[cfg(target_os = "linux")]
mod operator;
mod order;
pub(super) use order::ordered;
mod process;
mod read_state;
mod recovery;
mod review;
mod rewind;
pub(crate) use process::{Fork, binding, probe, probe_new, probe_session, shell_available};

use super::{
    Claude, ClaudeError, ClaudeEvent, ClaudePermission, MAX_FRAME, StreamEvent, Value, json,
};
use crate::infrastructure::{
    coding::{Event, NativeTotals, ToolStage},
    supervisor,
};
use std::{
    io,
    num::NonZeroU64,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    time::timeout,
};
use yiwocode_protocol::native::turn::Choice;
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("invalid Claude Code history data")]
    Transcript(#[source] serde_json::Error),
    #[error("unverified Claude Code history directory")]
    Custody(#[from] crate::infrastructure::data::DirectoryError),
    #[error("Claude Code not installed")]
    Missing,
    #[error("unsupported Claude Code version")]
    Version,
    #[error("Claude Code signed out")]
    SignedOut,
    #[error("unsupported Claude Code login")]
    Login,
    #[error("Claude Code target changed")]
    Identity,
    #[error("Claude Code capacity exhausted")]
    Busy,
    #[error("Claude Code could not save session data")]
    WriteLoss(WriteLoss),
    #[error("Claude Code protocol failed")]
    Protocol(#[from] ClaudeError),
    #[cfg(target_os = "linux")]
    #[error("invalid Claude Code settings reply")]
    SettingsReply(#[source] serde_json::Error),
    #[error("Claude Code transport failed")]
    Io(#[from] io::Error),
    #[error("Claude Code operation timed out")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("Claude Code process failed")]
    Process(#[from] supervisor::Error),
    #[error("Claude Code worker failed")]
    Worker(#[from] tokio::task::JoinError),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

enum Stop {
    VerifyExit,
    Native(shutdown::Drain),
    Interrupted,
    UnconfirmedWrite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Conversation { resume: bool },
    Compact,
    Transfer,
}

fn prompt_frame(session: &str, purpose: Purpose, text: &str) -> Value {
    let mut frame = json!({"type":"user","session_id":session,
    "parent_tool_use_id":null,"message":{"role":"user","content":text}});
    // CLI 2.1.353 expands file mentions before tool approval. Preserve ordinary
    // startup context on other turns. Native slash arguments exclude @ above.
    if purpose == Purpose::Transfer || text.contains('@') {
        frame["client_composed"] = Value::Bool(true);
    }
    frame
}

#[test]
fn claude_literal_at_and_transfer_keep_text_without_implicit_file_expansion() {
    let ordinary = Purpose::Conversation { resume: false };
    let resumed = Purpose::Conversation { resume: true };
    for (purpose, text, literal) in [
        (ordinary, "please explain @example.txt", true),
        (resumed, "example@example.invalid", true),
        (Purpose::Transfer, "one prior note", true),
        (Purpose::Transfer, "/doctor @example.txt", true),
        (resumed, "/doctor help", false),
        (resumed, "/code-review text print(4)", false),
        (ordinary, "hello", false),
        (Purpose::Compact, "/compact", false),
    ] {
        let frame = prompt_frame("id", purpose, text);
        assert_eq!(frame["message"]["content"], text);
        assert_eq!(
            frame.get("client_composed"),
            literal.then_some(&Value::Bool(true))
        );
    }
}

type Proof = tokio::task::JoinHandle<Result<(Report, Option<String>, Option<String>)>>;

pub(crate) struct Live {
    job: Option<job::Job>,
    history_deadline: Option<tokio::time::Instant>,
    wake: wake::Wake,
    cron: cron::State,
    timer_requests: cron::Requests,
    observation_ordinal: u16,
    planning: planning::State,
    hooks: hooks::Callbacks,
    goal: goal::Goal,
    note: local::Stage,
    compaction: compact::Stage,
    choice: Option<Choice>,
    pub(crate) verified_read: Option<String>,
    pub(crate) checkpoint: Option<String>,
    purpose: Purpose,
    restore: Option<rewind::Restore>,
    origin: Option<String>,
    forms: elicitation::Forms,
    direct: direct::Stage,
    exhausted: bool,
    reply_echo: Option<[u8; 32]>,
    receipt: Option<[u8; 32]>,
    transfer_digest: Option<[u8; 32]>,
    rpc: Claude,
    owner: supervisor::Guard,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    workspace: PathBuf,
    model: &'static str,
    turn: String,
    suggestion: Option<String>,
    write_loss: Option<WriteLoss>,
    partial: Zeroizing<Vec<u8>>,
    early: VecDeque<Value>,
    shell: bool,
    reader: Option<Workspace>,
    ordinal: u16,
    changes: Report,
    proof: Option<Proof>,
    remaining: usize,
    blocked_wake: Option<wake::Refusal>,
    ticket: Option<review::Ticket>,
    inspection: Option<review::Inspection>,
    pending: VecDeque<Event>,
    stopped: Option<Stop>,
}

#[derive(Default)]
pub(crate) struct Options {
    pub custody: Option<handoff::Custody>,
    pub prior_read: Option<String>,
    pub restore: Option<String>,
    pub fork: Option<Fork>,
    pub output: Option<Choice>,
}

impl Live {
    pub(crate) async fn open(
        workspace: PathBuf,
        binding: &str,
        purpose: Purpose,
        mut options: Options,
        expected: &str,
        effort: &str,
        reader: Option<Workspace>,
    ) -> Result<Self> {
        let model = process::model()
            .filter(|id| *id == expected)
            .ok_or(Error::Identity)?;
        let id = process::session(binding)?;
        let writer = handoff::acquire(options.custody.take()).await?;
        let timer = if options.output.as_ref().is_some_and(Choice::cron) {
            Some(cron::scope(
                reader.as_ref().ok_or(Error::Identity)?,
                purpose,
                &options,
            )?)
        } else {
            None
        };
        let (workspace, id, purpose) = match &timer {
            Some((dir, fresh)) => (
                dir.clone(),
                process::session(fresh)?,
                Purpose::Conversation { resume: false },
            ),
            None => (workspace, id, purpose),
        };
        let restore = rewind::Restore::load(options.restore.take(), options.output.as_ref())?;
        let mut rpc = Claude::new(NonZeroU64::MIN, id, true)?;
        let (mut child, shell) = timeout(
            Duration::from_secs(12),
            process::launch(&workspace, id, purpose, &options, writer, model, effort),
        )
        .await??;
        if let Some(Choice::ReadState(_)) = &options.output {
            timeout(
                Duration::from_secs(5),
                read_state::seed(
                    &mut child,
                    reader.clone().ok_or(Error::Identity)?,
                    &workspace,
                    options.prior_read.take().ok_or(Error::Identity)?,
                ),
            )
            .await??;
        }
        if let Some(Choice::RepoRoot(path)) = &options.output {
            timeout(
                Duration::from_secs(5),
                control::register(
                    &mut child,
                    reader.clone().ok_or(Error::Identity)?,
                    &workspace,
                    path.clone(),
                ),
            )
            .await??;
        }
        if let Some(Choice::OutputFields(fields)) = &options.output {
            rpc.output = Some(fields.clone());
        }
        let mut live = Self::attached(child, rpc, workspace, model, purpose, shell, reader);
        live.restore = restore;
        live.choice = options.output;
        Ok(live)
    }

    fn attached(
        child: supervisor::Owned,
        rpc: Claude,
        workspace: PathBuf,
        model: &'static str,
        purpose: Purpose,
        shell: bool,
        reader: Option<Workspace>,
    ) -> Self {
        Self {
            restore: None,
            origin: None,
            job: None,
            history_deadline: None,
            wake: wake::Wake::default(),
            cron: cron::State::default(),
            timer_requests: cron::Requests::default(),
            observation_ordinal: 64,
            planning: Default::default(),
            hooks: hooks::Callbacks::default(),
            goal: goal::Goal::default(),
            note: local::Stage::default(),
            compaction: compact::Stage::Ready,
            choice: None,
            verified_read: None,
            checkpoint: None,
            purpose,
            forms: Default::default(),
            direct: direct::Stage::Idle,
            exhausted: false,
            reply_echo: None,
            receipt: None,
            transfer_digest: None,
            rpc,
            owner: child.guard,
            input: child.input,
            output: BufReader::new(child.output),
            workspace,
            model,
            turn: String::new(),
            suggestion: None,
            write_loss: None,
            partial: Zeroizing::default(),
            early: VecDeque::new(),
            shell,
            reader,
            ordinal: 0,
            changes: Report::default(),
            proof: None,
            remaining: 16 * 1024 * 1024,
            blocked_wake: None,
            ticket: None,
            pending: VecDeque::new(),
            stopped: None,
            inspection: None,
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        let input = self.input.as_mut().ok_or(ClaudeError::State)?;
        timeout(Duration::from_secs(2), input.write_all(bytes)).await??;
        Ok(())
    }

    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        if self.purpose == Purpose::Compact
            || matches!(&self.choice,Some(Choice::Local(op)) if op.line()!=text)
        {
            return Err(Error::Identity);
        }
        self.submit(text, turn).await
    }

    pub(crate) async fn compact(&mut self, turn: &str) -> Result<()> {
        if self.purpose != Purpose::Compact {
            return Err(Error::Identity);
        }
        self.submit("/compact", turn).await
    }

    async fn submit(&mut self, text: &str, turn: &str) -> Result<()> {
        if !self.turn.is_empty()
            || turn.is_empty()
            || self.owner.exited()
            || !crate::infrastructure::coding::valid_prompt(text)
        {
            return Err(ClaudeError::State.into());
        }
        if self.purpose == Purpose::Transfer {
            self.transfer_digest = Some(fingerprint(text));
        }
        if matches!(
            &self.choice,
            Some(Choice::ReplayUser(true) | Choice::FileCheckpoint(true))
        ) {
            use sha2::{Digest, Sha256};
            self.receipt = Some(Sha256::digest(text.as_bytes()).into());
        }
        self.turn = format!("claude-{turn}");
        if let Some(Choice::Local(op)) = &self.choice
            && op.history_edit()
        {
            let bytes =
                Zeroizing::new(serde_json::to_vec(&op.payload()).map_err(ClaudeError::from)?);
            self.history_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(8));
            self.send(&bytes).await?;
            self.input.take();
            self.pending.push_back(Event::Started(self.turn.clone()));
            return Ok(());
        }
        if let Some(restore) = &mut self.restore {
            let wire = restore.start(text)?;
            self.send(&wire).await?;
            self.pending.push_back(Event::Started(self.turn.clone()));
            return Ok(());
        }
        if matches!(
            self.choice,
            Some(Choice::McpRead(_) | Choice::McpReconnect(_))
        ) {
            return self.begin_connection(text).await;
        }
        if let Some(Choice::McpCall(item)) = &self.choice {
            let input = Choice::arguments(text).ok_or(Error::Identity)?;
            let wire = direct::start(&item.name, &input)?;
            self.direct = direct::Stage::Requested(input);
            self.send(&wire).await?;
            self.pending.push_back(Event::Started(self.turn.clone()));
            return Ok(());
        }
        let line;
        let text = if let Some(name) = self.choice.as_ref().and_then(Choice::prompt_command) {
            use sha2::{Digest, Sha256};
            if !yiwocode_protocol::native::turn::skill_text(text) {
                return Err(Error::Identity);
            }
            let receipt = Zeroizing::new(format!(
                "<command-message>{name}</command-message>\n<command-name>/{name}</command-name>\n<command-args>{text}</command-args>"
            ));
            self.receipt = Some(Sha256::digest(receipt.as_bytes()).into());
            line = Zeroizing::new(format!("/{name} {text}"));
            line.as_str()
        } else {
            text
        };
        let frame = prompt_frame(&self.rpc.session, self.purpose, text);
        let mut wire = Zeroizing::new(serde_json::to_vec(&frame).map_err(ClaudeError::from)?);
        wire.push(b'\n');
        self.send(&wire).await
    }

    fn timer(&self) -> bool {
        self.choice.as_ref().is_some_and(Choice::cron)
    }
    pub(crate) fn timer_expired(&self, key: u64) -> bool {
        self.timer()
            && self.ticket.as_ref().is_some_and(|t| {
                t.key == key
                    && (!self.wake.management_open()
                        || t.input.as_ref().is_some_and(|i| {
                            self.cron.preview(&t.name, i, &self.workspace).is_none()
                        }))
            })
    }

    fn selected_tool(&self) -> impl Future<Output = bool> + Send + Sync + use<> {
        let page_valid = !matches!(&self.choice,Some(Choice::WebFetch(page)) if process::fetch_page(&self.workspace).as_ref()!=Some(page));
        let timer_valid = !self.timer()
            || self.wake.management_open()
                && self.ticket.as_ref().is_some_and(|t| {
                    t.input
                        .as_ref()
                        .is_some_and(|i| self.cron.preview(&t.name, i, &self.workspace).is_some())
                });
        let background = self.choice.as_ref().is_some_and(Choice::workflow)
            || matches!(
                self.choice,
                Some(Choice::BackgroundShell(true) | Choice::MonitorShell(true))
            );
        let selected = match &self.choice {
            Some(Choice::McpTool(item) | Choice::McpCall(item)) => Some((
                self.workspace.clone(),
                self.rpc.session.clone(),
                item.clone(),
            )),
            _ => None,
        };
        async move {
            if !timer_valid || !page_valid {
                return false;
            }
            if background {
                return shell_available().await;
            }
            let Some((root, session, item)) = selected else {
                return true;
            };
            matches!(mcp::load(&root,&session).await,Ok(Some(host)) if host.includes(&item))
        }
    }

    /// Validate before committing a native attempt. Check again at the
    /// actual write boundary, where failure must remain conservative.
    pub(crate) fn check_approval(
        &self,
        key: u64,
    ) -> impl Future<Output = bool> + Send + Sync + use<> {
        let restore = self
            .restore
            .as_ref()
            .filter(|_| !self.owner.exited())
            .map(|r| r.decision(key, self.reader.clone()));
        let selection = self.selected_tool();
        let check = self
            .ticket
            .as_ref()
            .filter(|t| t.key == key && !self.owner.exited())
            .zip(self.reader.clone())
            .map(|(ticket, reader)| ticket.check(reader));
        async move {
            if let Some(f) = restore {
                return f.await;
            }
            match check {
                Some(check) => selection.await && check.await.is_ok(),
                None => false,
            }
        }
    }

    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<()> {
        if let Some(restore) = &mut self.restore {
            if self.owner.exited() {
                return Err(Error::Identity);
            }
            if let Some(wire) = restore.decide(key, self.reader.clone(), allow).await? {
                self.send(&wire).await?;
            }
            return Ok(());
        }
        let ticket = self
            .ticket
            .as_ref()
            .filter(|t| t.key == key && t.name != "AskUserQuestion" && !self.owner.exited())
            .ok_or(ClaudeError::State)?;
        let wire = if allow {
            ticket
                .check(self.reader.clone().ok_or(Error::Identity)?)
                .await?;
            // Recheck the timer deadline after the asynchronous workspace check.
            if !self.selected_tool().await {
                return Err(Error::Identity);
            }
            if self.choice.as_ref().is_some_and(Choice::workflow)
                || matches!(
                    self.choice,
                    Some(
                        Choice::BackgroundShell(true)
                            | Choice::MonitorShell(true)
                            | Choice::Delegate(_)
                    )
                )
            {
                if self.job.is_some() {
                    return Err(Error::Identity);
                }
                let id = self.rpc.tool.as_ref().ok_or(Error::Identity)?.id.clone();
                self.job = Some(if ticket.name == "Agent" {
                    job::Job::agent(id, self.model)
                } else if ticket.name == "Workflow" {
                    job::Job::workflow(id, ticket.input.as_ref().ok_or(Error::Identity)?)?
                } else if ticket.name == "Monitor" {
                    job::Job::monitor(id)
                } else {
                    job::Job::new(id)
                });
            }
            self.planning.approve(&ticket.name)?;
            self.rpc
                .allow(&ticket.id, ticket.input.as_ref().ok_or(Error::Identity)?)?
        } else {
            self.rpc.deny(&ticket.id)?
        };
        self.send_decision(&wire).await
    }

    async fn send_decision(&mut self, wire: &[u8]) -> Result<()> {
        if matches!(
            self.choice,
            Some(Choice::ProjectGuide(_) | Choice::ReplayUser(true) | Choice::FileCheckpoint(true))
        ) {
            if self.reply_echo.is_some() {
                return Err(Error::Identity);
            }
            let frame = yiwocode_protocol::checked_json(wire).map_err(ClaudeError::from)?;
            self.reply_echo = Some(control_digest(&frame));
        }
        self.send(wire).await
    }

    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<()> {
        let ticket = self
            .ticket
            .as_ref()
            .filter(|t| t.key == key && !self.owner.exited())
            .ok_or(ClaudeError::State)?;
        if self.forms.waiting() {
            if !self.selected_tool().await {
                return Err(Error::Identity);
            }
            let wire = self.forms.answer(key, value)?;
            return self.send(&wire).await;
        }
        let wire = self.rpc.allow(&ticket.id, &ticket.answer(value)?)?;
        self.send_decision(&wire).await
    }

    fn finished(&self) -> bool {
        self.rpc.completed()
            && self.wake.finished()
            && self.job.as_ref().is_none_or(job::Job::finished)
    }

    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<()> {
        if self.turn != turn || self.turn.is_empty() {
            return Err(ClaudeError::State.into());
        }
        if shutdown::stop_after_exit(&mut self.pending) {
            return Ok(());
        }
        if self.finished() {
            // A result is not an exit receipt. Verify the remaining
            // protocol and process without publishing any buffered text.
            self.stopped = Some(Stop::VerifyExit);
        } else {
            self.stopped = Some(self.stop_native().await);
            self.rpc.disconnected();
        }
        self.inspection = None;
        self.early.clear();
        self.proof = None;
        self.ticket = None;
        self.blocked_wake = None;
        self.hooks = Default::default();
        self.pending.clear();
        Ok(())
    }

    async fn verify_eof(&mut self) -> Result<()> {
        self.input.take();
        // The scheduler may drop a read between ticks, including after EOF
        // while waiting for the process. Retain both partial and parsed data.
        while !self.partial.is_empty() || !self.output.fill_buf().await?.is_empty() {
            if self.write_loss.is_some() || self.exhausted {
                return Err(ClaudeError::Protocol.into());
            }
            self.read_trailer().await?;
        }
        if let Some(loss) = self.write_loss {
            drop(self.owner.join().await?);
            return Err(Error::WriteLoss(loss));
        }
        Ok(())
    }

    // The scheduler cancels this future between polls. Retain incomplete
    // records, pending events and the child wait across those cancellations.
    pub(crate) async fn next(&mut self) -> Result<Event> {
        for _ in 0..32 {
            if let Some(refusal) = &mut self.blocked_wake
                && refusal.writing()
            {
                refusal
                    .write(self.input.as_mut().ok_or(Error::Identity)?)
                    .await?;
                continue;
            }
            if self.hooks.writing() {
                self.hooks
                    .flush(self.input.as_mut().ok_or(Error::Identity)?)
                    .await?;
                continue;
            }
            if self.rpc.phase != super::Phase::Init
                && let Some(name) = self.hooks.next()
            {
                self.observation_ordinal = self
                    .observation_ordinal
                    .checked_add(1)
                    .ok_or(ClaudeError::Limit)?;
                return Ok(Event::Tool {
                    ordinal: self.observation_ordinal,
                    stage: ToolStage::Snapshot("Claude hook"),
                    text: name.into(),
                });
            }
            if let Some(proof) = &mut self.proof {
                let (report, patch, read) = proof.await??;
                self.verified_read = read;
                self.proof = None;
                self.changes = report;
                if let Some(text) = patch {
                    self.pending.push_back(Event::Diff {
                        revision: self.ordinal.into(),
                        text,
                    });
                }
            }
            if let Some(event) = self.pending.pop_front() {
                return Ok(event);
            }
            if let Some(inspection) = &mut self.inspection {
                let (ticket, event) = inspection.await?;
                self.inspection = None;
                self.ticket = Some(ticket);
                return Ok(event);
            }
            if self.stopped.is_some() {
                return self.wait_stopped().await;
            }
            if let Some(deadline) = self.history_deadline {
                return tokio::time::timeout_at(deadline, self.history_result()).await?;
            }
            if let Some(job) = &mut self.job
                && job.writing()
            {
                job.write(self.input.as_mut().ok_or(Error::Identity)?)
                    .await?;
                continue;
            }
            if self.goal.writing() {
                self.goal
                    .write(self.input.as_mut().ok_or(Error::Identity)?)
                    .await?;
                continue;
            }
            if let Some(event) = self.advance_restore().await? {
                return Ok(event);
            }
            if self.direct.writing() {
                self.direct
                    .write(self.input.as_mut().ok_or(Error::Identity)?)
                    .await?;
                continue;
            }
            if self.exhausted || self.direct.received() || self.finished() {
                self.verify_eof().await?;
                if self.exhausted {
                    drop(self.owner.join_code(1).await?);
                    self.pending.push_back(Event::Failed);
                    self.checkpoint = None;
                    return Ok(Event::Tool{ordinal:66,stage:ToolStage::Snapshot("Claude Code"),text:"Budget reached after response · Native estimate only · Actual costs may exceed the threshold".into()});
                }
                drop(self.owner.join().await?);
                if self.direct.received() {
                    return self.finish_direct();
                }
                let completed = Event::Completed(self.rpc.take_usage().map(NativeTotals::claude));
                if let Some(Choice::PromptSuggestions(on)) = &self.choice {
                    let text = if *on {
                        self.suggestion
                            .take()
                            .unwrap_or_else(|| "No suggestion from Claude Code".into())
                    } else {
                        "Prompt suggestions off".into()
                    };
                    self.pending.push_back(completed);
                    return Ok(Event::Tool {
                        ordinal: 66,
                        stage: ToolStage::Snapshot("Claude Code"),
                        text,
                    });
                }
                if self.origin.is_some() {
                    let text = if self.restore_point().is_some() && self.checkpoint.is_some() {
                        "File checkpoint recorded · /rewind latest to preview before the next turn"
                    } else {
                        "No verified file changes to restore"
                    };
                    self.pending.push_back(completed);
                    return Ok(Event::Tool {
                        ordinal: 66,
                        stage: ToolStage::Snapshot("Claude Code"),
                        text: text.into(),
                    });
                }
                if let Some(mut value) = self.note.take() {
                    if self.goal.reading() {
                        value = self.goal.summary(&value)?;
                    }
                    self.pending.push_back(completed);
                    return Ok(Event::Text(value));
                }
                if let Some(value) = self.rpc.structured.take() {
                    self.pending.push_back(completed);
                    return Ok(Event::Text(format!("\n```json\n{}\n```", value.as_str())));
                }
                return Ok(completed);
            }
            let mut frame = if self.rpc.phase == super::Phase::Permission
                && let Some(deferred) = self.early.pop_front()
            {
                deferred
            } else {
                let limit = MAX_FRAME - self.partial.len();
                (&mut self.output)
                    .take(limit as u64)
                    .read_until(b'\n', &mut self.partial)
                    .await?;
                let bytes = std::mem::take(&mut self.partial);
                self.remaining = self
                    .remaining
                    .checked_sub(bytes.len())
                    .ok_or(ClaudeError::Limit)?;
                let body = bytes.strip_suffix(b"\n").ok_or(ClaudeError::Protocol)?;
                yiwocode_protocol::checked_json(body).map_err(ClaudeError::from)?
            };
            if self.forms.waiting() {
                return Err(Error::Identity);
            }
            if frame["type"] == "control_request" && frame["request"]["subtype"] == "elicitation" {
                return self.elicit(&frame);
            }
            if let Some(restore) = &mut self.restore {
                restore.observe(&frame, &self.workspace)?;
                continue;
            }
            if matches!(
                self.choice,
                Some(Choice::McpCall(_) | Choice::McpRead(_) | Choice::McpReconnect(_))
            ) {
                if let Some(event) = self.direct_frame(&mut frame)? {
                    return Ok(event);
                }
                continue;
            }
            use yiwocode_protocol::native::local::Local;
            let running = matches!(&self.choice, Some(Choice::Local(Local::RunGoal(_))));
            if let Some(Choice::Local(op)) = &self.choice
                && (!running || self.goal.reading())
            {
                let op = if running { &Local::Goal } else { op };
                if frame["type"] == "system"
                    || (matches!(op, Local::Review(_)) && frame["type"] == "result")
                {
                    identity::verify(
                        &frame,
                        &self.workspace,
                        self.model,
                        self.purpose,
                        self.shell,
                        self.choice.as_ref(),
                    )?;
                }
                if self.note.observe(&mut self.rpc, op, &frame, self.model)? && !running {
                    return Ok(Event::Started(self.turn.clone()));
                }
                continue;
            }
            if let Some(Choice::Local(op)) = &self.choice
                && frame["message"]["model"] == "<synthetic>"
            {
                self.goal.note(&self.rpc, op, &frame)?;
                continue;
            }
            // Only the isolated mode pair can consume an approved transition.
            // Every other frame must still match the launch identity.
            if matches!(&self.choice,Some(Choice::ToolSet(names)) if names.iter().any(|s|s=="EnterPlanMode"))
                && self.planning.observe(&frame, &self.rpc.session)?
            {
                continue;
            }
            identity::verify(
                &frame,
                &self.workspace,
                self.model,
                self.purpose,
                self.shell,
                self.choice.as_ref(),
            )?;
            if let Some(text) = retry::notice(&frame, &self.rpc.session, self.rpc.phase)? {
                // Keep fixed receipts 65 through 67 available for this turn.
                self.observation_ordinal = self
                    .observation_ordinal
                    .max(67)
                    .checked_add(1)
                    .ok_or(ClaudeError::Limit)?;
                return Ok(Event::Tool {
                    ordinal: self.observation_ordinal,
                    stage: ToolStage::ModelRetry,
                    text,
                });
            }
            if let Some(expected) = self.reply_echo {
                if frame["type"] == "control_response" && control_digest(&frame) == expected {
                    self.reply_echo = None;
                    continue;
                }
                if matches!(
                    frame["type"].as_str(),
                    Some("control_response" | "user" | "result")
                ) {
                    return Err(Error::Identity);
                }
            }
            if let Some(expected) = self.receipt
                && frame["type"] != "system"
            {
                if self.rpc.phase != super::Phase::Ready
                    || !verified_echo(&frame, &self.rpc.session, expected)
                {
                    return Err(Error::Identity);
                }
                if matches!(self.choice, Some(Choice::FileCheckpoint(true))) {
                    self.origin = frame["uuid"].as_str().map(str::to_owned);
                }
                self.receipt = None;
                return Ok(Event::Tool {
                    ordinal: 65,
                    stage: ToolStage::Snapshot("Claude Code"),
                    text: if matches!(self.choice, Some(Choice::ProjectGuide(true))) {
                        "Project guide · /init arguments verified · Review each read and CLAUDE.md change".into()
                    } else if let Some(Choice::Skill(name)) = &self.choice {
                        format!("Built-in skill · {name} · Arguments verified · No tools")
                    } else {
                        "Native input receipt verified".into()
                    },
                });
            }
            if running && self.rpc.phase != super::Phase::Init {
                if let Some(event) = self.goal.consume(&mut self.rpc, &frame)? {
                    return Ok(event);
                }
                if self.goal.reading() {
                    continue;
                }
            }
            if let Some(event) = self.wake.observe(&mut self.rpc, &frame)? {
                return Ok(event);
            }
            if let Some(job) = &mut self.job
                && job.consume(&mut self.rpc, &frame, &self.workspace, &mut self.pending)?
            {
                continue;
            }
            if frame["type"] == "control_request" && frame["request"]["subtype"] == "hook_callback"
            {
                if !matches!(self.choice, Some(Choice::HookEvents(true))) {
                    return Err(Error::Identity);
                }
                self.hooks.accept(&mut self.rpc, &frame)?;
                continue;
            }
            if self.purpose == Purpose::Compact {
                if self.compaction.observe(&mut self.rpc, &frame)? {
                    return Ok(Event::Started(self.turn.clone()));
                }
                continue;
            }
            if self.purpose == Purpose::Transfer && frame["type"] == "result" {
                let answer = frame["result"]
                    .as_str()
                    .ok_or(ClaudeError::Protocol)?
                    .trim();
                let sent = self.transfer_digest.ok_or(ClaudeError::State)?;
                if answer.is_empty() || fingerprint(answer) == sent {
                    return Err(ClaudeError::Protocol.into());
                }
            }
            if let Some(Choice::BudgetMicros(limit)) = &self.choice
                && frame["type"] == "result"
                && frame["subtype"] == "error_max_budget_usd"
            {
                budget::verify(&self.rpc, &frame, *limit)?;
                self.exhausted = true;
                continue;
            }
            let prior = self.rpc.message.thinking();
            let observed = ordered(&mut self.rpc, &mut self.early, &mut frame)?;
            if frame["type"] == "result" {
                self.wake.answer(&mut self.rpc, &frame)?;
            }
            if frame["type"] == "result"
                && let Some(job) = &mut self.job
            {
                job.result(&mut self.rpc, &frame)?;
            }
            if !running && !self.timer() && frame["type"] == "assistant" {
                self.checkpoint = frame["uuid"]
                    .as_str()
                    .filter(|id| super::uuid(id))
                    .map(str::to_ascii_lowercase);
            }
            let current = self.rpc.message.thinking();
            use crate::domain::display::thinking::Signal;
            if prior != current {
                return Ok(Event::Thinking(if current {
                    Signal::Start
                } else {
                    Signal::End
                }));
            }
            if current
                && !matches!(self.choice, Some(Choice::ThinkingBudget(0)))
                && frame["type"] == "stream_event"
                && frame["event"]["type"] == "content_block_delta"
                && frame["event"]["delta"]["type"] == "thinking_delta"
                && let Some(part) = frame["event"]["delta"]["thinking"].as_str()
            {
                return Ok(Event::Thinking(Signal::Delta(part.into())));
            }
            let Some(event) = observed else {
                continue;
            };
            match event {
                ClaudeEvent::Stream(StreamEvent::TurnStarted) => {
                    if self.job.is_some() || self.wake.replying() {
                        return Ok(Event::Text("\n\n".into()));
                    }
                    let receipt = match &self.choice {
                        Some(Choice::BudgetMicros(n)) => {
                            return self.budget_started(*n);
                        }
                        _ if self.timer() => Some(
                            "One isolated UTC timer · No prior session or workspace · No native history saved",
                        ),
                        Some(Choice::Bare(true)) => Some(
                            "Bare mode · No tools · History and working directory may still be included",
                        ),
                        Some(Choice::ExcludeDynamic(true)) => Some(
                            "Dynamic prompt sections excluded · No tools · History and working directory may still be included",
                        ),
                        Some(Choice::SystemPreset(_)) => {
                            Some("Outline · System prompt replaced · No tools")
                        }
                        Some(Choice::AppendPreset(_)) => {
                            Some("Outline · Instructions appended · No tools")
                        }
                        Some(Choice::PermissionPrompts(_)) => Some("Host permission prompts"),
                        Some(Choice::ReadState(_)) => Some(
                            "Previous Read verified · Native read state restored · Edits require approval",
                        ),
                        Some(Choice::RepoRoot(path)) => {
                            self.pending.push_back(Event::Tool{ordinal:65,stage:ToolStage::Snapshot("Claude Code"),text:format!("Registered this turn · {path} · Read requests and questions only")});
                            return Ok(Event::Started(self.turn.clone()));
                        }
                        Some(Choice::DenyTools(names)) => {
                            self.pending.push_back(Event::Tool {
                                ordinal: 65,
                                stage: ToolStage::Snapshot("Claude Code"),
                                text: format!("Blocked this turn · {}", names.join(", ")),
                            });
                            return Ok(Event::Started(self.turn.clone()));
                        }
                        Some(Choice::Language(language)) => Some(language.as_str()),
                        Some(Choice::UseModel(_)) => Some(self.model),
                        Some(Choice::PermissionMode(_)) => {
                            Some("Plan · Read requests and questions only")
                        }
                        Some(Choice::ThinkingBudget(_)) => {
                            Some("Extended thinking · Zero budget requested")
                        }
                        Some(Choice::OutputStyle(style)) => Some(style.as_str()),
                        _ => None,
                    };
                    if let Some(text) = receipt {
                        self.pending.push_back(Event::Tool {
                            ordinal: 65,
                            stage: ToolStage::Snapshot("Claude Code"),
                            text: text.into(),
                        });
                    }
                    return Ok(Event::Started(self.turn.clone()));
                }
                ClaudeEvent::Stream(StreamEvent::Text(text)) => return Ok(Event::Text(text)),
                ClaudeEvent::Stream(
                    StreamEvent::MessageStarted
                    | StreamEvent::MessageCompleted
                    | StreamEvent::TurnCompleted,
                ) => (),
                other => return self.tool_event(other, &mut frame),
            }
        }
        std::future::pending().await
    }
}

fn control_digest(frame: &Value) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(Zeroizing::new(frame.to_string()).as_bytes()).into()
}

// Compare the exact UTF-8 input, including whitespace. Do not record a second copy.
fn verified_echo(frame: &Value, session: &str, expected: [u8; 32]) -> bool {
    use sha2::{Digest, Sha256};
    frame["type"] == "user"
        && frame["isReplay"] == true
        && frame["isSynthetic"].is_null()
        && frame["uuid"].as_str().is_some_and(super::uuid)
        && frame["session_id"] == session
        && frame.get("parent_tool_use_id") == Some(&Value::Null)
        && frame["message"]["role"] == "user"
        && frame["message"]["content"]
            .as_str()
            .is_some_and(|s| <[u8; 32]>::from(Sha256::digest(s.as_bytes())) == expected)
}

// A real assistant may respond to selected text instead of using the suggested
// acknowledgement. Exclude input echoes, including reformatted JSON.
fn fingerprint(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let canonical = yiwocode_protocol::checked_json(text.as_bytes())
        .ok()
        .map(|value| Zeroizing::new(value.to_string()));
    Sha256::digest(canonical.as_ref().map_or(text, |s| s.as_str())).into()
}

#[test]
fn claude_echo_requires_exact_whitespace_and_origin() {
    use sha2::{Digest, Sha256};
    let id = "11111111-1111-4111-8111-111111111111";
    let expected = Sha256::digest(b"a  b\nc").into();
    let mut frame = json!({"type":"user","uuid":id,"session_id":id,"isReplay":true,"parent_tool_use_id":null,"message":{"role":"user","content":"a  b\nc"}});
    assert!(verified_echo(&frame, id, expected));
    assert!(!verified_echo(&frame, "other", expected));
    frame["message"]["content"] = json!("a b\nc");
    assert!(!verified_echo(&frame, id, expected));
    frame["message"]["content"] = json!("a  b\nc");
    frame["isSynthetic"] = json!(true);
    assert!(!verified_echo(&frame, id, expected));
}

#[test]
fn claude_permission_replay_needs_the_sent_answer_and_the_same_request() {
    let mut frame = json!({"type":"control_response","response":{"subtype":"success","request_id":"a","response":{"behavior":"deny"}}});
    let digest = control_digest(&frame);
    frame["response"]["request_id"] = json!("b");
    assert_ne!(digest, control_digest(&frame));
    frame["response"]["request_id"] = json!("a");
    frame["response"]["response"]["behavior"] = json!("allow");
    assert_ne!(digest, control_digest(&frame));
}
