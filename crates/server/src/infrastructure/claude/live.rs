//! One supervised print process per delivery. A continuation has a fresh
//! turn, and only the bound UUID can select its native history.
mod files;
use crate::infrastructure::coding::changes::Report;
mod identity;
mod results;
use crate::infrastructure::roots::inputs::Workspace;
use std::collections::VecDeque;
mod order;
pub(super) use order::ordered;
mod process;
mod review;
pub(crate) use process::{binding, probe, shell_available};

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
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error)]
pub(crate) enum Error {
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
    #[error("Claude Code protocol failed")]
    Protocol(#[from] ClaudeError),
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
    Interrupted,
    UnconfirmedWrite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Conversation { resume: bool },
    Transfer,
}

type Proof = tokio::task::JoinHandle<Result<(Report, Option<String>)>>;

pub(crate) struct Live {
    purpose: Purpose,
    transfer_digest: Option<[u8; 32]>,
    rpc: Claude,
    owner: supervisor::Guard,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    workspace: PathBuf,
    model: &'static str,
    turn: String,
    partial: Zeroizing<Vec<u8>>,
    early: VecDeque<Value>,
    shell: bool,
    reader: Option<Workspace>,
    ordinal: u16,
    changes: Report,
    proof: Option<Proof>,
    remaining: usize,
    ticket: Option<review::Ticket>,
    inspection: Option<review::Inspection>,
    pending: VecDeque<Event>,
    stopped: Option<Stop>,
}

impl Live {
    pub(crate) async fn open(
        workspace: PathBuf,
        binding: &str,
        purpose: Purpose,
        expected: &str,
        reader: Option<Workspace>,
    ) -> Result<Self> {
        let model = process::model()?
            .filter(|id| *id == expected)
            .ok_or(Error::Identity)?;
        let id = process::session(binding)?;
        let rpc = Claude::new(NonZeroU64::MIN, id, true)?;
        let (child, shell) = timeout(
            Duration::from_secs(12),
            process::launch(&workspace, id, purpose, model),
        )
        .await??;
        Ok(Self {
            purpose,
            transfer_digest: None,
            rpc,
            owner: child.guard,
            input: child.input,
            output: BufReader::new(child.output),
            workspace,
            model,
            turn: String::new(),
            partial: Zeroizing::default(),
            early: VecDeque::new(),
            shell,
            reader,
            ordinal: 0,
            changes: Report::default(),
            proof: None,
            remaining: 16 * 1024 * 1024,
            ticket: None,
            pending: VecDeque::new(),
            stopped: None,
            inspection: None,
        })
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        let input = self.input.as_mut().ok_or(ClaudeError::State)?;
        timeout(Duration::from_secs(2), input.write_all(bytes)).await??;
        Ok(())
    }

    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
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
        self.turn = format!("claude-{turn}");
        let mut wire = Zeroizing::new(
            serde_json::to_vec(&json!({"type":"user","session_id":self.rpc.session,
            "parent_tool_use_id":null,"message":{"role":"user","content":text}}))
            .map_err(ClaudeError::from)?,
        );
        wire.push(b'\n');
        self.send(&wire).await
    }

    /// Validate before committing a native attempt. Check again at the
    /// actual write boundary, where failure must remain conservative.
    pub(crate) fn check_approval(
        &self,
        key: u64,
    ) -> impl Future<Output = bool> + Send + Sync + use<> {
        let check = self
            .ticket
            .as_ref()
            .filter(|t| t.key == key && !self.owner.exited())
            .zip(self.reader.clone())
            .map(|(ticket, reader)| ticket.check(reader));
        async move {
            match check {
                Some(check) => check.await.is_ok(),
                None => false,
            }
        }
    }

    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<()> {
        let ticket = self
            .ticket
            .as_ref()
            .filter(|t| t.key == key && t.name != "AskUserQuestion" && !self.owner.exited())
            .ok_or(ClaudeError::State)?;
        let wire = if allow {
            ticket
                .check(self.reader.clone().ok_or(Error::Identity)?)
                .await?;
            self.rpc
                .allow(&ticket.id, ticket.input.as_ref().ok_or(Error::Identity)?)?
        } else {
            self.rpc.deny(&ticket.id)?
        };
        self.send(&wire).await
    }

    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<()> {
        let ticket = self
            .ticket
            .as_ref()
            .filter(|t| t.key == key && !self.owner.exited())
            .ok_or(ClaudeError::State)?;
        let wire = self.rpc.allow(&ticket.id, &ticket.answer(value)?)?;
        self.send(&wire).await
    }

    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<()> {
        if self.turn != turn || self.turn.is_empty() {
            return Err(ClaudeError::State.into());
        }
        if !self.rpc.completed() {
            self.owner.stop();
            self.stopped = Some(
                if self.proof.is_some()
                    || self.rpc.tool.as_ref().is_some_and(super::Tool::unconfirmed)
                {
                    Stop::UnconfirmedWrite
                } else {
                    Stop::Interrupted
                },
            );
            self.rpc.disconnected();
            self.inspection = None;
            self.early.clear();
            self.proof = None;
            self.ticket = None;
            self.pending.clear();
        }
        Ok(())
    }

    // The scheduler cancels this future between polls. Retain incomplete
    // records, pending events and the child wait across those cancellations.
    pub(crate) async fn next(&mut self) -> Result<Event> {
        for _ in 0..32 {
            if let Some(proof) = &mut self.proof {
                let (report, patch) = proof.await??;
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
            if let Some(stop) = &self.stopped {
                return match self.owner.join().await {
                    Err(supervisor::Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        match stop {
                            Stop::Interrupted => Ok(Event::Interrupted),
                            // Unknown dispatch freezes queued successors until reconciliation.
                            Stop::UnconfirmedWrite => Err(ClaudeError::State.into()),
                        }
                    }
                    Err(e) => Err(e.into()),
                    Ok(_) => Err(ClaudeError::State.into()),
                };
            }
            if self.rpc.completed() {
                self.input.take();
                if !self.output.fill_buf().await?.is_empty() {
                    return Err(ClaudeError::Protocol.into());
                }
                drop(self.owner.join().await?);
                return Ok(Event::Completed(
                    self.rpc.take_usage().map(NativeTotals::claude),
                ));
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
            identity::verify(
                &frame,
                &self.workspace,
                self.model,
                self.purpose,
                self.shell,
            )?;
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
            let prior = self.rpc.message.thinking();
            let observed = ordered(&mut self.rpc, &mut self.early, &mut frame)?;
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

// A real assistant may respond to selected text instead of using the suggested
// acknowledgement. Exclude input echoes, including reformatted JSON.
fn fingerprint(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let canonical = yiwocode_protocol::checked_json(text.as_bytes())
        .ok()
        .map(|value| Zeroizing::new(value.to_string()));
    Sha256::digest(canonical.as_ref().map_or(text, |s| s.as_str())).into()
}
