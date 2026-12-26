//! Local AGY 1.5.30 NDJSON projection. Exactly one outstanding input.
//! The host verifies executable, local profile, credentials and workspace,
//! holds the writer lease and reauthorizes each durable dispatch.
pub(crate) mod live;
mod records;
#[cfg(test)]
mod tests;
mod tools;

use crate::StreamEvent;
use crate::domain::display::{Content, Item, Measurement, Scope};
use serde_json::{Value, json};
use std::num::NonZeroU64;
use yiwocode_protocol::capabilities::Offer;
use zeroize::{Zeroize, Zeroizing};

const MAX_FRAME: usize = 256 * 1024;
const MAX_TEXT: usize = 65536;
type Result<T> = std::result::Result<T, AgyError>;

/// Do not include stdout, stderr, native identifiers or prompts in diagnostics.
#[derive(thiserror::Error)]
pub enum AgyError {
    #[error("invalid AGY operation or local binding")]
    State,
    #[error("invalid AGY stream")]
    Protocol,
    #[error("unsupported AGY interaction")]
    Unsupported,
    #[error("AGY record or text limit exceeded")]
    Limit,
    #[error("AGY submission requires reconciliation")]
    Uncertain,
    #[error("invalid AGY JSON")]
    Json(#[from] yiwocode_protocol::DecodeError),
    #[error("cannot encode AGY request")]
    Encode(#[from] serde_json::Error),
}
impl std::fmt::Debug for AgyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Sent,
    Input,
    Output(u64),
    Response,
    Checkpoint,
    Interrupted,
    Closed,
}

/// Single-use selector obtained after confirmed completion or interruption and exit.
pub struct AgyResume {
    generation: NonZeroU64,
    binding: String,
    cwd: String,
    conversation: String,
    last_step: Option<u64>,
    occupied_step: Option<u64>,
}
impl AgyResume {
    /// Require the same verified local account, namespace, profile and project
    /// binding and exact working directory in a new generation.
    pub fn resume(self, generation: NonZeroU64, binding: &str, cwd: &str) -> Result<Agy> {
        if self.binding != binding || self.cwd != cwd || self.generation >= generation {
            return Err(AgyError::State);
        }
        Ok(Agy::new(Self { generation, ..self }, true))
    }
}

/// Bounded session. Do not log arguments, input or the internal identity.
pub struct Agy {
    identity: AgyResume,
    resumed: bool,
    initialized: bool,
    phase: Phase,
    completed: u32,
    interrupt_requested: bool,
    line: Zeroizing<Vec<u8>>,
    text: Zeroizing<String>,
    coding: Option<Box<tools::Tools>>,
}

impl Agy {
    /// Start a new local conversation. Binding is an opaque host key, not a credential.
    pub fn local(generation: NonZeroU64, binding: &str, cwd: &str) -> Result<Self> {
        if [binding, cwd]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 4096 || s.chars().any(char::is_control))
        {
            return Err(AgyError::State);
        }
        Ok(Self::new(
            AgyResume {
                generation,
                binding: binding.into(),
                cwd: cwd.into(),
                conversation: String::new(),
                last_step: None,
                occupied_step: None,
            },
            false,
        ))
    }

    fn new(identity: AgyResume, resumed: bool) -> Self {
        Self {
            identity,
            resumed,
            initialized: false,
            phase: Phase::Idle,
            completed: 0,
            interrupt_requested: false,
            line: Zeroizing::default(),
            text: Zeroizing::default(),
            coding: None,
        }
    }

    /// Process arguments only. No prompt, implicit continuation or remote route.
    pub fn args(&self) -> Vec<&str> {
        Self::arguments(self.resumed.then_some(self.identity.conversation.as_str()))
    }

    fn arguments(conversation: Option<&str>) -> Vec<&str> {
        let mut args = vec![
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--sandbox",
            "--disable-slash-commands",
        ];
        if let Some(id) = conversation {
            args.extend(["--conversation", id])
        }
        args
    }

    /// Evidence for this process only. The host may explicitly test the second
    /// input after a confirmed first turn without advertising reuse beforehand.
    pub fn proven_reuse(&self) -> bool {
        !self.interrupt_requested
            && self.phase == Phase::Idle
            && self.completed >= 2
            && self.line.is_empty()
    }

    /// Last native DONE step in an accepted batch, for host reconciliation.
    /// This is neither a platform event sequence nor a safe retry point.
    pub fn confirmed_step(&self) -> Option<u64> {
        if self.initialized {
            self.identity.last_step
        } else {
            None
        }
    }

    /// Authorize the current binding before projecting this observation.
    pub fn step_reading(&self) -> Option<Item> {
        if matches!(self.phase, Phase::Closed | Phase::Interrupted) {
            return None;
        }
        Some(Item {
            key: "ext.agy.step_index".into(),
            content: Content::Metric {
                value: self.confirmed_step()? as f64,
                unit: "index".into(),
                scope: Scope::Binding,
                source: Measurement::Native,
                window_ms: None,
                label: None,
            },
        })
    }

    /// The native tool list and permission mode do not establish support
    /// for interactive actions. Only a matching init confirms resume.
    pub fn capabilities(&self) -> Offer {
        if !self.initialized || matches!(self.phase, Phase::Closed | Phase::Interrupted) {
            return Offer::support(&[], &[]);
        }
        let mut available = vec!["stream"];
        if self.resumed {
            available.push("resume");
        }
        if self.confirmed_step().is_some() {
            available.push("display");
        }
        Offer::support(
            &available,
            &[
                "approval",
                "input",
                "interrupt",
                "history",
                "nativeCommands",
                "subagents",
                "steer",
                "followUp",
            ],
        )
    }

    /// Encode one previously authorized, recorded submission for a single write.
    pub fn prompt(&mut self, text: &str) -> Result<Zeroizing<Vec<u8>>> {
        if self.interrupt_requested
            || self.phase != Phase::Idle
            || (self.resumed && !self.initialized)
            || !self.line.is_empty()
            || text.trim().is_empty()
        {
            return Err(AgyError::State);
        }
        if text.len() > MAX_TEXT {
            return Err(AgyError::Limit);
        }
        let mut bytes = Zeroizing::new(serde_json::to_vec(
            &json!({"event":"user","message":{"content":text}}),
        )?);
        if bytes.len() >= MAX_FRAME {
            return Err(AgyError::Limit);
        }
        bytes.push(b'\n');
        self.phase = Phase::Sent;
        Ok(bytes)
    }

    /// Accept bounded chunks including partial UTF-8. Any protocol failure
    /// discards observations from this batch and seals the peer.
    pub fn feed(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<StreamEvent>> {
        let previous = (self.initialized, self.identity.last_step);
        let result = self.batch(generation, bytes);
        if result.is_err() {
            // The host never received this batch's events.
            (self.initialized, self.identity.last_step) = previous;
            self.close()
        }
        result
    }
    fn batch(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<StreamEvent>> {
        if matches!(self.phase, Phase::Closed | Phase::Interrupted)
            || generation != self.identity.generation.get()
        {
            return Err(AgyError::State);
        }
        if bytes.len() > MAX_FRAME {
            return Err(AgyError::Limit);
        }
        let mut events = Vec::new();
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if matches!(self.phase, Phase::Closed | Phase::Interrupted)
                || (self.phase == Phase::Idle && self.initialized)
            {
                return Err(AgyError::Protocol);
            }
            if self.line.len() + part.len() > MAX_FRAME {
                return Err(AgyError::Limit);
            }
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let frame = yiwocode_protocol::checked_json(&self.line)?;
                // Wipe this record without revisiting unused capacity after a large frame.
                self.line.as_mut_slice().zeroize();
                self.line.clear();
                self.record(&frame, &mut events)?;
            }
        }
        Ok(events)
    }

    /// Reserve one authorized host interrupt for this live generation. Signal
    /// only the owned CLI and keep draining stdout under a deadline. This
    /// records intent only. On transport failure close without retry.
    pub fn request_interrupt(&mut self, generation: u64) -> Result<()> {
        if generation != self.identity.generation.get()
            || self.interrupt_requested
            || !matches!(
                self.phase,
                Phase::Input | Phase::Output(_) | Phase::Response | Phase::Checkpoint
            )
        {
            return Err(AgyError::State);
        }
        self.interrupt_requested = true;
        Ok(())
    }

    /// After stdout EOF, require both a validated native interruption and
    /// the observed AGY 1.5.30 exit code. Never substitute a signal number.
    /// The selector permits explicit reattachment only, never a replay.
    pub fn finish_interrupted(self, exit_code: i32) -> Result<AgyResume> {
        if self.phase != Phase::Interrupted || exit_code != 1 || !self.line.is_empty() {
            return Err(AgyError::Uncertain);
        }
        Ok(self.identity)
    }

    /// Call on deadline, write error or transport loss. Stop
    /// the owned process and reconcile any outstanding input without retry.
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
        self.coding = None;
        self.line.zeroize();
        self.text.zeroize();
    }

    /// Consume the instance only after stdout EOF and observed process exit.
    pub fn finish(self, successful_exit: bool) -> Result<AgyResume> {
        if !successful_exit
            || self.phase != Phase::Idle
            || self.completed == 0
            || !self.line.is_empty()
        {
            return Err(AgyError::Uncertain);
        }
        Ok(self.identity)
    }
}
