//! Public errors carry a trusted correlation ID and fixed, localizable semantics.
//! Raw provider, storage and parser diagnostics are never message inputs.

use crate::http::{self, DecodeError};
use crate::value::{present, string_enum};
use crate::{Id, Text};
use serde::{Deserialize, Serialize, Serializer};

const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Stable wire codes for public recovery decisions. Do not branch on message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// A request field or body is invalid.
    InvalidArgument,
    /// The requested capability is unavailable.
    UnsupportedCapability,
    /// Authentication is required.
    AuthRequired,
    /// The device login was revoked. Stop refreshing.
    DeviceRevoked,
    /// Access was denied.
    Forbidden,
    /// The resource is absent or hidden.
    NotFound,
    /// The visible resource version changed.
    Conflict,
    /// The session cannot accept this operation now.
    SessionBusy,
    /// The active binding changed. Recheck the target.
    BindingChanged,
    /// The same request ID was used for a different operation.
    IdempotencyConflict,
    /// Resume from a new snapshot.
    CursorExpired,
    /// Obtain a fresh preview and confirmation.
    PreviewExpired,
    /// Check the operation result before issuing another request.
    ReceiptExpired,
    /// Reduce the payload before resubmitting.
    PayloadTooLarge,
    /// Choose a compatible major version.
    VersionUnsupported,
    /// The request rate exceeds the current allowance.
    RateLimited,
    /// The service cannot accept more work.
    CapacityExceeded,
    /// The provider request failed. Check dispatch state.
    ProviderFailure,
    /// Provider access requires authentication on the host.
    ProviderAuthRequired,
    /// Storage is unavailable. Verify the write outcome.
    StorageUnavailable,
    /// The operation may have taken effect. Never retry automatically.
    OutcomeUnknown,
}

impl ErrorCode {
    /// Return the HTTP status associated with this code.
    pub fn status(self) -> u16 {
        use ErrorCode::*;
        match self {
            InvalidArgument => 400,
            UnsupportedCapability => 422,
            AuthRequired | DeviceRevoked => 401,
            Forbidden => 403,
            NotFound => 404,
            Conflict | SessionBusy | BindingChanged | IdempotencyConflict => 409,
            CursorExpired | PreviewExpired | ReceiptExpired => 410,
            PayloadTooLarge => 413,
            VersionUnsupported => 426,
            RateLimited | CapacityExceeded => 429,
            ProviderFailure | ProviderAuthRequired => 502,
            StorageUnavailable => 503,
            OutcomeUnknown => 504,
        }
    }

    /// Return static, sanitized English text. Clients can localize by code.
    pub fn message(self) -> &'static str {
        use ErrorCode::*;
        match self {
            InvalidArgument => "Invalid request.",
            UnsupportedCapability => "Unsupported capability.",
            AuthRequired => "Authentication required.",
            DeviceRevoked => "Device access revoked.",
            Forbidden => "Access denied.",
            NotFound => "Resource not found.",
            Conflict => "Resource changed.",
            SessionBusy => "Session busy.",
            BindingChanged => "Session binding changed.",
            IdempotencyConflict => "Request ID already used.",
            CursorExpired => "Request a new snapshot.",
            PreviewExpired => "Request a new preview.",
            ReceiptExpired => "Receipt expired. Check the operation result.",
            PayloadTooLarge => "Request too large.",
            VersionUnsupported => "Unsupported protocol version.",
            RateLimited => "Rate limit reached.",
            CapacityExceeded => "Service capacity reached.",
            ProviderFailure => "Provider request failed.",
            ProviderAuthRequired => "Provider authentication required.",
            StorageUnavailable => "Storage unavailable.",
            OutcomeUnknown => "Operation outcome unknown. Verify before retrying.",
        }
    }
}

/// The caller supplies a server-generated or validated request ID. Never use
/// credentials, error details or an unparsed request as the correlation ID.
pub struct ErrorEnvelope {
    request_id: Id,
    code: ErrorCode,
    retryable: bool,
    retry_after_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Incoming {
    version: u64,
    kind: String,
    request_id: Id,
    #[serde(deserialize_with = "string_enum")]
    code: ErrorCode,
    #[serde(rename = "message")]
    _message: Text,
    retryable: bool,
    #[serde(default, deserialize_with = "present")]
    retry_after_ms: Option<u64>,
}

impl ErrorEnvelope {
    /// Create a non-retryable response with a trusted, non-secret correlation ID.
    pub fn new(request_id: Id, code: ErrorCode) -> Self {
        Self {
            request_id,
            code,
            retryable: false,
            retry_after_ms: None,
        }
    }

    /// Set a retry hint. Reject unsafe integers and retryable unknown outcomes.
    /// A delay alone never authorizes replay of an operation.
    pub fn with_retry(
        mut self,
        retryable: bool,
        after_ms: Option<u64>,
    ) -> Result<Self, DecodeError> {
        if after_ms.is_some_and(|n| n > MAX_SAFE_INTEGER)
            || (retryable && self.code == ErrorCode::OutcomeUnknown)
        {
            return Err(DecodeError::InvalidPayload);
        }
        self.retryable = retryable;
        self.retry_after_ms = after_ms;
        Ok(self)
    }

    /// Decode a bounded response and discard the remote message and extensions.
    /// Reject unsupported versions, unknown codes and invalid retry metadata.
    /// Verify the request ID against the outstanding request before acting on it.
    /// A failure never grants permission to retry.
    pub fn decode(path_version: u64, body: &[u8]) -> Result<Self, DecodeError> {
        let raw: Incoming = serde_json::from_str(http::object(path_version, body)?)
            .map_err(|_| DecodeError::InvalidPayload)?;
        if raw.version != http::VERSION {
            return Err(DecodeError::UnsupportedVersion);
        }
        if raw.kind != "error" {
            return Err(DecodeError::InvalidPayload);
        }
        Self::new(raw.request_id, raw.code).with_retry(raw.retryable, raw.retry_after_ms)
    }

    /// Borrow the correlation ID. Treat remote IDs as untrusted until matched.
    pub fn request_id(&self) -> &Id {
        &self.request_id
    }
    /// Return the stable recovery code for this error.
    pub fn code(&self) -> ErrorCode {
        self.code
    }
    /// Return the retry hint. Recheck idempotency, original ID and authority first.
    pub fn retryable(&self) -> bool {
        self.retryable
    }
    /// Return the suggested delay in milliseconds, including explicit zero.
    pub fn retry_after_ms(&self) -> Option<u64> {
        self.retry_after_ms
    }
}

impl Serialize for ErrorEnvelope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut fields = serializer.serialize_map(None)?;
        fields.serialize_entry("version", &http::VERSION)?;
        fields.serialize_entry("kind", "error")?;
        fields.serialize_entry("requestId", &self.request_id)?;
        fields.serialize_entry("code", &self.code)?;
        fields.serialize_entry("message", self.code.message())?;
        fields.serialize_entry("retryable", &self.retryable)?;
        if let Some(delay) = self.retry_after_ms {
            fields.serialize_entry("retryAfterMs", &delay)?;
        }
        fields.end()
    }
}
