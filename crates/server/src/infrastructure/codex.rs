//! Native Codex app-server stdio. One explicit thread and turn per
//! instance. Public replay remains decline-only. The internal live process
//! path requires a separately authorized decision for each one-time reply.
mod items;
pub(crate) mod live;
pub(crate) mod probe;
mod readings;
#[cfg(test)]
mod tests;

use crate::StreamEvent;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU64,
    sync::Arc,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, CodexError>;
const MAX_FRAME: usize = 256 * 1024;
const MAX_TEXT: usize = 65536;

#[derive(Clone, Copy)]
struct Release(&'static str);

impl Release {
    fn verified(version: &str) -> Result<Self> {
        const SUPPORTED: [&str; 2] = ["0.179.0", "0.180.0"];
        SUPPORTED
            .into_iter()
            .find(|v| *v == version)
            .map(Self)
            .ok_or(CodexError::Unsupported)
    }
}

use super::coding::valid_prompt;

/// Failures omit native error payloads and user data. On transport loss
/// the host closes the instance and reconciles any uncertain delivery.
#[derive(thiserror::Error)]
pub enum CodexError {
    #[error("unsupported Codex version or request")]
    Unsupported,
    #[error("invalid Codex operation")]
    State,
    #[error("invalid Codex record")]
    Protocol,
    #[error("Codex record or item limit exceeded")]
    Limit,
    #[error("Codex command rejected")]
    Rejected,
    #[error("invalid Codex JSON")]
    Json(#[from] yiwocode_protocol::DecodeError),
    #[error("cannot encode Codex request")]
    Encode(#[from] serde_json::Error),
}
impl std::fmt::Debug for CodexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Host observations. A decision reply is distinct from native resolution
/// and from the final outcome of the tool.
pub enum CodexEvent {
    Stream(StreamEvent),
    Approval(CodexApproval),
    /// Peer closed the request before this host answered.
    Withdrawn(CodexApproval),
    /// Peer resolved a request after a denial frame was encoded.
    Resolved(CodexApproval),
    /// The matching tool item subsequently finished as declined.
    Declined(CodexApproval),
}

/// Private decision ticket for one exact native request. Do not serialize.
pub struct CodexApproval(Arc<Request>);

impl PartialEq for CodexApproval {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for CodexApproval {}

struct Request {
    id: Value,
    thread: String,
    turn: String,
    item: String,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Phase {
    Fresh,
    Initializing,
    Connected,
    Idle,
    Resuming,
    Ready,
    Starting,
    Active,
    Closed,
}

/// Stateful record adapter. The caller owns authentication, process and
/// binding verification, deadlines, framing, and authorized dispatch.
pub struct Codex {
    release: Release,
    generation: NonZeroU64,
    phase: Phase,
    thread: String,
    turn: String,
    started: bool,
    responded: bool,
    items: HashMap<String, items::Item>,
    seen: HashSet<String>,
    completed: Vec<Option<Zeroizing<[u8; 32]>>>,
    requests: HashSet<String>,
    pending: HashMap<String, Arc<Request>>,
    history: HashMap<String, HashSet<String>>,
    usage: Vec<crate::domain::display::Item>,
    remaining: usize,
}

fn line(value: Value) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(serde_json::to_vec(&value)?);
    if bytes.len() >= MAX_FRAME {
        return Err(CodexError::Limit);
    }
    bytes.push(b'\n');
    Ok(bytes)
}
fn identifier(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

impl Codex {
    /// Require the version independently verified by the host at startup.
    pub fn new(generation: NonZeroU64, version: &str) -> Result<Self> {
        Ok(Self::with_release(generation, Release::verified(version)?))
    }

    fn with_release(generation: NonZeroU64, release: Release) -> Self {
        Self {
            release,
            generation,
            phase: Phase::Fresh,
            thread: String::new(),
            turn: String::new(),
            started: false,
            responded: false,
            items: HashMap::new(),
            seen: HashSet::new(),
            completed: Vec::new(),
            requests: HashSet::new(),
            pending: HashMap::new(),
            history: HashMap::new(),
            usage: Vec::new(),
            remaining: MAX_TEXT,
        }
    }

    /// Start a stable protocol handshake, without experimental capabilities.
    pub fn initialize(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        line(self.initialize_request()?)
    }

    fn initialize_request(&mut self) -> Result<Value> {
        if self.phase != Phase::Fresh {
            return Err(CodexError::State);
        }
        self.phase = Phase::Initializing;
        Ok(
            json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"yiwocode","version":crate::VERSION}}}),
        )
    }

    /// Complete the handshake only after the exact peer version matched.
    pub fn initialized(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        if self.phase != Phase::Connected {
            return Err(CodexError::State);
        }
        self.phase = Phase::Idle;
        line(json!({"method":"initialized"}))
    }

    /// Encode a resume for an authorized thread. Never fall back to creating
    /// another thread, accepting a stronger sandbox or auto-reviewing tools.
    pub fn resume(&mut self, thread: &str) -> Result<Zeroizing<Vec<u8>>> {
        if self.phase != Phase::Idle || !identifier(thread) {
            return Err(CodexError::State);
        }
        self.thread = thread.into();
        self.phase = Phase::Resuming;
        line(
            json!({"id":2,"method":"thread/resume","params":{"threadId":thread,
            "sandbox":"read-only","approvalPolicy":"on-request","approvalsReviewer":"user"}}),
        )
    }

    /// Consume one authorized, durably recorded text dispatch. Write once.
    pub fn start(&mut self, text: &str) -> Result<Zeroizing<Vec<u8>>> {
        if self.phase != Phase::Ready || !valid_prompt(text) {
            return Err(CodexError::State);
        }
        let bytes = line(
            json!({"id":3,"method":"turn/start","params":{"threadId":self.thread,
            "input":[{"type":"text","text":text}],"approvalPolicy":"on-request","approvalsReviewer":"user",
            "sandboxPolicy":{"type":"readOnly","networkAccess":false}}}),
        )?;
        self.phase = Phase::Starting;
        Ok(bytes)
    }

    /// Close on peer exit, loss, cancellation or deadline. Invalidate all
    /// unanswered decisions without writing an implicit response.
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
        self.pending.clear();
        self.items.clear();
        self.completed.clear();
        self.history.clear();
        self.usage.clear();
    }

    /// Decode one bounded, LF-terminated stdout record. The host must cap
    /// buffered input before this call. A failure seals the entire instance.
    pub fn receive(&mut self, generation: u64, record: &[u8]) -> Result<Option<CodexEvent>> {
        let result = self.record(generation, record);
        if result.is_err() {
            self.close()
        }
        result
    }

    fn record(&mut self, generation: u64, record: &[u8]) -> Result<Option<CodexEvent>> {
        if generation != self.generation.get() || matches!(self.phase, Phase::Fresh | Phase::Closed)
        {
            return Err(CodexError::State);
        }
        if record.len() > MAX_FRAME {
            return Err(CodexError::Limit);
        }
        let body = record.strip_suffix(b"\n").ok_or(CodexError::Protocol)?;
        if body.contains(&b'\n') {
            return Err(CodexError::Protocol);
        }
        let frame = yiwocode_protocol::checked_json(body)?;
        let Some(method) = frame.get("method") else {
            return self.response(&frame);
        };
        if frame.get("result").is_some() || frame.get("error").is_some() {
            return Err(CodexError::Protocol);
        }
        let method = method
            .as_str()
            .filter(|m| identifier(m))
            .ok_or(CodexError::Protocol)?;
        let p = &frame["params"];
        if let Some(id) = frame.get("id") {
            return self.approval(id, method, p);
        }
        match method {
            "turn/started" if p["threadId"] == self.thread => self.begin(&p["turn"], false),
            "turn/completed"
            | "thread/tokenUsage/updated"
            | "serverRequest/resolved"
            | "item/started"
            | "item/completed"
            | "item/agentMessage/delta"
                if p["threadId"] == self.thread =>
            {
                self.notify(method, p)
            }
            _ => Ok(None),
        }
    }

    fn response(&mut self, v: &Value) -> Result<Option<CodexEvent>> {
        let expected = match self.phase {
            Phase::Initializing => 1,
            Phase::Resuming => 2,
            Phase::Starting => 3,
            _ => return Err(CodexError::Protocol),
        };
        if v["id"].as_i64() != Some(expected)
            || v.get("result").is_some() == v.get("error").is_some()
        {
            return Err(CodexError::Protocol);
        }
        if let Some(error) = v.get("error") {
            if !error["code"].is_i64() || !error["message"].is_string() {
                return Err(CodexError::Protocol);
            }
            return Err(CodexError::Rejected);
        }
        let result = &v["result"];
        match self.phase {
            Phase::Initializing => {
                if result["userAgent"]
                    .as_str()
                    .and_then(|s| s.split_ascii_whitespace().next())
                    .and_then(|agent| agent.strip_prefix("yiwocode/"))
                    != Some(self.release.0)
                {
                    return Err(CodexError::Unsupported);
                }
                self.phase = Phase::Connected;
            }
            Phase::Resuming => {
                let thread = &result["thread"];
                if thread["id"] != self.thread
                    || thread["status"]["type"] != "idle"
                    || result["approvalPolicy"] != "on-request"
                    || result["approvalsReviewer"] != "user"
                    || result["sandbox"]["type"] != "readOnly"
                    || result["sandbox"]["networkAccess"] != false
                {
                    return Err(CodexError::Protocol);
                }
                self.restore(&thread["turns"])?;
                self.phase = Phase::Ready;
            }
            Phase::Starting => return self.begin(&result["turn"], true),
            _ => return Err(CodexError::State),
        }
        Ok(None)
    }

    fn begin(&mut self, turn: &Value, response: bool) -> Result<Option<CodexEvent>> {
        let id = turn["id"]
            .as_str()
            .filter(|s| identifier(s))
            .ok_or(CodexError::Protocol)?;
        if self.phase != Phase::Starting
            || self.history.contains_key(id)
            || turn["status"] != "inProgress"
            || !turn["items"].as_array().is_some_and(Vec::is_empty)
            || !turn["error"].is_null()
            || (!self.turn.is_empty() && id != self.turn)
            || (if response {
                self.responded
            } else {
                self.started
            })
        {
            return Err(CodexError::Protocol);
        }
        self.turn = id.into();
        self.started |= !response;
        self.responded |= response;
        if self.started && self.responded {
            self.phase = Phase::Active;
            return Ok(Some(CodexEvent::Stream(StreamEvent::TurnStarted)));
        }
        Ok(None)
    }
}
