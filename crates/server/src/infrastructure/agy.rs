//! Local AGY 1.5.30 NDJSON projection. Exactly one outstanding input.
//! The host verifies executable, local profile, credentials and workspace,
//! holds the writer lease and reauthorizes each durable dispatch.
mod records;
#[cfg(test)]
mod tests;

use crate::StreamEvent;
use serde_json::{Value, json};
use std::num::NonZeroU64;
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
    Closed,
}

/// Single-use conversation selector obtained after confirmed turns and exit.
pub struct AgyResume {
    generation: NonZeroU64,
    binding: String,
    cwd: String,
    conversation: String,
    last_step: Option<u64>,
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
    line: Zeroizing<Vec<u8>>,
    text: Zeroizing<String>,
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
            line: Zeroizing::default(),
            text: Zeroizing::default(),
        }
    }

    /// Process arguments only. No prompt, implicit continuation or remote route.
    pub fn args(&self) -> Vec<&str> {
        let mut args = vec![
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--sandbox",
            "--disable-slash-commands",
        ];
        if self.resumed {
            args.extend(["--conversation", self.identity.conversation.as_str()])
        }
        args
    }

    /// Evidence for this process only. The host may explicitly test the second
    /// input after a confirmed first turn without advertising reuse beforehand.
    pub fn proven_reuse(&self) -> bool {
        self.phase == Phase::Idle && self.completed >= 2 && self.line.is_empty()
    }

    /// Encode one previously authorized, recorded submission for a single write.
    pub fn prompt(&mut self, text: &str) -> Result<Zeroizing<Vec<u8>>> {
        if self.phase != Phase::Idle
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
        let result = self.batch(generation, bytes);
        if result.is_err() {
            self.close()
        }
        result
    }
    fn batch(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<StreamEvent>> {
        if self.phase == Phase::Closed || generation != self.identity.generation.get() {
            return Err(AgyError::State);
        }
        if bytes.len() > MAX_FRAME {
            return Err(AgyError::Limit);
        }
        let mut events = Vec::new();
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if self.phase == Phase::Closed || (self.phase == Phase::Idle && self.initialized) {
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

    /// Call on cancellation, deadline, write error or transport loss. Stop
    /// the owned process and reconcile any outstanding input without retry.
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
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
