//! Host-side RPi 0.1.11 RPC. One instance per authorized process generation.
//! Only public text and terminal observations cross the adapter boundary.
//! A prompt is consumed before exposing its bytes. A failed write, timeout,
//! protocol failure or exit never makes that prompt available again.
mod events;
pub(crate) mod live;
mod readings;
mod resume;
pub use resume::{RpiQuery, RpiResume};

use crate::application::stream::StreamEvent;
use serde_json::{Value, json};
use std::num::NonZeroU64;
use zeroize::Zeroizing;

const MAX_FRAME: usize = 256 * 1024;
const MAX_TEXT: usize = 65536;
type Result<T> = std::result::Result<T, RpiError>;

#[derive(thiserror::Error)]
pub enum RpiError {
    #[error("invalid RPi operation")]
    State,
    #[error("required model unavailable")]
    Model,
    #[error("RPi protocol mismatch")]
    Protocol,
    #[error("RPi frame or output limit exceeded")]
    Limit,
    #[error("invalid RPi JSON")]
    Json(#[from] serde_json::Error),
    #[error("invalid RPi frame")]
    Frame(#[from] yiwocode_protocol::DecodeError),
    #[error("RPi process exited")]
    Exited,
    #[error("RPi delivery result unknown")]
    Unknown,
}

impl std::fmt::Debug for RpiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

#[derive(PartialEq, Eq, Copy, Clone)]
enum Phase {
    Fresh,
    Probe,
    Ready,
    History,
    Prompt,
    Agent,
    Turn,
    Message,
    Streaming,
    Tools,
    Continue,
    TurnEnd,
    AgentEnd,
    Settle,
    AwaitAbort,
    Verify,
    Closed,
}
#[derive(PartialEq, Eq, Copy, Clone)]
enum Outcome {
    Stop,
    Aborted,
    Failed,
}

pub struct Rpi {
    coding: bool,
    cycle: events::Cycle,
    output: Zeroizing<String>,
    generation: NonZeroU64,
    provider: String,
    model: String,
    native: Option<String>,
    negotiated: bool,
    count: Option<usize>,
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    lab_history: bool,
    phase: Phase,
    sequence: u64,
    request: String,
    request_prefix: String,
    images: Zeroizing<Vec<String>>,
    line: Zeroizing<Vec<u8>>,
    text: Zeroizing<String>,
    outcome: Option<Outcome>,
    readings: readings::Readings,
    abort_requested: bool,
    retry_abort: bool,
    abort_ack: bool,
    outstanding: bool,
}

fn identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

impl Rpi {
    /// The trusted host supplies the exact model pair after separate checks
    /// for native login, executable, workspace and profile authorization.
    pub fn new(generation: NonZeroU64, provider: &str, model: &str) -> Result<Self> {
        if !identifier(provider) || !identifier(model) {
            return Err(RpiError::State);
        }
        Ok(Self {
            generation,
            provider: provider.into(),
            model: model.into(),
            native: None,
            negotiated: false,
            coding: false,
            cycle: events::Cycle::default(),
            output: Zeroizing::default(),
            count: None,
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            lab_history: false,
            phase: Phase::Fresh,
            sequence: 0,
            request: String::new(),
            request_prefix: generation.to_string(),
            images: Zeroizing::default(),
            line: Zeroizing::default(),
            text: Zeroizing::default(),
            outcome: None,
            readings: readings::Readings::default(),
            abort_requested: false,
            retry_abort: false,
            abort_ack: false,
            outstanding: false,
        })
    }
    /// On resume, bind the previously authorized identity before probing.
    pub fn resume(mut self, expected: &str) -> Result<Self> {
        if self.phase != Phase::Fresh || self.native.is_some() || !identifier(expected) {
            return Err(RpiError::State);
        }
        self.native = Some(expected.into());
        Ok(self)
    }

    /// Sensitive native identity for host-side binding verification only.
    pub fn native_id(&self) -> Option<&str> {
        self.native.as_deref()
    }
    pub fn history_count(&self) -> Option<usize> {
        self.count
    }
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    pub(crate) fn matches_lab_history(&self, turns: usize) -> bool {
        self.lab_history && self.count == Some(if turns == 0 { 0 } else { 1 + turns * 2 })
    }
    pub(crate) fn can_interrupt(&self) -> bool {
        !self.abort_requested
            && matches!(
                self.phase,
                Phase::Agent
                    | Phase::Turn
                    | Phase::Message
                    | Phase::Streaming
                    | Phase::Tools
                    | Phase::Continue
            )
    }
    pub fn ready(&self) -> bool {
        self.phase == Phase::Ready && self.line.is_empty()
    }
    /// If true on any error, fence the binding and reconcile without retry.
    pub fn outstanding(&self) -> bool {
        self.outstanding
    }

    fn encode(&mut self, kind: &str, message: Option<&str>) -> Result<Zeroizing<Vec<u8>>> {
        self.sequence = self.sequence.checked_add(1).ok_or(RpiError::Limit)?;
        self.request = format!("{}-{}", self.request_prefix, self.sequence);
        Self::frame(&self.request, kind, message, &self.images)
    }
    fn frame(
        id: &str,
        kind: &str,
        message: Option<&str>,
        images: &[String],
    ) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = json!({"id":id,"type":kind});
        if let Some(message) = message {
            v["message"] = json!(message);
            if !images.is_empty() {
                v["images"] = Value::Array(
                    images
                        .iter()
                        .map(|data| json!({"type":"image","mimeType":"image/png","data":data}))
                        .collect(),
                );
            }
        }
        let mut bytes = Zeroizing::new(serde_json::to_vec(&v)?);
        if bytes.len()
            > if images.is_empty() {
                MAX_FRAME
            } else {
                1024 * 1024
            }
        {
            return Err(RpiError::Limit);
        }
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Probe before the first prompt and verify the same identity after
    /// every terminal result. RPC readiness does not prove native login.
    pub fn probe(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        if !matches!(self.phase, Phase::Fresh | Phase::Verify) || !self.line.is_empty() {
            return Err(RpiError::State);
        }
        let bytes = self.encode("get_state", None)?;
        self.phase = Phase::Probe;
        Ok(bytes)
    }

    pub fn history(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        if !self.ready() {
            return Err(RpiError::State);
        }
        let bytes = self.encode("get_messages", None)?;
        self.phase = Phase::History;
        Ok(bytes)
    }

    /// Stage once per attempt. Write only after durable authorization. Never log bytes.
    pub fn prompt(&mut self, message: &str) -> Result<Zeroizing<Vec<u8>>> {
        if !self.ready() || message.is_empty() || message.len() > MAX_TEXT {
            return Err(RpiError::State);
        }
        let bytes = self.encode("prompt", Some(message))?;
        self.phase = Phase::Prompt;
        self.outstanding = true;
        self.outcome = None;
        self.readings = readings::Readings::default();
        self.cycle = events::Cycle::default();
        self.output.clear();
        self.abort_requested = false;
        self.retry_abort = false;
        self.abort_ack = false;
        self.text = Zeroizing::default();
        self.count = None;
        Ok(bytes)
    }

    pub fn interrupt(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        if !self.can_interrupt() {
            return Err(RpiError::State);
        }
        let bytes = self.encode("abort", None)?;
        self.abort_requested = true;
        Ok(bytes)
    }

    /// Feed one bounded stdout read. Any failure seals this instance.
    /// If a batch fails after a prompt, the entire result is uncertain.
    pub fn feed(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<StreamEvent>> {
        let result = self.consume(generation, bytes);
        if result.is_err() {
            self.phase = Phase::Closed;
        }
        result
    }

    fn consume(&mut self, generation: u64, bytes: &[u8]) -> Result<Vec<StreamEvent>> {
        if generation != self.generation.get() || self.phase == Phase::Closed {
            return Err(RpiError::State);
        }
        if bytes.len() > MAX_FRAME {
            return Err(RpiError::Limit);
        }
        let mut events = Vec::new();
        for &b in bytes {
            if b != b'\n' {
                if self.line.len() >= MAX_FRAME {
                    return Err(RpiError::Limit);
                }
                self.line.push(b);
                continue;
            }
            let value = yiwocode_protocol::checked_json(&self.line)?;
            self.line = Zeroizing::default();
            if let Some(event) = self.accept(&value)? {
                events.push(event);
            }
        }
        if self.phase == Phase::Verify {
            self.outstanding = false;
        }
        Ok(events)
    }

    // The supervised transport owns its own bounded, cancellation-safe line
    // buffer. Both paths dispatch only after strict checked_json decoding.
    fn accept(&mut self, value: &Value) -> Result<Option<StreamEvent>> {
        if value["type"] == "response" {
            self.response(value)
        } else {
            self.event(value)
        }
    }

    fn response(&mut self, value: &Value) -> Result<Option<StreamEvent>> {
        if value["id"] != self.request || value["success"] != true {
            return Err(RpiError::Protocol);
        }
        let data = &value["data"];
        match (self.phase, value["command"].as_str()) {
            (Phase::Probe, Some("get_state")) => {
                if data["model"]["provider"] != self.provider || data["model"]["id"] != self.model {
                    return Err(RpiError::Model);
                }
                let id = data["sessionId"]
                    .as_str()
                    .filter(|s| identifier(s))
                    .ok_or(RpiError::Protocol)?;
                if self
                    .native
                    .as_deref()
                    .is_some_and(|previous| previous != id)
                    || data["isStreaming"] != false
                    || data["isCompacting"] != false
                    || data["pendingMessageCount"] != 0
                {
                    return Err(RpiError::Protocol);
                }
                self.native = Some(id.into());
                self.negotiated = true;
                self.phase = Phase::Ready;
            }
            (Phase::History, Some("get_messages")) => {
                let messages = data["messages"].as_array().ok_or(RpiError::Protocol)?;
                self.count = Some(messages.len());
                #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
                {
                    self.lab_history = messages.iter().enumerate().all(|(i, m)| {
                        m["role"]
                            == match i {
                                0 => "system",
                                n if n % 2 == 1 => "user",
                                _ => "assistant",
                            }
                    });
                }
                self.phase = Phase::Ready;
            }
            (Phase::Prompt, Some("prompt")) if data["disposition"] == "started" => {
                self.phase = Phase::Agent
            }
            (_, Some(command))
                if command
                    == (if self.retry_abort {
                        "abort_retry"
                    } else {
                        "abort"
                    })
                    && self.outstanding
                    && self.abort_requested
                    && !self.abort_ack =>
            {
                self.abort_ack = true;
                if self.phase == Phase::AwaitAbort {
                    return self.terminal().map(Some);
                }
            }
            _ => return Err(RpiError::Protocol),
        }
        Ok(None)
    }

    /// Host must verify the exact no-model diagnostic before setting this flag.
    pub fn exited(&mut self, no_models: bool) -> RpiError {
        self.phase = Phase::Closed;
        if self.outstanding {
            RpiError::Unknown
        } else if no_models && !self.negotiated {
            RpiError::Model
        } else {
            RpiError::Exited
        }
    }
}

#[cfg(test)]
mod tests;
