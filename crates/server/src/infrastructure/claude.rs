//! Native Claude Code 2.1.353 print-mode transcript adapter.
//! The host owns authorization, process identity, timeouts and durable dispatch.
mod blocks;
pub(crate) mod live;
mod permission;
mod readings;
#[cfg(test)]
mod tests;

use crate::StreamEvent;
use blocks::Message;
pub use permission::ClaudePermission;
use permission::Tool;
use serde_json::{Value, json};
use std::{num::NonZeroU64, sync::Arc};
use zeroize::Zeroizing;

const MAX_FRAME: usize = 256 * 1024;
const MAX_TEXT: usize = 64 * 1024;
type Result<T> = std::result::Result<T, ClaudeError>;

/// Safe diagnostics. Never pass native error text or tool inputs to clients.
#[derive(thiserror::Error)]
pub enum ClaudeError {
    #[error("sign in on the agent host with claude auth login")]
    Login,
    #[error("invalid Claude Code operation")]
    State,
    #[error("invalid Claude Code record")]
    Protocol,
    #[error("unsupported Claude Code interaction")]
    Unsupported,
    #[error("Claude Code record or output limit exceeded")]
    Limit,
    #[error("invalid Claude Code JSON")]
    Json(#[from] yiwocode_protocol::DecodeError),
    #[error("cannot encode Claude Code reply")]
    Encode(#[from] serde_json::Error),
}
impl std::fmt::Debug for ClaudeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Host-only events. A tool denial does not settle the overall submission.
pub enum ClaudeEvent {
    Stream(StreamEvent),
    Permission(ClaudePermission),
    Denied(ClaudePermission),
    Written(ClaudePermission),
    Failed(ClaudePermission),
    MissingReminder,
    InvalidMonitorInput,
    InvalidNotebookInput,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Init,
    Ready,
    Message,
    Permission,
    Pending,
    Sent,
    Result,
    Lost,
    Failed,
    Complete,
}

/// One submission with correlated tools and one explicit attempt
/// to reconcile an interrupted text message in a new process generation.
pub struct Claude {
    output: Option<yiwocode_protocol::native::output::Fields>,
    structured: Option<Zeroizing<String>>,
    generation: NonZeroU64,
    session: String,
    phase: Phase,
    resume: bool,
    replay: bool,
    message: Message,
    tool: Option<Tool>,
    waiting: Vec<Tool>,
    settled: Vec<Tool>,
    // Denials belong to one result. Tool IDs must remain unique for
    // the whole process, including a subsequent native wake-up.
    settled_at_result: usize,
    requests: std::collections::HashSet<String>,
    usage: Option<crate::domain::display::usage::Usage>,
    remaining: usize,
}

fn identifier(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or(ClaudeError::Protocol)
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

impl Claude {
    /// Require an authorized session UUID and independently verified login.
    pub fn new(generation: NonZeroU64, session: &str, authenticated: bool) -> Result<Self> {
        if !authenticated {
            return Err(ClaudeError::Login);
        }
        if !uuid(session) {
            return Err(ClaudeError::State);
        }
        Ok(Self {
            output: None,
            structured: None,
            generation,
            session: session.into(),
            phase: Phase::Init,
            resume: false,
            replay: false,
            message: Message::default(),
            tool: None,
            waiting: Vec::new(),
            settled: Vec::new(),
            settled_at_result: 0,
            requests: Default::default(),
            usage: None,
            remaining: MAX_TEXT,
        })
    }

    /// Only the session selector, never a command string or a retry payload.
    pub fn session_args(&self) -> [&str; 2] {
        [
            if self.resume {
                "--resume"
            } else {
                "--session-id"
            },
            &self.session,
        ]
    }

    /// Reconcile a partial message only after verifying the old peer exited,
    /// ownership and binding still match, and the new peer can supply replay.
    /// Never send the previous prompt in order to obtain replay.
    pub fn resume(
        &mut self,
        generation: NonZeroU64,
        session: &str,
        authenticated: bool,
    ) -> Result<()> {
        if !authenticated {
            return Err(ClaudeError::Login);
        }
        if self.phase != Phase::Lost
            || self.resume
            || generation <= self.generation
            || session != self.session
        {
            return Err(ClaudeError::State);
        }
        self.generation = generation;
        self.resume = true;
        self.replay = true;
        self.phase = Phase::Init;
        self.message.rewind();
        Ok(())
    }

    /// Mark peer exit, deadline, or uncertain write. Only interrupted text
    /// can be reconciled here. Outstanding decisions expire immediately.
    pub fn disconnected(&mut self) {
        if matches!(self.phase, Phase::Complete | Phase::Lost) {
            return;
        }
        if self.phase == Phase::Message
            && !self.resume
            && self.message.partial_text()
            && self.tool.as_ref().is_none_or(Tool::denied)
        {
            self.phase = Phase::Lost;
        } else {
            self.fail();
        }
    }

    fn fail(&mut self) {
        self.phase = Phase::Failed;
        self.message = Message::default();
        self.tool = None;
        self.waiting.clear();
        self.settled.clear();
        self.settled_at_result = 0;
    }

    /// Only a confirmed final result can return true.
    pub fn completed(&self) -> bool {
        self.phase == Phase::Complete
    }

    /// Receive one complete LF-terminated stdout record. Bound the upstream
    /// line reader before calling this method. Close the peer on errors.
    pub fn receive(&mut self, generation: u64, bytes: &[u8]) -> Result<Option<ClaudeEvent>> {
        if matches!(self.phase, Phase::Complete | Phase::Failed | Phase::Lost) {
            return Err(ClaudeError::State);
        }
        let result = self.record(generation, bytes);
        if result.is_err() {
            self.fail()
        }
        result
    }

    fn record(&mut self, generation: u64, bytes: &[u8]) -> Result<Option<ClaudeEvent>> {
        if generation != self.generation.get() {
            return Err(ClaudeError::State);
        }
        if bytes.len() > MAX_FRAME {
            return Err(ClaudeError::Limit);
        }
        let body = bytes
            .strip_suffix(b"\n")
            .filter(|b| !b.contains(&b'\n'))
            .ok_or(ClaudeError::Protocol)?;
        let frame = yiwocode_protocol::checked_json(body)?;
        self.accept(&frame)
    }

    fn accept(&mut self, frame: &Value) -> Result<Option<ClaudeEvent>> {
        let kind = identifier(&frame["type"])?;
        if !frame["parent_tool_use_id"].is_null() {
            return Err(ClaudeError::Unsupported);
        }
        if kind == "control_request" && frame.get("session_id").is_none() {
            return self.request(frame);
        }
        if frame["session_id"] != self.session {
            return Err(ClaudeError::Protocol);
        }
        match kind {
            "system" => match frame["subtype"].as_str() {
                Some("init") if self.phase == Phase::Init => {
                    if frame["claude_code_version"] != "2.1.353" {
                        return Err(ClaudeError::Unsupported);
                    }
                    self.phase = Phase::Ready;
                    Ok((!self.resume).then_some(ClaudeEvent::Stream(StreamEvent::TurnStarted)))
                }
                Some("thinking_tokens") if self.phase == Phase::Message => Ok(None),
                Some("status" | "ui_invalidate") => Ok(None),
                _ => Err(ClaudeError::Unsupported),
            },
            "stream_event" => self.stream(&frame["event"]),
            "assistant" if self.phase == Phase::Message && frame.get("error").is_none() => {
                self.message.confirm(&frame["message"], self.tool.as_mut())
            }
            "control_request" => self.request(frame),
            "user" if matches!(self.phase, Phase::Sent | Phase::Permission) => self.outcome(frame),
            "result" if self.phase == Phase::Result => self.result(frame),
            _ => Err(ClaudeError::Unsupported),
        }
    }

    fn result(&mut self, frame: &Value) -> Result<Option<ClaudeEvent>> {
        let denials = frame["permission_denials"]
            .as_array()
            .ok_or(ClaudeError::Protocol)?;
        let mut seen = std::collections::HashSet::new();
        let output = if let Some(fields) = &self.output {
            let value = &frame["structured_output"];
            let raw = frame["result"].as_str().ok_or(ClaudeError::Protocol)?;
            let receipt = self.tool.take().ok_or(ClaudeError::Protocol)?;
            if frame["stop_reason"] != "tool_use"
                || !receipt.confirms_output(value)
                || !fields.accepts(value)
                || raw.len() > 4096
                || yiwocode_protocol::checked_json(raw.as_bytes())? != *value
            {
                return Err(ClaudeError::Protocol);
            }
            Some(Zeroizing::new(value.to_string()))
        } else {
            if frame["stop_reason"] != "end_turn"
                || frame["result"] != self.message.text.as_str()
                || !frame["structured_output"].is_null()
            {
                return Err(ClaudeError::Protocol);
            }
            None
        };
        let current = &self.settled[self.settled_at_result..];
        let correct = self.tool.is_none()
            && self.waiting.is_empty()
            && current.iter().filter(|t| t.denied()).count() == denials.len()
            && denials.iter().all(|d| {
                seen.insert(d["tool_use_id"].as_str())
                    && current.iter().any(|t| t.denied() && t.denial_matches(d))
            });
        if !correct
            || frame["subtype"] != "success"
            || frame["is_error"] != false
            || !frame["api_error_status"].is_null()
            || !frame["error"].is_null()
            || frame["terminal_reason"] != "completed"
        {
            return Err(ClaudeError::Protocol);
        }
        let usage = readings::parse(&frame["usage"])?;
        // A replacement process may only report its own fragment.
        if !self.resume {
            self.usage = usage;
        }
        self.settled_at_result = self.settled.len();
        self.structured = output;
        self.phase = Phase::Complete;
        self.tool = None;
        self.message = Message::default();
        Ok(Some(ClaudeEvent::Stream(StreamEvent::TurnCompleted)))
    }
}
