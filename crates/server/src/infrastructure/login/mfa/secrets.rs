//! Protect TOTP seeds under a host-supplied key. Never persist the provisioning URI.

use super::super::Protection;
use crate::application::login::mfa::RecoveryCodes;
use crate::application::login::{AuthResult, Failure};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use totp_rs::{Builder, Secret};
use zeroize::Zeroizing;

fn random<const N: usize>() -> AuthResult<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0; N]);
    getrandom::fill(bytes.as_mut()).map_err(|e| Failure::Random(Box::new(e)))?;
    Ok(bytes)
}

pub(super) fn generate() -> AuthResult<Secret> {
    Ok(Secret::from(*random::<20>()?))
}

pub(super) fn provision(secret: &Secret, server: &str, user: &str) -> Zeroizing<String> {
    let encoded = Zeroizing::new(secret.to_base32());
    let label: String = user.bytes().map(|b| format!("%{b:02X}")).collect();
    Zeroizing::new(format!(
        "otpauth://totp/YiwoCode:{server}-{label}?secret={}&issuer=YiwoCode&algorithm=SHA1&digits=6&period=30",
        encoded.as_str()
    ))
}

pub(super) fn recovery() -> AuthResult<RecoveryCodes> {
    let mut result = Vec::with_capacity(8);
    for _ in 0..8 {
        let secret = generate()?;
        result.push(Zeroizing::new(secret.to_base32()));
    }
    Ok(RecoveryCodes(result))
}

pub(super) fn check(secret: Secret, code: &str, now: i64) -> AuthResult<Option<i64>> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let totp = Builder::new()
        .with_secret(secret)
        .with_skew(0)
        .build()
        .map_err(|e| Failure::Verification(Box::new(e)))?;
    let time = u64::try_from(now).map_err(|e| Failure::Clock(Box::new(e)))?;
    Ok(totp.check(code, time).and_then(|s| i64::try_from(s).ok()))
}

pub(super) fn seal(protection: &Protection, secret: &Secret, context: &str) -> AuthResult<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new((&*protection.key).into());
    let nonce = *random::<24>()?;
    let encrypted = cipher
        .encrypt(
            &nonce.into(),
            Payload {
                msg: secret.as_bytes(),
                aad: context.as_bytes(),
            },
        )
        .map_err(|e| Failure::Protection(Box::new(e)))?;
    Ok([nonce.as_slice(), encrypted.as_slice()].concat())
}

pub(super) fn open(protection: &Protection, sealed: &[u8], context: &str) -> AuthResult<Secret> {
    if sealed.len() != 60 {
        return Err(Failure::InvalidState);
    }
    let (nonce, encrypted) = sealed.split_at(24);
    let nonce = XNonce::try_from(nonce).map_err(|_| Failure::InvalidState)?;
    let cipher = XChaCha20Poly1305::new((&*protection.key).into());
    let bytes = cipher
        .decrypt(
            &nonce,
            Payload {
                msg: encrypted,
                aad: context.as_bytes(),
            },
        )
        .map_err(|e| Failure::Protection(Box::new(e)))?;
    Ok(Secret::from(bytes))
}
