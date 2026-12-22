//! Authenticated self-service only. Never accept a target user or an external proof.

use super::{
    AuthResult, CommandStore, DeviceStore, ManagementStore, Reply, Result, SetupStore, State,
    context::{bytes, hex},
    public,
    response::{cookie, timestamp},
};
use crate::{Client, FactorCode, PasswordSession, Purpose};
use hyper::Response;
use serde::Deserialize;
use serde_json::json;
use std::net::IpAddr;
use yiwocode_protocol::{Text, error::ErrorCode::*, http};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Change {
    Enroll { password: Text },
    Cancel { challenge_id: Text },
    Verify { challenge_id: Text, code: Text },
    Disable { password: Text, code: Text },
}

impl<S: DeviceStore + ManagementStore + CommandStore + SetupStore> State<'_, S> {
    pub(super) async fn factor(
        &mut self,
        actor: &PasswordSession,
        data: &[u8],
        peer: IpAddr,
        verify: impl AsyncFn(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
    ) -> Result<Reply> {
        if !self.flow.store.factor_support() {
            return Err(Forbidden);
        }
        // Serde also accepts numeric discriminants for internally tagged enums.
        #[derive(Deserialize)]
        struct Target {
            action: Text,
        }
        let Target { action } = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
        if action.as_str().len() > 16 {
            return Err(InvalidArgument);
        }
        let change: Change = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
        let binding = actor.binding;
        let now = (self.flow.clock)().map_err(public)?;
        let payload = match change {
            Change::Enroll { password }
                if !actor.has_factor() && password.as_str().len() <= 512 =>
            {
                self.contexts.reserve_factor(now)?;
                let proof = self
                    .flow
                    .reauthenticate(actor, binding, peer, Purpose::MfaEnroll, None, |encoded| {
                        verify(encoded, password.into_inner())
                    })
                    .await
                    .map_err(public)?;
                let mut pending = self
                    .flow
                    .enroll(actor, binding, &proof)
                    .await
                    .map_err(public)?;
                let uri = pending.take_uri().ok_or(StorageUnavailable)?;
                let result = json!({"challengeId":hex(&pending.id),"expiresAt":timestamp(pending.expires_at())?,"provisioningUri":uri.as_str()});
                self.contexts
                    .pending_factors
                    .insert(actor.login_id.clone(), pending);
                return Ok(Response::new(result.to_string()));
            }
            Change::Cancel { challenge_id } => {
                let id = bytes::<16>(challenge_id.as_str())?;
                let pending = self
                    .contexts
                    .pending_factors
                    .get(&actor.login_id)
                    .ok_or(AuthRequired)?;
                if pending.id != id || !pending.scope.matches(actor) {
                    return Err(AuthRequired);
                }
                self.contexts.pending_factors.remove(&actor.login_id);
                return Ok(Response::new(json!({"state":"cancelled"}).to_string()));
            }
            Change::Verify { challenge_id, code } if !actor.has_factor() => {
                let pending = self
                    .contexts
                    .pending_factors
                    .get(&actor.login_id)
                    .ok_or(AuthRequired)?;
                if pending.id != bytes::<16>(challenge_id.as_str())?
                    || pending.expires_at() <= now
                    || !pending.scope.matches(actor)
                {
                    return Err(AuthRequired);
                }
                let codes = self
                    .flow
                    .confirm(actor, binding, peer, pending, code.as_str())
                    .await
                    .map_err(public)?
                    .into_codes();
                json!({"state":"loginRequired","recoveryCodes":codes.iter().map(|s|s.as_str()).collect::<Vec<_>>()})
            }
            Change::Disable { password, code }
                if actor.has_factor() && password.as_str().len() <= 512 =>
            {
                let factor = if code.as_str().len() == 6 {
                    FactorCode::Totp(code.into_inner())
                } else {
                    FactorCode::Recovery(code.into_inner())
                };
                self.flow
                    .disable_factor(actor, peer, factor, |encoded| {
                        verify(encoded, password.into_inner())
                    })
                    .await
                    .map_err(public)?;
                json!({"state":"loginRequired"})
            }
            _ => return Err(InvalidArgument),
        };
        self.contexts.pending_factors.remove(&actor.login_id);
        let mut reply = Response::new(payload.to_string());
        if binding.client == Client::Web {
            cookie(&mut reply, "yiwo_session", "")?;
            cookie(&mut reply, "yiwo_refresh", "")?;
        }
        Ok(reply)
    }
}
