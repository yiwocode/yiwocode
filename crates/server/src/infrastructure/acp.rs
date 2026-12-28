//! Server-side ACP v1 stdio. One local peer and session with serial prompts.
//! No native-agent fallback, file operations, terminal or credential handling.
mod callbacks;
pub(crate) mod live;
mod readings;
mod records;
mod restore;
#[cfg(test)]
mod tests;
mod tools;

use serde_json::{Value, json};
use std::{
    collections::HashSet,
    num::NonZeroU64,
    path::{Component, Path},
    sync::Arc,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, AcpError>;
type Line = Zeroizing<Vec<u8>>;
const MAX_FRAME: usize = 256 * 1024;
const MAX_TEXT: usize = 64 * 1024;

/// Redacted host diagnostics. Do not send native envelopes to clients.
#[derive(thiserror::Error)]
pub enum AcpError {
    #[error("sign in to the approved ACP peer on the agent host")]
    Login,
    #[error("ACP operation denied")]
    Denied,
    #[error("invalid ACP operation")]
    State,
    #[error("invalid ACP record")]
    Protocol,
    #[error("unsupported ACP capability")]
    Unsupported,
    #[error("ACP record or session limit exceeded")]
    Limit,
    #[error("invalid ACP JSON")]
    Json(#[from] yiwocode_protocol::DecodeError),
    #[error("cannot encode ACP request")]
    Encode(#[from] serde_json::Error),
}
impl std::fmt::Debug for AcpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Exact, host-canonicalized local launch tuple. Environment is a reference
/// to a trusted profile revision. It never contains native credentials.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AcpLauncher<'a> {
    pub program: &'a str,
    pub argv: &'a [&'a str],
    pub cwd: &'a str,
    pub environment: &'a str,
}

#[derive(Clone, Copy, Default)]
pub struct AcpFeatures {
    pub history: bool,
    pub embedded: bool,
    pub permission: bool,
    pub cancel: bool,
    /// Host opt-in to v1 context updates. An actual reading is required.
    pub context: bool,
}
impl AcpFeatures {
    fn intersect(self, other: Self) -> Self {
        Self {
            history: self.history && other.history,
            embedded: self.embedded && other.embedded,
            permission: self.permission && other.permission,
            cancel: self.cancel && other.cancel,
            context: self.context && other.context,
        }
    }
}

/// Fresh server authorization facts, never deserialized from either peer.
/// Scope binds principal, device, workspace, binding and policy revision.
/// Session is the exact authorized native target, absent for creation.
#[derive(Clone, Copy)]
pub struct AcpAccess<'a> {
    pub scope: &'a str,
    pub control: bool,
    pub session: Option<&'a str>,
    pub features: AcpFeatures,
}

/// Historical data only. Deduplicate on the host by binding and message ID.
pub struct AcpHistory {
    pub id: String,
    pub user: bool,
    pub text: String,
}

/// Host-only observations. Reply bytes are addressed exclusively to this peer.
pub enum AcpEvent {
    Negotiated(AcpFeatures),
    Ready {
        session: String,
        history: Vec<AcpHistory>,
    },
    Text(String),
    Permission(AcpPermission),
    Reply(Line),
    Completed,
    Interrupted,
    Failed,
}

/// Permission tickets are local to one process and one original request.
pub struct AcpPermission(Arc<Decision>);
struct Decision {
    id: Value,
    reject: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Fresh,
    Initializing,
    Connected,
    Creating,
    Loading,
    Ready,
    Prompt,
    Cancel,
    Settled,
    Closed,
}

// The host must deliberately opt into a peer with no model selection.
// The configuration spelling cannot be a native ID. Hash it unchanged in
// the profile revision so a named model can never inherit this agreement.
#[derive(Clone)]
enum ModelExpectation {
    Named(String),
    NoModel,
}

pub struct Acp {
    expected_model: Option<ModelExpectation>,
    generation: NonZeroU64,
    scope: String,
    cwd: String,
    session: Option<String>,
    features: AcpFeatures,
    phase: Phase,
    pending: Option<Arc<Decision>>,
    seen: HashSet<String>,
    tools: tools::Calls,
    history: Vec<AcpHistory>,
    proof: Option<restore::Proof>,
    peer_load: bool,
    context: Option<(u64, u64)>,
    thought: Option<Zeroizing<String>>,
    remaining: usize,
    records: usize,
    prompt_id: u64,
}

fn identifier(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
fn id(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| identifier(s))
        .ok_or(AcpError::Protocol)
}
fn line(v: Value) -> Result<Line> {
    let mut bytes = Zeroizing::new(serde_json::to_vec(&v)?);
    if bytes.len() >= MAX_FRAME {
        return Err(AcpError::Limit);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn absolute(s: &str) -> bool {
    let path = Path::new(s);
    s.len() <= 4096
        && !s.chars().any(char::is_control)
        && path.is_absolute()
        && !path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
}

impl Acp {
    /// Compare the requested tuple with the immutable administrator-approved
    /// tuple before host launch. The host verifies actual file identities and
    /// scope, freezes argv and performs a final authorization check at dispatch.
    pub fn new(
        generation: NonZeroU64,
        approved: AcpLauncher<'_>,
        requested: AcpLauncher<'_>,
        policy: AcpFeatures,
        access: AcpAccess<'_>,
    ) -> Result<Self> {
        if !access.control
            || !identifier(access.scope)
            || approved != requested
            || !absolute(approved.program)
            || !absolute(approved.cwd)
            || !identifier(approved.environment)
            || approved.argv.len() > 64
            || approved
                .argv
                .iter()
                .any(|s| s.len() > 4096 || s.contains('\0'))
        {
            return Err(AcpError::Denied);
        }
        Ok(Self {
            generation,
            scope: access.scope.into(),
            cwd: approved.cwd.into(),
            session: None,
            expected_model: None,
            features: policy.intersect(access.features),
            phase: Phase::Fresh,
            pending: None,
            seen: HashSet::new(),
            tools: tools::Calls::default(),
            history: Vec::new(),
            proof: None,
            peer_load: false,
            context: None,
            thought: None,
            remaining: MAX_TEXT,
            records: 0,
            prompt_id: 2,
        })
    }

    fn rights(&self, access: AcpAccess<'_>) -> Result<AcpFeatures> {
        if !access.control
            || access.scope != self.scope
            || (self.session.is_some() && self.session.as_deref() != access.session)
        {
            return Err(AcpError::Denied);
        }
        Ok(self.features.intersect(access.features))
    }

    pub fn initialize(&mut self, access: AcpAccess<'_>) -> Result<Line> {
        let features = self.rights(access)?;
        if self.phase != Phase::Fresh {
            return Err(AcpError::State);
        }
        let bytes = line(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}),
        )?;
        self.features = features;
        self.phase = Phase::Initializing;
        Ok(bytes)
    }

    /// Create a session or explicitly load the exact authorized one.
    pub fn open(&mut self, access: AcpAccess<'_>) -> Result<Line> {
        let features = self.rights(access)?;
        if self.phase != Phase::Connected {
            return Err(AcpError::State);
        }
        let mut params = json!({"cwd":self.cwd,"mcpServers":[]});
        let (method, phase) = match access.session {
            Some(target) if features.history && identifier(target) => {
                params["sessionId"] = json!(target);
                ("session/load", Phase::Loading)
            }
            Some(_) => return Err(AcpError::Denied),
            None => ("session/new", Phase::Creating),
        };
        let bytes = line(json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}))?;
        self.session = access.session.map(str::to_owned);
        self.phase = phase;
        Ok(bytes)
    }

    /// Send only explicitly selected, authorized text. No URI dereferencing.
    pub fn prompt(
        &mut self,
        access: AcpAccess<'_>,
        text: &str,
        embedded: Option<&str>,
    ) -> Result<Line> {
        let features = self.rights(access)?;
        if !matches!(self.phase, Phase::Ready | Phase::Settled) || text.trim().is_empty() {
            return Err(AcpError::State);
        }
        if text.len() > MAX_TEXT || embedded.is_some_and(|s| s.len() > MAX_TEXT - text.len()) {
            return Err(AcpError::Limit);
        }
        let mut blocks = vec![json!({"type":"text","text":text})];
        if let Some(selected) = embedded {
            if !features.embedded {
                return Err(AcpError::Denied);
            }
            blocks.push(json!({"type":"resource","resource":{"uri":"urn:yiwocode:selected","mimeType":"text/plain","text":selected}}));
        }
        // Never reuse a request ID on the same transport. Reverse callback IDs
        // and frame limits stay scoped to the process across turns.
        let request = self.prompt_id.checked_add(1).ok_or(AcpError::Limit)?;
        let bytes = line(
            json!({"jsonrpc":"2.0","id":request,"method":"session/prompt","params":{"sessionId":self.session,"prompt":blocks}}),
        )?;
        self.prompt_id = request;
        if self.phase == Phase::Settled {
            self.remaining = MAX_TEXT;
        }
        self.phase = Phase::Prompt;
        Ok(bytes)
    }

    /// Request cancellation without releasing the slot before a terminal result.
    /// The returned batch includes the pending permission cancellation, if any.
    pub fn cancel(&mut self, access: AcpAccess<'_>) -> Result<Line> {
        if !self.rights(access)?.cancel {
            return Err(AcpError::Denied);
        }
        if self.phase != Phase::Prompt {
            return Err(AcpError::State);
        }
        let mut bytes = line(
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}}),
        )?;
        if let Some(r) = &self.pending {
            bytes.extend_from_slice(&callbacks::cancelled(&r.id)?);
        }
        self.phase = Phase::Cancel;
        self.context = None;
        self.pending = None;
        Ok(bytes)
    }
    pub fn settled(&self) -> bool {
        self.phase == Phase::Settled
    }

    /// Seal on peer loss, deadline, revocation or write failure. Reconcile
    /// uncertain effects before new work. Never resend automatically.
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
        self.pending = None;
        self.history.clear();
        self.proof = None;
        self.context = None;
    }
}
