//! Pi 1.10.0 native JSONL. One authorized submission per adapter instance.
//! Keep command disposition separate from extension responses and settlement.
mod dialogs;
mod events;
pub(super) mod extensions;
pub(crate) mod live;
mod readings;
pub use extensions::PiExtensions;
mod steer;
pub use steer::{SteerResult, SteerTarget};
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_steer;

use crate::StreamEvent;
pub use dialogs::{DialogKind, PiDialog, Reply};
use serde_json::{Value, json};
use std::{collections::HashSet, num::NonZeroU64};
use zeroize::{Zeroize, Zeroizing};

const MAX_FRAME: usize = 256 * 1024;
const MAX_TEXT: usize = 64 * 1024;
type Result<T> = std::result::Result<T, PiError>;

/// Redacted adapter failures. Stop the peer and reconcile outstanding
/// actions on a failed read, timeout, uncertain write or protocol error.
#[derive(thiserror::Error)]
pub enum PiError {
    #[error("uncertain Pi steer write")]
    SteerWrite(#[source] std::io::Error),
    #[error("invalid Pi operation")]
    State,
    #[error("invalid Pi record")]
    Protocol,
    #[error("unsupported Pi interaction")]
    Unsupported,
    #[error("Pi record or output limit exceeded")]
    Limit,
    #[error("invalid Pi JSON")]
    Json(#[from] yiwocode_protocol::DecodeError),
    #[error("cannot encode Pi request")]
    Encode(#[from] serde_json::Error),
}
impl std::fmt::Debug for PiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// How Pi should handle a prompt if it is already streaming.
pub enum Route {
    Direct,
    /// Retained for callers migrating to Pi::steer. Always rejected.
    Steer,
    /// Retained for compatibility. Raw Pi cannot attribute completion.
    FollowUp,
}

/// Native acceptance never proves delivery of a model result. Queued work
/// belongs to Pi, handled work did not start a run for this submission.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Started,
    Queued,
    Handled,
}

/// Host-only observations. Never serialize raw extension state to a client.
pub enum PiEvent {
    Steer(SteerResult),
    Accepted(Disposition),
    Rejected,
    Dialog(PiDialog),
    Stream(StreamEvent),
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Phase {
    Fresh,
    Preflight,
    Agent,
    Turn,
    FirstMessage,
    System([u8; 32]),
    Message,
    Streaming,
    TurnEnd,
    AgentEnd,
    Settle,
    Detached,
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Completed,
    Aborted,
    Failed,
}

/// Bounded single-run adapter. The host owns process identity, current
/// authorization, timeouts, durable dispatch and cleanup. Do not reuse a
/// generation, route frames between peers or log command bytes.
pub struct Pi {
    extensions: extensions::Entries,
    readings: readings::Readings,
    steering: Option<steer::Steering>,
    generation: NonZeroU64,
    phase: Phase,
    line: Zeroizing<Vec<u8>>,
    text: Zeroizing<String>,
    remaining_output: usize,
    assistant: Option<(String, String)>,
    outcome: Option<Outcome>,
    pending: Option<PiDialog>,
    seen: HashSet<String>,
    aborting: bool,
    abort_ack: bool,
    settled: bool,
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT && !text.trim_start().starts_with('/')
}

fn line(value: Value) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(serde_json::to_vec(&value)?);
    if bytes.len() >= MAX_FRAME {
        return Err(PiError::Limit);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

impl Pi {
    /// Create a fresh parser for a host-verified process generation.
    pub fn new(generation: NonZeroU64) -> Self {
        Self {
            extensions: extensions::Entries::default(),
            readings: readings::Readings::default(),
            steering: None,
            generation,
            phase: Phase::Fresh,
            line: Zeroizing::default(),
            text: Zeroizing::default(),
            remaining_output: MAX_TEXT,
            assistant: None,
            outcome: None,
            pending: None,
            seen: HashSet::new(),
            aborting: false,
            abort_ack: false,
            settled: false,
        }
    }

    /// Consume one dispatch after the host has authorized it. Never recreate
    /// a platform action after native queue acceptance or an ambiguous write.
    pub fn prompt(&mut self, text: &str, route: Route) -> Result<Zeroizing<Vec<u8>>> {
        if self.phase != Phase::Fresh || !valid_text(text) {
            return Err(PiError::State);
        }
        let request = json!({"type":"prompt","id":format!("{}-1",self.generation),"message":text});
        match route {
            Route::Direct => (),
            Route::Steer | Route::FollowUp => return Err(PiError::Unsupported),
        }
        let bytes = line(request)?;
        self.phase = Phase::Preflight;
        Ok(bytes)
    }

    /// Invalidate an open dialog before aborting. Write the entire returned
    /// batch once. This cannot clear an independently owned native queue.
    pub fn abort(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        self.abort_at(std::time::Instant::now())
    }

    fn abort_at(&mut self, now: std::time::Instant) -> Result<Zeroizing<Vec<u8>>> {
        if self
            .pending
            .as_ref()
            .is_some_and(|dialog| now >= dialog.deadline())
        {
            self.close();
            return Err(PiError::State);
        }
        if self.aborting
            || self.readings.busy()
            || matches!(self.phase, Phase::Fresh | Phase::Closed | Phase::Detached)
            || !self.line.is_empty()
        {
            return Err(PiError::State);
        }
        let mut bytes = Zeroizing::new(Vec::new());
        if let Some(pending) = &self.pending {
            bytes.extend_from_slice(&pending.encode(Reply::Cancel)?);
        }
        bytes.extend_from_slice(&line(
            json!({"type":"abort","id":format!("{}-2",self.generation)}),
        )?);
        self.pending = None;
        self.aborting = true;
        self.extensions = extensions::Entries::default();
        Ok(bytes)
    }

    /// Close on process exit, deadline or transport loss. No retry or
    /// synthetic completion. An unfinished dispatch needs reconciliation.
    pub fn close(&mut self) {
        self.extensions = extensions::Entries::default();
        self.readings = readings::Readings::default();
        self.phase = Phase::Closed;
        self.pending = None;
        self.line.zeroize();
        self.text.zeroize();
    }

    /// Accept only this process's stdout. A failed batch discards every
    /// observation in the batch and invalidates its outstanding dialog.
    pub fn feed(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<PiEvent>> {
        let result = self.consume(generation, bytes);
        if result.is_err() {
            self.close()
        }
        result
    }
    fn consume(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<PiEvent>> {
        if generation != self.generation.get() || matches!(self.phase, Phase::Fresh | Phase::Closed)
        {
            return Err(PiError::State);
        }
        if bytes.len() > MAX_FRAME {
            return Err(PiError::Limit);
        }
        let mut events = Vec::new();
        for &byte in bytes {
            if self.phase == Phase::Closed {
                return Err(PiError::Protocol);
            }
            if byte != b'\n' {
                if self.line.len() >= MAX_FRAME {
                    return Err(PiError::Limit);
                }
                self.line.push(byte);
                continue;
            }
            let frame = yiwocode_protocol::checked_json(&self.line)?;
            // Wipe this record without revisiting unused capacity after a large frame.
            self.line.as_mut_slice().zeroize();
            self.line.clear();
            let kind = frame["type"].as_str().ok_or(PiError::Protocol)?;
            let event = match kind {
                "queue_update" => {
                    self.readings.queue(&frame)?;
                    None
                }
                _ if self.phase == Phase::Detached => return Err(PiError::Protocol),
                "compaction_start" | "compaction_end" => {
                    self.compression(kind, &frame)?;
                    None
                }
                _ if self.readings.busy() => return Err(PiError::Protocol),
                "extension_ui_request" => self.inquiry(&frame)?,
                "response" => self.response(&frame)?,
                _ if self.pending.is_some() => return Err(PiError::Protocol),
                _ => self.event(kind, &frame)?.map(PiEvent::Stream),
            };
            if let Some(event) = event {
                events.push(event)
            }
        }
        Ok(events)
    }

    fn response(&mut self, v: &Value) -> Result<Option<PiEvent>> {
        // The native input hook may have expired before our local deadline.
        // A receipt cannot leave a preflight question actionable.
        if self.pending.is_some() || v["success"] == true && v.get("error").is_some() {
            return Err(PiError::Protocol);
        }
        if v["command"] == "steer" {
            return self.steer_response(v);
        }
        if self.aborting
            && !self.abort_ack
            && v["id"] == format!("{}-2", self.generation)
            && v["command"] == "abort"
            && v.get("data").is_none()
            && v["success"] == true
        {
            self.abort_ack = true;
            if self.phase == Phase::Preflight {
                self.close();
                return Ok(None);
            }
            return Ok(self.finish().map(PiEvent::Stream));
        }
        if self.phase != Phase::Preflight
            || v["id"] != format!("{}-1", self.generation)
            || v["command"] != "prompt"
        {
            return Err(PiError::Protocol);
        }
        if v["success"] == false {
            if v.get("data").is_some() || !v["error"].is_string() {
                return Err(PiError::Protocol);
            }
            self.close();
            return Ok(Some(PiEvent::Rejected));
        }
        if v["success"] != true {
            return Err(PiError::Protocol);
        }
        let disposition = match v["data"]["disposition"].as_str() {
            Some("started") => {
                self.phase = Phase::Agent;
                Disposition::Started
            }
            Some("queued") => {
                let queue = self.readings.counts;
                self.close();
                self.readings.counts = queue;
                self.phase = Phase::Detached;
                Disposition::Queued
            }
            Some("handled") => {
                self.close();
                self.phase = Phase::Detached;
                Disposition::Handled
            }
            _ => return Err(PiError::Protocol),
        };
        Ok(Some(PiEvent::Accepted(disposition)))
    }
}
