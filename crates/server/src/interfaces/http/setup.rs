//! Restricted CLI and same-origin browser operations. The original login and device stay server-side.
//! Submitted handles are untrusted. The store checks their digest or ID,
//! purpose, version, owner, login and expiry atomically before any effect.

use super::{
    AuthResult, CommandStore, DeviceStore, ManagementStore, Reply, Result, SetupStore, State,
    Transport,
    context::{bytes, hex},
    public,
    response::{cookie, timestamp},
};
use crate::application::login::{
    mfa::{Enrollment, FactorCode},
    step_up::RecentAuth,
};
use crate::{Client, Next, PasswordSession, Purpose};
use hyper::Response;
use serde_json::json;
use std::net::IpAddr;
use yiwocode_protocol::{
    error::ErrorCode::*,
    http::{self, ChallengeAnswer, ReauthAction, ReauthRequest},
};
use zeroize::Zeroizing;

pub(super) fn challenge_id(token: &str) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(token.as_bytes()))
}

pub(super) fn proof(session: &PasswordSession, raw: &str) -> Result<RecentAuth> {
    let (until, secret) = raw.split_once('.').ok_or(AuthRequired)?;
    Ok(RecentAuth {
        scope: session.scope(),
        expires: until.parse().map_err(|_| AuthRequired)?,
        secret: Zeroizing::new(bytes(secret)?),
    })
}

fn decode<T: serde::de::DeserializeOwned>(data: &[u8]) -> Result<T> {
    http::decode(http::VERSION, data).map_err(|_| InvalidArgument)
}

pub(super) fn protected_action(data: &[u8]) -> Result<bool> {
    #[derive(serde::Deserialize)]
    struct Target {
        action: String,
    }
    Ok(matches!(
        decode::<Target>(data)?.action.as_str(),
        "settings" | "role" | "disable" | "revokeDevice"
    ))
}

fn credentials(data: &[u8]) -> Result<(ReauthAction, Zeroizing<String>, Option<FactorCode>)> {
    let (action, password, factor) = match decode(data)? {
        ReauthRequest::Password { action, password } => (action, password, None),
        ReauthRequest::Totp {
            action,
            password,
            code,
        } => (action, password, Some(FactorCode::Totp(code.into_inner()))),
        ReauthRequest::Recovery {
            action,
            password,
            recovery_code,
        } => (
            action,
            password,
            Some(FactorCode::Recovery(recovery_code.into_inner())),
        ),
    };
    if password.as_str().len() > 512 {
        return Err(AuthRequired);
    }
    Ok((action, password.into_inner(), factor))
}

impl<S: DeviceStore + ManagementStore + CommandStore + SetupStore> State<'_, S> {
    pub(super) async fn protected_proof(
        &mut self,
        actor: &PasswordSession,
        listener: std::net::SocketAddr,
        data: &[u8],
        peer: IpAddr,
        verify: impl AsyncFn(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
    ) -> Result<Reply> {
        let (action, password, factor) = credentials(data)?;
        let purpose = match action {
            ReauthAction::Settings if actor.active_admin() => Purpose::Settings,
            ReauthAction::Role if actor.active_admin() => Purpose::Role,
            ReauthAction::Disable if actor.active_admin() => Purpose::Disable,
            ReauthAction::RevokeDevice => Purpose::RevokeDevice,
            _ => return Err(Forbidden),
        };
        self.contexts
            .reserve_proofs((self.flow.clock)().map_err(public)?)?;
        let proof = self
            .flow
            .reauthenticate(actor, actor.binding, peer, purpose, factor, |encoded| {
                verify(encoded, password)
            })
            .await
            .map_err(public)?;
        let response = json!({"action":action, "recentAuth":format!("{}.{}",proof.expires,hex(proof.secret.as_slice())),
                       "expiresAt":timestamp(proof.expires_at())?});
        self.contexts.remember_proofs(listener, proof);
        Ok(Response::new(response.to_string()))
    }

    pub(super) async fn setup(
        &mut self,
        transport: Transport<'_>,
        path: &str,
        data: &[u8],
        peer: IpAddr,
        verify: impl AsyncFn(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
    ) -> Result<Reply> {
        let (client, token) = match transport {
            Transport::Cli(token) => (Client::Cli, token),
            Transport::Web(jar) => {
                let raw = jar.setup.ok_or(AuthRequired)?;
                self.contexts.check(&jar, raw)?;
                (Client::Web, Some(raw))
            }
        };
        let now = (self.flow.clock)().map_err(public)?;
        if path == "auth/mfa" {
            let (id, factor) = match decode(data)? {
                ChallengeAnswer::Totp { challenge_id, code } => {
                    (challenge_id, FactorCode::Totp(code.into_inner()))
                }
                ChallengeAnswer::Recovery {
                    challenge_id,
                    recovery_code,
                } => (
                    challenge_id,
                    FactorCode::Recovery(recovery_code.into_inner()),
                ),
            };
            let handle = match (client, token) {
                (Client::Cli, None) => id.as_str(),
                (Client::Web, Some(raw)) if challenge_id(raw) == id.as_str() => raw,
                _ => return Err(Forbidden),
            };
            let login = self.contexts.setup(handle, client, now)?;
            if login.next() != Next::VerifyMfa {
                return Err(AuthRequired);
            }
            let session = self
                .flow
                .verify_login(login, login.binding, peer, factor)
                .await
                .map_err(public)?;
            self.contexts.end_setup(handle, client, now)?;
            let authenticated = session.next() == Next::Authenticated;
            let mut reply = self.finish_login(session).await?;
            if client == Client::Web && authenticated {
                cookie(&mut reply, "yiwo_setup", "")?;
            }
            return Ok(reply);
        }
        let token = token.ok_or(AuthRequired)?;
        let session = self.contexts.setup(token, client, now)?;
        if session.next() == Next::VerifyMfa {
            return Err(AuthRequired);
        }
        let binding = session.binding;
        let payload = match path {
            "auth/reauth" => {
                let (action, password, factor) = credentials(data)?;
                let purpose = match action {
                    ReauthAction::Password => Purpose::Password,
                    ReauthAction::MfaEnroll => Purpose::MfaEnroll,
                    ReauthAction::Settings
                    | ReauthAction::Role
                    | ReauthAction::Disable
                    | ReauthAction::RevokeDevice => return Err(Forbidden),
                };
                let fresh = self
                    .flow
                    .reauthenticate(session, binding, peer, purpose, factor, |encoded| {
                        verify(encoded, password)
                    })
                    .await
                    .map_err(public)?;
                json!({"action":action, "recentAuth":format!("{}.{}",fresh.expires,hex(fresh.secret.as_slice())),
                       "expiresAt":timestamp(fresh.expires_at())?})
            }
            "auth/password" => {
                let input: http::PasswordRequest = decode(data)?;
                let fresh = proof(session, input.recent_auth.as_str())?;
                self.flow
                    .change_password(
                        session,
                        binding,
                        &fresh,
                        input.new_password.into_inner(),
                        S::replacement,
                    )
                    .await
                    .map_err(public)?;
                self.contexts.end_setup(token, client, now)?;
                json!({"state":"loginRequired"})
            }
            "auth/mfa/enroll" => {
                let input: http::EnrollRequest = decode(data)?;
                let fresh = proof(session, input.recent_auth.as_str())?;
                let mut challenge = self
                    .flow
                    .enroll(session, binding, &fresh)
                    .await
                    .map_err(public)?;
                json!({"challengeId":hex(&challenge.id),"expiresAt":timestamp(challenge.expires_at())?,
                    "provisioningUri":challenge.take_uri().ok_or(StorageUnavailable)?.as_str()})
            }
            "auth/mfa/verify" => {
                let input: http::VerifyRequest = decode(data)?;
                if session.next() != Next::EnrollMfa {
                    return Err(AuthRequired);
                }
                let challenge = Enrollment {
                    scope: session.scope(),
                    id: bytes::<16>(input.challenge_id.as_str())?.to_vec(),
                    uri: Zeroizing::default(),
                    expires: session.expires_at(),
                };
                let codes = self
                    .flow
                    .confirm(session, binding, peer, &challenge, input.code.as_str())
                    .await
                    .map_err(public)?
                    .into_codes();
                self.contexts.end_setup(token, client, now)?;
                json!({"state":"loginRequired","recoveryCodes":codes.iter().map(|s|s.as_str()).collect::<Vec<_>>()})
            }
            _ => return Err(NotFound),
        };
        let mut reply = Response::new(payload.to_string());
        if client == Client::Web && matches!(path, "auth/password" | "auth/mfa/verify") {
            cookie(&mut reply, "yiwo_setup", "")?;
        }
        Ok(reply)
    }
}
