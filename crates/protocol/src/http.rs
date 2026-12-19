//! HTTP v1 JSON bodies. The caller must bound body sizes and supply the route
//! version. Authentication, origin, client binding and grant checks are separate.

mod auth;

use crate::error::ErrorCode;
pub use auth::{
    Authenticated, ChallengeAnswer, ClientKind, CsrfResponse, EnrollRequest, EnrollResponse,
    LoginRequest, LoginResponse, MfaResponse, PasswordRequest, PasswordResponse, ReauthAction,
    ReauthRequest, ReauthResponse, RecoveryCodes, RefreshRequest, RefreshResponse, Restricted,
    SetupStep, TicketResponse, VerifyRequest, VerifyResponse,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The supported HTTP route and error envelope major version.
pub const VERSION: u64 = 1;

/// Failure safe to format without including untrusted fields or parser details.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The selected route or decoded envelope specifies another major version.
    #[error("Unsupported protocol version")]
    UnsupportedVersion,
    /// The body fails JSON decoding or the selected operation contract.
    #[error("Invalid protocol payload")]
    InvalidPayload,
}

impl DecodeError {
    /// Map a rejected request to its public code. Do not blame clients for invalid upstream responses.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::UnsupportedVersion => ErrorCode::VersionUnsupported,
            Self::InvalidPayload => ErrorCode::InvalidArgument,
        }
    }
}

/// Decode a size-limited UTF-8 JSON object for the selected operation.
/// Use the version from the route and the corresponding body type. Bound input
/// before calling. Successful decoding neither authenticates a user nor checks
/// deadlines, grants or the expected client. Protect both input and output.
///
/// A wrong route version returns [DecodeError::UnsupportedVersion]. Invalid
/// bodies return [DecodeError::InvalidPayload]. Authentication bodies do
/// not carry a version property. Use [ErrorEnvelope::decode](crate::error::ErrorEnvelope::decode)
/// for errors. Direct Serde deserialization bypasses object and tag checks.
pub fn decode<T: DeserializeOwned>(path_version: u64, body: &[u8]) -> Result<T, DecodeError> {
    let object = object(path_version, body)?;
    // Internally tagged Serde enums also accept numeric variant indices.
    // Check the JSON tag types before dispatch without buffering other fields.
    #[derive(Deserialize)]
    struct Tags {
        #[serde(default, rename = "state", deserialize_with = "crate::value::present")]
        _state: Option<crate::Text>,
        #[serde(
            default,
            rename = "clientKind",
            deserialize_with = "crate::value::present"
        )]
        _client_kind: Option<crate::Text>,
    }
    serde_json::from_str::<Tags>(object).map_err(|_| DecodeError::InvalidPayload)?;
    // Parser diagnostics can contain rejected field names, values or credentials.
    serde_json::from_str(object).map_err(|_| DecodeError::InvalidPayload)
}

pub(crate) fn object(path_version: u64, body: &[u8]) -> Result<&str, DecodeError> {
    if path_version != VERSION {
        return Err(DecodeError::UnsupportedVersion);
    }
    // Serde structs can also accept positional arrays. HTTP requires named fields.
    if !body.trim_ascii_start().starts_with(b"{") {
        return Err(DecodeError::InvalidPayload);
    }
    std::str::from_utf8(body).map_err(|_| DecodeError::InvalidPayload)
}

/// Public readiness response with no account, path or version details.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Health {
    /// Whether the service reports itself ready.
    pub ready: bool,
}
