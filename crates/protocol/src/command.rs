//! Shared HTTP and WebSocket command boundary. The authenticated context stays
//! separate from every field supplied by the client.

mod operation;

use crate::json;
use crate::value::MAX_SAFE_INTEGER;
use crate::{DecodeError, Id, VERSION, error::ErrorCode};
pub use operation::{Operation, Part};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Transport metadata from the matched command endpoint or authenticated connection.
#[derive(Clone, Copy)]
pub enum Route<'a> {
    /// POST /api/v1/sessions/{id}/commands.
    Http {
        /// Major version from the matched path.
        version: u64,
        /// Decoded session path segment.
        session_id: &'a str,
        /// Single Idempotency-Key header, if supplied. Reject repeated headers upstream.
        idempotency_key: Option<&'a str>,
    },
    /// A business frame after WebSocket authentication.
    WebSocket {
        /// Major version agreed during the handshake.
        negotiated_version: u64,
    },
}

// Serde flattening can discard unrecognized fields. Decode a closed header
// first and keep dynamic JSON number handling out of versions and revisions.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Incoming {
    version: u64,
    kind: String,
    id: Id,
    session_id: Id,
    expected_revision: u64,
    #[serde(rename = "type")]
    name: String,
    payload: json::Checked<true>,
}

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    version: u64,
    kind: String,
    id: Id,
    session_id: Id,
    expected_revision: u64,
    #[serde(flatten)]
    operation: Operation,
}

/// A structurally valid command plus caller-owned authenticated context.
/// Serialization emits just the v1 envelope. Protect its potentially private contents.
#[derive(Serialize)]
#[serde(transparent)]
pub struct Command<A> {
    #[serde(skip)]
    actor: A,
    envelope: Envelope,
}

impl<A> Command<A> {
    /// Normalize a size-limited JSON body or frame using trusted transport metadata.
    /// Supply the authenticated server, user and device context separately. Callers
    /// must bound bytes first and recheck grants, target ownership, paths, negotiated
    /// parameters and resource state before performing effects.
    ///
    /// A version mismatch returns [DecodeError::UnsupportedVersion]. Malformed
    /// payloads and inconsistent route or request keys return [DecodeError::InvalidPayload].
    pub fn decode(route: Route<'_>, actor: A, body: &[u8]) -> Result<Self, DecodeError> {
        let version = match route {
            Route::Http { version, .. } => version,
            Route::WebSocket { negotiated_version } => negotiated_version,
        };
        if version != VERSION {
            return Err(DecodeError::UnsupportedVersion);
        }
        if !body.trim_ascii_start().starts_with(b"{") {
            return Err(DecodeError::InvalidPayload);
        }
        let input: Incoming =
            serde_json::from_slice(body).map_err(|_| DecodeError::InvalidPayload)?;
        if input.version != version {
            return Err(DecodeError::UnsupportedVersion);
        }
        if input.kind != "command" || input.expected_revision > MAX_SAFE_INTEGER {
            return Err(DecodeError::InvalidPayload);
        }
        if let Route::Http {
            session_id,
            idempotency_key,
            ..
        } = route
            && (session_id != input.session_id.as_str()
                || idempotency_key.is_some_and(|key| key != input.id.as_str()))
        {
            return Err(DecodeError::InvalidPayload);
        }
        let envelope = Envelope {
            version,
            kind: input.kind,
            id: input.id,
            session_id: input.session_id,
            expected_revision: input.expected_revision,
            operation: operation(input.name, input.payload.0)?,
        };
        Ok(Self { actor, envelope })
    }

    /// Borrow the original authenticated context, including device restrictions.
    pub fn actor(&self) -> &A {
        &self.actor
    }

    /// Client request ID, scoped by the authenticated server, user and target session.
    pub fn request_id(&self) -> &Id {
        &self.envelope.id
    }

    /// Target session to authorize.
    pub fn session_id(&self) -> &Id {
        &self.envelope.session_id
    }

    /// Original control revision. Only new commands check it against current state.
    pub fn expected_revision(&self) -> u64 {
        self.envelope.expected_revision
    }

    /// Borrow the typed operation and its input.
    pub fn operation(&self) -> &Operation {
        &self.envelope.operation
    }

    /// Compare a candidate retry after authorizing both operations and verifying
    /// the server, user and device policy. A different key is invalid here.
    /// Changed intent under the same key is an idempotency conflict. Equality
    /// never authorizes replay or returns a receipt.
    pub fn check_retry<B>(&self, candidate: &Command<B>) -> Result<(), ErrorCode> {
        if self.session_id() != candidate.session_id()
            || self.request_id() != candidate.request_id()
        {
            return Err(ErrorCode::InvalidArgument);
        }
        if self.envelope != candidate.envelope {
            return Err(ErrorCode::IdempotencyConflict);
        }
        Ok(())
    }
}

// Serde can accept numeric discriminators and positional arrays for structs.
// Also enforce constraints that depend on the operation or dynamic fields.
fn operation(name: String, payload: Value) -> Result<Operation, DecodeError> {
    if !payload.is_object() {
        return Err(DecodeError::InvalidPayload);
    }
    if let Some(parts) = payload["content"].as_array()
        && (parts.is_empty() || parts.iter().any(|part| {
            !part["type"].is_string()
                || (part["type"] == "line_reference"
                    && (name != "turn.start"
                        || !matches!(
                            (part["startLine"].as_u64(), part["endLine"].as_u64()),
                            (Some(start), Some(end)) if start > 0 && start <= end && end <= 262144
                        )))
                || (part["type"] == "native_command"
                    && (name != "turn.start"
                        || parts.len() != 1
                        || !(part["name"] == "compact" && part.get("argument").is_none()
                            || crate::native::local::Local::part(part).is_some())
                        || payload.get("overrides").is_some()))
                || part["version"].as_str().is_some_and(|v| {
                    v.len() != 64
                        || !v
                            .bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
                || part["path"]
                    .as_str()
                    .is_some_and(|path| !workspace_relative(path))
        }))
    {
        return Err(DecodeError::InvalidPayload);
    }
    if name == "native.action"
        && (!payload["input"]["kind"].is_string()
            || payload["input"]
                .get("arguments")
                .is_some_and(|a| !a.as_str().is_some_and(|s| s.chars().count() <= 4096)))
    {
        return Err(DecodeError::InvalidPayload);
    }
    if name == "dispatch.resolve"
        && (payload["decision"] != "closeWithoutRetry" || payload["acknowledgeRisk"] != true)
    {
        return Err(DecodeError::InvalidPayload);
    }
    if let Some(fields) = payload["overrides"].as_object()
        && fields.keys().any(|key| {
            matches!(
                key.as_str(),
                "actor"
                    | "actorId"
                    | "userId"
                    | "clientKind"
                    | "deviceId"
                    | "deviceName"
                    | "loginId"
                    | "accessToken"
                    | "refreshToken"
                    | "nativeKey"
                    | "nativeSessionId"
                    | "execution"
                    | "provider"
                    | "profileId"
                    | "profileRevision"
                    | "attribution"
                    | "bindingId"
            )
        })
    {
        return Err(DecodeError::InvalidPayload);
    }
    let tagged = serde_json::Map::from_iter([
        ("type".to_owned(), Value::String(name)),
        ("payload".to_owned(), payload),
    ]);
    serde_json::from_value(Value::Object(tagged)).map_err(|_| DecodeError::InvalidPayload)
}

// Lexical check only. The workspace service must resolve links and enforce
// containment and platform-specific restrictions against the actual root.
fn workspace_relative(path: &str) -> bool {
    if path.starts_with(['/', '\\'])
        || path.contains('\0')
        || matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..])
    {
        return false;
    }
    let mut depth = 0usize;
    for segment in path.split(['/', '\\']) {
        match segment {
            "" | "." => (),
            ".." if depth == 0 => return false,
            ".." => depth -= 1,
            _ => depth += 1,
        }
    }
    true
}
