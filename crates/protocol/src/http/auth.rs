//! Closed authentication shapes follow the OpenAPI oneOf branches. No cookies,
//! headers, database rows or provider-specific state belong in these objects.

use super::DecodeError;
use crate::value::{present, string_enum};
use crate::{Id, Text, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Browser token for protecting subsequent requests against CSRF.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CsrfResponse {
    /// Token bound to the browser context.
    pub csrf_token: Text,
}

/// Short-lived ticket for the WebSocket handshake.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TicketResponse {
    /// Secret handshake credential.
    pub ticket: Text,
    /// Expiry time to check against a trusted clock.
    pub expires_at: Timestamp,
}

/// Requested credential transport. Check it against the actual client binding.
#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClientKind {
    /// Browser with cookie-based credentials.
    Web,
    /// Command-line client with explicit credentials.
    Cli,
}

/// Password login attempt. Treat the entire body as sensitive.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginRequest {
    /// Account name supplied by the client.
    pub username: Text,
    /// Current password in plaintext.
    pub password: Text,
    #[serde(deserialize_with = "string_enum")]
    /// Requested credential transport.
    pub client_kind: ClientKind,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    /// Optional display name supplied by the client.
    pub device_name: Option<Text>,
    /// Voluntarily request restricted setup after password verification.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub enroll_mfa: Option<bool>,
}

/// Next state after password verification. Check the client kind before using credentials.
#[derive(Deserialize, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LoginResponse {
    /// A second factor is required to continue.
    Challenge {
        /// Opaque reference to the pending challenge.
        challenge_id: Id,
        /// Expiry time to check against a trusted clock.
        expires_at: Timestamp,
    },
    /// Setup is required before normal access.
    Restricted(Restricted),
    /// A device session is available.
    Authenticated(Authenticated),
}

/// Operation allowed by the restricted setup flow.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupStep {
    /// Change the account password.
    Password,
    /// Enroll a second factor.
    MfaEnroll,
}

/// Temporary credentials that permit only the required setup step.
#[derive(Deserialize, Serialize)]
#[serde(
    tag = "clientKind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Restricted {
    /// Browser with cookie-based credentials.
    Web {
        #[serde(deserialize_with = "string_enum")]
        /// Required setup action.
        next: SetupStep,
        /// Expiry time to check against a trusted clock.
        expires_at: Timestamp,
    },
    /// Command-line client with explicit credentials.
    Cli {
        #[serde(deserialize_with = "string_enum")]
        /// Required setup action.
        next: SetupStep,
        /// Expiry time to check against a trusted clock.
        expires_at: Timestamp,
        /// CLI credential limited to setup.
        setup_token: Text,
    },
}

/// Device session with credentials delivered through cookies or the CLI response.
#[derive(Deserialize, Serialize)]
#[serde(
    tag = "clientKind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Authenticated {
    /// Browser with cookie-based credentials.
    Web {
        /// Identifier of the bound device.
        device_id: Id,
        /// Access credential expiry.
        access_expires_at: Timestamp,
        /// Refresh credential expiry.
        refresh_expires_at: Timestamp,
    },
    /// Command-line client with explicit credentials.
    Cli {
        /// Identifier of the bound device.
        device_id: Id,
        /// Access credential expiry.
        access_expires_at: Timestamp,
        /// Refresh credential expiry.
        refresh_expires_at: Timestamp,
        /// Secret CLI access credential.
        access_token: Text,
        /// Secret CLI refresh credential.
        refresh_token: Text,
    },
}

/// One factor submitted for a pending login challenge.
#[derive(Deserialize, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum ChallengeAnswer {
    /// Use a time-based one-time password.
    Totp {
        /// Opaque reference to the pending challenge.
        challenge_id: Text,
        /// Time-based one-time password.
        code: Text,
    },
    /// Use a single recovery code.
    Recovery {
        /// Opaque reference to the pending challenge.
        challenge_id: Text,
        /// Single-use recovery secret.
        recovery_code: Text,
    },
}

/// Login state after verifying the second factor.
#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum MfaResponse {
    /// Setup is required before normal access.
    Restricted(Restricted),
    /// A device session is available.
    Authenticated(Authenticated),
}

/// Session renewal request. Supply the refresh credential outside the body.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefreshRequest {
    #[serde(deserialize_with = "string_enum")]
    /// Requested credential transport.
    pub client_kind: ClientKind,
}

/// Successful session renewal for the bound device.
#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum RefreshResponse {
    /// A device session is available.
    Authenticated(Authenticated),
}

/// Operation for which fresh proof of identity is required.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReauthAction {
    /// Change the account password.
    Password,
    /// Enroll a second factor.
    MfaEnroll,
    /// Update protected settings.
    Settings,
    /// Replace an account role.
    Role,
    /// Disable an account.
    Disable,
    /// Revoke a single device login.
    RevokeDevice,
}

/// Fresh credentials for one action. The server must enforce the required factors.
#[derive(Deserialize, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum ReauthRequest {
    /// Supply only the current password.
    Password {
        #[serde(deserialize_with = "string_enum")]
        /// Action covered by this proof.
        action: ReauthAction,
        /// Current password in plaintext.
        password: Text,
    },
    /// Use a time-based one-time password.
    Totp {
        #[serde(deserialize_with = "string_enum")]
        /// Action covered by this proof.
        action: ReauthAction,
        /// Current password in plaintext.
        password: Text,
        /// Time-based one-time password.
        code: Text,
    },
    /// Use a single recovery code.
    Recovery {
        #[serde(deserialize_with = "string_enum")]
        /// Action covered by this proof.
        action: ReauthAction,
        /// Current password in plaintext.
        password: Text,
        /// Single-use recovery secret.
        recovery_code: Text,
    },
}

/// Short-lived proof bound to the requested action.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReauthResponse {
    #[serde(deserialize_with = "string_enum")]
    /// Action covered by this proof.
    pub action: ReauthAction,
    /// Secret proof of recent authentication.
    pub recent_auth: Text,
    /// Expiry time to check against a trusted clock.
    pub expires_at: Timestamp,
}

/// Password replacement authorized by recent authentication.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PasswordRequest {
    /// Secret proof of recent authentication.
    pub recent_auth: Text,
    /// Replacement password in plaintext.
    pub new_password: Text,
}

/// State after a successful password change.
#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum PasswordResponse {
    /// Start a new login before continuing.
    LoginRequired {},
}

/// Request to start TOTP enrollment.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnrollRequest {
    /// Secret proof of recent authentication.
    pub recent_auth: Text,
}

/// Pending TOTP enrollment. Protect the provisioning data as a secret.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnrollResponse {
    /// Opaque reference to the pending challenge.
    pub challenge_id: Id,
    /// Provisioning URI containing the TOTP secret.
    pub provisioning_uri: Text,
    /// Expiry time to check against a trusted clock.
    pub expires_at: Timestamp,
}

/// Proof that the pending TOTP secret has been configured.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyRequest {
    /// Opaque reference to the pending challenge.
    pub challenge_id: Text,
    /// Time-based one-time password.
    pub code: Text,
}

/// Nonempty set of distinct secret recovery codes in delivery order.
#[derive(Deserialize, Serialize)]
#[serde(try_from = "Vec<Text>")]
pub struct RecoveryCodes(Vec<Text>);

impl TryFrom<Vec<Text>> for RecoveryCodes {
    type Error = DecodeError;
    fn try_from(values: Vec<Text>) -> Result<Self, Self::Error> {
        let mut unique = HashSet::new();
        if values.is_empty() || !values.iter().all(|v| unique.insert(v.as_str())) {
            return Err(DecodeError::InvalidPayload);
        }
        Ok(Self(values))
    }
}

impl RecoveryCodes {
    /// Take ownership of the codes. Protect all copies and serialized buffers.
    pub fn into_codes(self) -> Vec<Text> {
        self.0
    }
}

/// State after verifying enrollment.
#[derive(Deserialize, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum VerifyResponse {
    /// Start a new login before continuing.
    LoginRequired {
        /// New recovery secrets for secure delivery to the user.
        recovery_codes: RecoveryCodes,
    },
}
