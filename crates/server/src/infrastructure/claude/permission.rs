//! One process-bound, deny-only native permission request.
use super::*;
use sha2::{Digest, Sha256};

// Keep only a fingerprint for comparing parsed tool arguments across frames.
fn fingerprint(input: &Value) -> [u8; 32] {
    let serialized = Zeroizing::new(input.to_string());
    Sha256::digest(serialized.as_bytes()).into()
}

const DENIAL: &str = "Denied by user";

/// Opaque handle. Even matching wire IDs cannot cross process instances.
pub struct ClaudePermission(Arc<String>);
impl PartialEq for ClaudePermission {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ClaudePermission {}

pub(super) struct Tool {
    id: String,
    input: Option<[u8; 32]>,
    ticket: Option<Arc<String>>,
    denied: bool,
}

impl Tool {
    pub(super) fn new(block: &Value) -> Result<Self> {
        if block["name"] != "Write" || !block["input"].as_object().is_some_and(|v| v.is_empty()) {
            return Err(ClaudeError::Unsupported);
        }
        Ok(Self {
            id: identifier(&block["id"])?.into(),
            input: None,
            ticket: None,
            denied: false,
        })
    }
    pub(super) fn confirm(&mut self, block: &Value, input: &str) -> Result<()> {
        let parsed = yiwocode_protocol::checked_json(input.as_bytes())?;
        if !parsed.is_object()
            || block["name"] != "Write"
            || block["id"] != self.id
            || block["input"] != parsed
        {
            return Err(ClaudeError::Protocol);
        }
        self.input = Some(fingerprint(&parsed));
        Ok(())
    }
    pub(super) fn matches(&self, v: &Value, input: &Value) -> bool {
        v["tool_use_id"] == self.id
            && v["tool_name"] == "Write"
            && self.input == Some(fingerprint(input))
    }
    pub(super) fn denied(&self) -> bool {
        self.denied
    }
}

impl Claude {
    pub(super) fn request(&mut self, v: &Value) -> Result<Option<ClaudeEvent>> {
        let req = &v["request"];
        let tool = self.tool.as_mut().ok_or(ClaudeError::Protocol)?;
        if self.phase != Phase::Permission
            || req["subtype"] != "can_use_tool"
            || !tool.matches(req, &req["input"])
        {
            return Err(ClaudeError::Unsupported);
        }
        let id = Arc::new(identifier(&v["request_id"])?.to_owned());
        tool.ticket = Some(id.clone());
        self.phase = Phase::Pending;
        Ok(Some(ClaudeEvent::Permission(ClaudePermission(id))))
    }

    /// Encode a denial once after fresh host authorization. Write it only to
    /// the originating peer. Disconnect on timeout, cancellation or loss.
    pub fn deny(&mut self, ticket: &ClaudePermission) -> Result<Zeroizing<Vec<u8>>> {
        let tool = self.tool.as_ref().ok_or(ClaudeError::State)?;
        if self.phase != Phase::Pending
            || !tool
                .ticket
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, &ticket.0))
        {
            return Err(ClaudeError::State);
        }
        let mut bytes = Zeroizing::new(serde_json::to_vec(&json!({"type":"control_response",
            "response":{"subtype":"success","request_id":ticket.0.as_str(),
            "response":{"behavior":"deny","message":DENIAL,"toolUseID":tool.id}}}))?);
        bytes.push(b'\n');
        self.phase = Phase::Sent;
        Ok(bytes)
    }

    pub(super) fn outcome(&mut self, msg: &Value) -> Result<Option<ClaudeEvent>> {
        let tool = self.tool.as_mut().ok_or(ClaudeError::Protocol)?;
        let [block] = msg["content"]
            .as_array()
            .ok_or(ClaudeError::Protocol)?
            .as_slice()
        else {
            return Err(ClaudeError::Protocol);
        };
        if msg["role"] != "user"
            || block["type"] != "tool_result"
            || block["tool_use_id"] != tool.id
            || block["is_error"] != true
            || block["content"] != DENIAL
        {
            return Err(ClaudeError::Protocol);
        }
        let id = tool.ticket.take().ok_or(ClaudeError::Protocol)?;
        tool.denied = true;
        self.phase = Phase::Ready;
        Ok(Some(ClaudeEvent::Denied(ClaudePermission(id))))
    }
}
