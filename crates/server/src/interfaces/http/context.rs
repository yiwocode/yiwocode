//! Listener-local, bounded browser contexts and restricted password sessions.

use super::{Result, request::Cookies};
use crate::application::login::{SessionScope, step_up::RecentAuth};
use crate::{AccessToken, Binding, Client, PasswordSession};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use yiwocode_protocol::error::ErrorCode::*;
use zeroize::Zeroizing;

const MAX_CONTEXTS: usize = 1024;
const LIFETIME: Duration = Duration::from_secs(300);

pub(super) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| StorageUnavailable)?;
    Ok(bytes)
}

pub(super) fn hex(value: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(value.len() * 2);
    for byte in value {
        result.push(DIGITS[(byte >> 4) as usize] as char);
        result.push(DIGITS[(byte & 15) as usize] as char);
    }
    result
}

pub(super) fn bytes<const N: usize>(value: &str) -> Result<[u8; N]> {
    if value.len() != N * 2
        || !value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(AuthRequired);
    }
    let mut output = [0; N];
    for (i, byte) in output.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).map_err(|_| AuthRequired)?;
    }
    Ok(output)
}

// The prefix is untrusted. The device store checks it against the credential,
// client kind, service, account version and live family on each use.
pub(super) fn access(value: &str, client: Client) -> Result<(Binding, AccessToken)> {
    let (device, token) = value.split_once('.').ok_or(AuthRequired)?;
    Ok((
        Binding {
            client,
            device: bytes(device)?,
        },
        AccessToken(Zeroizing::new(bytes(token)?)),
    ))
}

pub(super) fn refresh(value: &str, client: Client) -> Result<(Binding, crate::RefreshToken)> {
    let (binding, bytes) = access(value, client)?;
    Ok((binding, crate::RefreshToken(bytes.0)))
}

struct Csrf {
    created: Instant,
    token: Zeroizing<String>,
}

#[derive(Default)]
pub(super) struct Contexts {
    csrf: HashMap<[u8; 32], Csrf>,
    proofs: HashMap<(SocketAddr, [u8; 32]), (i64, SessionScope)>,
    pub(super) pending_factors: HashMap<Vec<u8>, crate::application::login::mfa::Enrollment>,
    setup: HashMap<[u8; 32], PasswordSession>,
}

fn scope(host: &str, cookie: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(host)
        .chain_update([0])
        .chain_update(cookie)
        .finalize()
        .into()
}

impl Contexts {
    // Never reconstruct the original issuer or token generation from a new login.
    pub fn reserve_factor(&mut self, now: i64) -> Result<()> {
        self.pending_factors
            .retain(|_, value| value.expires_at() > now);
        if self.pending_factors.len() >= MAX_CONTEXTS {
            return Err(CapacityExceeded);
        }
        Ok(())
    }

    pub fn reserve_proofs(&mut self, now: i64) -> Result<()> {
        self.proofs.retain(|_, (deadline, _)| *deadline > now);
        if self.proofs.len() >= MAX_CONTEXTS {
            return Err(CapacityExceeded);
        }
        Ok(())
    }

    // Use the bound socket, even when the two advertised authorities are identical.
    pub fn remember_proofs(&mut self, listener: SocketAddr, proof: RecentAuth) {
        self.proofs.insert(
            (listener, Sha256::digest(proof.secret.as_slice()).into()),
            (proof.expires, proof.scope),
        );
    }

    pub fn issued_proofs(
        &self,
        listener: SocketAddr,
        proof: &RecentAuth,
        actor: &PasswordSession,
    ) -> bool {
        let key: [u8; 32] = Sha256::digest(proof.secret.as_slice()).into();
        self.proofs
            .get(&(listener, key))
            .is_some_and(|(expires, scope)| *expires == proof.expires && scope.matches(actor))
    }

    pub fn issue(&mut self, host: &str, cookie: &str) -> Result<&str> {
        self.csrf
            .retain(|_, item| item.created.elapsed() < LIFETIME);
        let key = scope(host, cookie);
        if self.csrf.len() >= MAX_CONTEXTS && !self.csrf.contains_key(&key) {
            return Err(CapacityExceeded);
        }
        let item = self.csrf.entry(key).or_insert(Csrf {
            created: Instant::now(),
            token: Zeroizing::new(hex(&random::<32>()?)),
        });
        Ok(&item.token)
    }

    pub fn check(&self, jar: &Cookies<'_>, cookie: &str) -> Result<()> {
        let item = self.csrf.get(&scope(jar.host, cookie)).ok_or(Forbidden)?;
        if item.created.elapsed() >= LIFETIME || jar.csrf != Some(item.token.as_str()) {
            return Err(Forbidden);
        }
        Ok(())
    }

    pub fn forget(&mut self, host: &str, cookie: &str) {
        self.csrf.remove(&scope(host, cookie));
    }

    pub fn check_capacity(&mut self, now: i64) -> Result<()> {
        self.setup.retain(|_, item| item.expires_at() > now);
        if self.setup.len() >= MAX_CONTEXTS {
            return Err(CapacityExceeded);
        }
        Ok(())
    }

    pub fn restrict(&mut self, session: PasswordSession, now: i64) -> Result<String> {
        self.check_capacity(now)?;
        let token = hex(&random::<32>()?);
        self.setup
            .insert(Sha256::digest(token.as_bytes()).into(), session);
        Ok(token)
    }

    pub fn setup(&self, token: &str, client: Client, now: i64) -> Result<&PasswordSession> {
        let key: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let session = self.setup.get(&key).ok_or(AuthRequired)?;
        if session.binding.client != client || session.expires_at() <= now {
            return Err(AuthRequired);
        }
        Ok(session)
    }

    pub fn end_setup(&mut self, token: &str, client: Client, now: i64) -> Result<()> {
        self.setup(token, client, now)?;
        let key: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        self.setup.remove(&key);
        Ok(())
    }
}
