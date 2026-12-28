//! Grok Build 1.0.116 local streaming-json. One process per submission.
//! The host verifies the binding, version, permissions and process identity.
pub(crate) mod live;
mod readings;
mod records;
mod tools;
pub use readings::GrokReport;
#[cfg(test)]
mod tests;

use serde_json::Value;
use std::num::NonZeroU64;
use zeroize::{Zeroize, Zeroizing};

type Result<T> = std::result::Result<T, GrokError>;
const MAX_LINE: usize = 256 * 1024;
const MAX_TEXT: usize = 65536;

/// Safe diagnostics. Reconcile uncertain submissions before any new work.
#[derive(thiserror::Error)]
pub enum GrokError {
    #[error("invalid Grok operation or binding")]
    State,
    #[error("invalid Grok stream")]
    Protocol,
    #[error("unsupported Grok interaction")]
    Unsupported,
    #[error("Grok output limit exceeded")]
    Limit,
    #[error("unconfirmed Grok completion")]
    Uncertain,
    #[error("invalid Grok JSON")]
    Json(#[from] yiwocode_protocol::DecodeError),
}

impl std::fmt::Debug for GrokError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Only a successful, complete text turn issues a continuation.
pub enum GrokOutcome {
    Completed { text: String, resume: GrokResume },
    Denied,
    Cancelled,
}

/// Single-use continuation tied to the confirmed local session.
pub struct GrokResume {
    generation: NonZeroU64,
    binding: String,
    cwd: String,
    session: String,
    request: Option<String>,
}

impl GrokResume {
    /// The host must reverify native account, workspace and profile binding.
    pub fn resume(self, generation: NonZeroU64, binding: &str, cwd: &str) -> Result<Grok> {
        if self.generation >= generation || self.binding != binding || self.cwd != cwd {
            return Err(GrokError::State);
        }
        Ok(Grok::from_identity(Self { generation, ..self }))
    }
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

#[derive(PartialEq, Eq)]
enum Phase {
    Fresh,
    Streaming,
    Pending(String),
    Refused,
    End,
    Denied,
    Cancelled,
    InterruptEnd,
    Closed,
}

/// No agent output leaves this adapter until the native session, terminal
/// reason, stdout EOF and process exit have all been reconciled.
pub struct Grok {
    identity: GrokResume,
    resumed: bool,
    live_model: Option<String>,
    rate_limited: bool,
    compactable: bool,
    compact: Option<bool>,
    compact_started: bool,
    tools: Option<Box<tools::Tools>>,
    pending: std::collections::VecDeque<super::coding::Event>,
    phase: Phase,
    line: Zeroizing<Vec<u8>>,
    text: Zeroizing<String>,
    remaining: usize,
    counters: readings::Counters,
}

impl Grok {
    /// Use a fresh UUID allocated by the host for this binding.
    pub fn new(generation: NonZeroU64, binding: &str, cwd: &str, session: &str) -> Result<Self> {
        if !uuid(session)
            || [binding, cwd]
                .iter()
                .any(|s| s.trim().is_empty() || s.len() > 4096 || s.chars().any(char::is_control))
        {
            return Err(GrokError::State);
        }
        Ok(Self::from_identity(GrokResume {
            generation,
            binding: binding.into(),
            cwd: cwd.into(),
            session: session.into(),
            request: None,
        }))
    }
    fn from_identity(identity: GrokResume) -> Self {
        Self {
            live_model: None,
            rate_limited: false,
            compactable: false,
            compact: None,
            compact_started: false,
            tools: None,
            pending: Default::default(),
            resumed: identity.request.is_some(),
            identity,
            phase: Phase::Fresh,
            line: Zeroizing::default(),
            text: Zeroizing::default(),
            remaining: 1024 * 1024,
            counters: Default::default(),
        }
    }
    /// Version-specific argument subset. Additional host enforcement is
    /// required. Never append permissions or select the most recent session.
    pub fn args(&self) -> [&str; 15] {
        [
            "--output-format",
            "streaming-json",
            "--no-memory",
            "--no-subagents",
            "--disable-web-search",
            "--tools",
            "write",
            "--deny",
            "write",
            "--permission-mode",
            "dontAsk",
            "-p",
            "-",
            if self.resumed {
                "--resume"
            } else {
                "--session-id"
            },
            &self.identity.session,
        ]
    }

    /// Write once on stdin after authorization and durable dispatch. Close
    /// stdin immediately. No prompt material in argv.
    pub fn prompt(&mut self, text: &str) -> Result<Zeroizing<Vec<u8>>> {
        if self.phase != Phase::Fresh
            || text.trim().is_empty()
            || text.len() > MAX_TEXT
            || text.contains('\0')
        {
            return Err(GrokError::State);
        }
        let mut bytes = Zeroizing::new(text.as_bytes().to_vec());
        bytes.push(b'\n');
        self.phase = Phase::Streaming;
        Ok(bytes)
    }

    /// Receive stdout only. A malformed batch invalidates all buffered work.
    pub fn feed(&mut self, generation: u64, bytes: &[u8]) -> Result<()> {
        let result = self.batch(generation, bytes);
        if result.is_err() {
            self.close()
        }
        result
    }
    fn batch(&mut self, generation: u64, bytes: &[u8]) -> Result<()> {
        if generation != self.identity.generation.get()
            || matches!(self.phase, Phase::Fresh | Phase::Closed)
        {
            return Err(GrokError::State);
        }
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or(GrokError::Limit)?;
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if matches!(
                self.phase,
                Phase::End | Phase::Denied | Phase::Cancelled | Phase::InterruptEnd
            ) {
                return Err(GrokError::Protocol);
            }
            if self.line.len() + part.len() > MAX_LINE {
                return Err(GrokError::Limit);
            }
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let frame = yiwocode_protocol::checked_json(&self.line)?;
                // Wipe each consumed byte once. Full capacity is wiped on close or drop.
                self.line.as_mut_slice().zeroize();
                self.line.clear();
                self.record(&frame)?;
            }
        }
        Ok(())
    }
    /// Cancel locally or seal on deadline, loss or uncertain write. The host
    /// stops and reaps the peer. This never asserts a native cancellation.
    pub fn close(&mut self) {
        self.line.zeroize();
        self.pending.clear();
        self.tools = None;
        self.text.zeroize();
        self.counters = Default::default();
        self.phase = Phase::Closed;
    }
    /// Consume after stdout EOF and observed process exit. Reject even a
    /// complete end frame on abnormal exit or after local cancellation.
    pub fn finish(self, successful_exit: bool) -> Result<GrokOutcome> {
        Ok(self.finish_report(successful_exit)?.outcome)
    }

    /// Same exit checks as finish, including the process-scoped observation.
    pub fn finish_report(mut self, successful_exit: bool) -> Result<GrokReport> {
        if !successful_exit || !self.line.is_empty() {
            return Err(GrokError::Uncertain);
        }
        let outcome = match self.phase {
            Phase::End => GrokOutcome::Completed {
                text: std::mem::take(&mut self.text),
                resume: self.identity,
            },
            Phase::Denied => GrokOutcome::Denied,
            Phase::Cancelled => GrokOutcome::Cancelled,
            _ => return Err(GrokError::Uncertain),
        };
        Ok(GrokReport {
            outcome,
            counters: self.counters,
        })
    }
}
