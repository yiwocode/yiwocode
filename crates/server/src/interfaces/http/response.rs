//! Only typed public fields and the selected transport may carry credentials.

use super::{Result, context::hex};
use crate::{Binding, Client, DeviceCredentials, Next};
use hyper::{
    Response, StatusCode,
    header::{HeaderValue, SET_COOKIE},
};
use std::sync::atomic::{AtomicU64, Ordering};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use yiwocode_protocol::{
    Timestamp,
    error::{ErrorCode, ErrorCode::StorageUnavailable, ErrorEnvelope},
    http::{Authenticated, LoginResponse, Restricted, SetupStep},
};

pub(super) type Reply = Response<String>;

pub(super) fn error(code: ErrorCode) -> Reply {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!("trace:{}", NEXT.fetch_add(1, Ordering::Relaxed));
    correlated(code, id)
}

pub(super) fn correlated(code: ErrorCode, id: String) -> Reply {
    let mut reply = Reply::default();
    if let Ok(id) = id.try_into()
        && let Ok(envelope) = ErrorEnvelope::new(id, code)
            .with_retry(false, (code == ErrorCode::RateLimited).then_some(60_000))
        && let Ok(body) = serde_json::to_string(&envelope)
        && let Ok(status) = StatusCode::from_u16(code.status())
    {
        *reply.body_mut() = body;
        *reply.status_mut() = status;
    } else {
        *reply.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    }
    reply
}

// Preserve each cookie's role-specific path and lifetime. The public marker
// must be readable at the page root to verify that offline sign-out worked.
pub(super) fn local_cookies(reply: &mut Reply, label: &str) -> Result<()> {
    for (key, header) in reply.headers_mut() {
        if key != SET_COOKIE {
            continue;
        }
        let raw = header.to_str().map_err(|_| StorageUnavailable)?;
        let scoped = if let Some(rest) = raw.strip_prefix("yiwo_signed_out=") {
            format!("yiwo_signed_out_{label}={rest}")
        } else {
            let (pair, path) = raw.split_once("; Path=/api/v1").ok_or(StorageUnavailable)?;
            format!("{pair}; Path=/local/{label}/api/v1{path}")
        };
        let bytes = zeroize::Zeroizing::new(scoped);
        *header = HeaderValue::from_str(&bytes).map_err(|_| StorageUnavailable)?;
        header.set_sensitive(true);
    }
    Ok(())
}

pub(super) fn secure_cookies(reply: &mut Reply) -> Result<()> {
    for (name, header) in reply.headers_mut() {
        if name == SET_COOKIE {
            let mut bytes = zeroize::Zeroizing::new(header.as_bytes().to_vec());
            bytes.extend_from_slice(b"; Secure");
            *header = HeaderValue::from_bytes(&bytes).map_err(|_| StorageUnavailable)?;
            header.set_sensitive(true);
        }
    }
    Ok(())
}

pub(super) fn cookie(reply: &mut Reply, name: &str, value: &str) -> Result<()> {
    let path = if name == "yiwo_signed_out" {
        "/"
    } else if name == "yiwo_session" {
        "/api/v1"
    } else {
        "/api/v1/auth"
    };
    // Plain HTTP is available only on the local loopback listener.
    let age = if value.is_empty() {
        "; Max-Age=0"
    } else if name == "yiwo_pre" || name == "yiwo_setup" {
        "; Max-Age=300"
    } else if name == "yiwo_refresh" {
        "; Max-Age=34560000"
    } else {
        "; Max-Age=900"
    };
    let mut header = HeaderValue::from_str(&format!(
        "{name}={value}; Path={path}; HttpOnly; SameSite=Strict{age}"
    ))
    .map_err(|_| StorageUnavailable)?;
    header.set_sensitive(true);
    reply.headers_mut().append(SET_COOKIE, header);
    Ok(())
}

pub(super) fn logout(client: Client) -> Result<Reply> {
    let mut reply = Reply::default();
    *reply.status_mut() = StatusCode::NO_CONTENT;
    if client == Client::Web {
        for name in [
            "yiwo_session",
            "yiwo_refresh",
            "yiwo_pre",
            "yiwo_setup",
            "yiwo_signed_out",
        ] {
            cookie(&mut reply, name, "")?;
        }
    }
    Ok(reply)
}

pub(super) fn timestamp(seconds: i64) -> Result<Timestamp> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(|_| StorageUnavailable)?
        .format(&Rfc3339)
        .map_err(|_| StorageUnavailable)?
        .try_into()
        .map_err(|_| StorageUnavailable)
}

fn login(value: LoginResponse) -> Result<Reply> {
    Ok(Response::new(
        serde_json::to_string(&value).map_err(|_| StorageUnavailable)?,
    ))
}

pub(super) fn restricted(client: Client, step: Next, expires: i64, token: String) -> Result<Reply> {
    let next = match step {
        Next::ChangePassword => SetupStep::Password,
        Next::EnrollMfa => SetupStep::MfaEnroll,
        _ => return Err(StorageUnavailable),
    };
    let expires_at = timestamp(expires)?;
    match client {
        Client::Web => {
            let mut reply = login(LoginResponse::Restricted(Restricted::Web {
                next,
                expires_at,
            }))?;
            cookie(&mut reply, "yiwo_setup", &token)?;
            Ok(reply)
        }
        Client::Cli => login(LoginResponse::Restricted(Restricted::Cli {
            next,
            expires_at,
            setup_token: token.try_into().map_err(|_| StorageUnavailable)?,
        })),
    }
}

pub(super) fn authenticated(binding: Binding, pair: DeviceCredentials) -> Result<Reply> {
    let id = hex(&binding.device);
    let access = format!("{id}.{}", hex(&*pair.access.0));
    let refresh = format!("{id}.{}", hex(&*pair.refresh.0));
    let device_id = id.try_into().map_err(|_| StorageUnavailable)?;
    let access_expires_at = timestamp(pair.access_until)?;
    let refresh_expires_at = timestamp(pair.refresh_until)?;
    match binding.client {
        Client::Web => {
            let mut reply = login(LoginResponse::Authenticated(Authenticated::Web {
                device_id,
                access_expires_at,
                refresh_expires_at,
            }))?;
            cookie(&mut reply, "yiwo_session", &access)?;
            cookie(&mut reply, "yiwo_refresh", &refresh)?;
            Ok(reply)
        }
        Client::Cli => login(LoginResponse::Authenticated(Authenticated::Cli {
            device_id,
            access_expires_at,
            refresh_expires_at,
            access_token: access.try_into().map_err(|_| StorageUnavailable)?,
            refresh_token: refresh.try_into().map_err(|_| StorageUnavailable)?,
        })),
    }
}
