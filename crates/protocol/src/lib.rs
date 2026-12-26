//! Protocol types shared by the server and Rust clients.

pub mod capabilities;
pub mod command;
pub mod display;
pub mod error;
pub mod events;
pub mod http;
mod json;
pub mod native;
mod value;

pub use json::checked_json;
pub use value::{Id, Text, Timestamp};

use error::ErrorCode;

/// The supported route, handshake and envelope major version.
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
