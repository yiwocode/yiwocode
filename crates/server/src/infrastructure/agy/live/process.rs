//! Native executable and login checks never take a client-supplied path or command.
use super::{Error, Result};
use crate::{
    domain::native::{Model, Probe, Status},
    infrastructure::supervisor::{Owned, Permit},
};
use std::{
    env, io,
    path::Path,
    process::{Command, Stdio},
    sync::OnceLock,
    time::Duration,
};
use tokio::{io::AsyncReadExt, sync::Semaphore, time::timeout};
use zeroize::Zeroizing;

const VERSION: &str = "1.5.30";

pub(super) fn commands() -> Result<[Command; 3]> {
    let search = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = env::split_paths(&search)
        .filter(|d| d.is_absolute())
        .collect();
    let name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let mut program = None;
    for dir in &dirs {
        let file = dir.join(name);
        match file.metadata() {
            Ok(meta) if meta.is_file() => {
                program = Some(file);
                break;
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    let program = program.ok_or(Error::Missing)?;
    let build = || -> Result<Command> {
        let mut cmd = Command::new(&program);
        cmd.current_dir(program.ancestors().last().ok_or(Error::Identity)?)
            .env_clear()
            .env("PATH", env::join_paths(&dirs).map_err(io::Error::other)?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "HOME",
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "TMPDIR",
        ] {
            if let Some(value) = env::var_os(key) {
                if !Path::new(&value).is_absolute() {
                    return Err(Error::Identity);
                }
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    };
    Ok([build()?, build()?, build()?])
}

async fn inspect(cmd: Command, permit: Permit) -> Result<(Zeroizing<Vec<u8>>, Result<Permit>)> {
    let child = Owned::launch(cmd, permit).await?;
    let mut bytes = Zeroizing::default();
    child.output.take(16385).read_to_end(&mut bytes).await?;
    if bytes.len() > 16384 {
        return Err(Error::Identity);
    }
    Ok((bytes, child.guard.wait().await.map_err(Into::into)))
}

/// Bind the public signed-in identity to one service lifetime. AGY tokens
/// remain in native storage and are never opened or hashed here.
fn account(status: &[u8]) -> Result<String> {
    use sha2::{Digest, Sha256};
    static SALT: OnceLock<[u8; 32]> = OnceLock::new();
    let raw = std::str::from_utf8(status).map_err(|_| Error::Identity)?;
    let address = raw
        .trim_end()
        .strip_prefix("Signed in as ")
        .and_then(|s| s.strip_suffix(" (Google OAuth)."))
        .filter(|s| s.contains('@') && !s.chars().any(|c| c.is_control() || c.is_whitespace()))
        .ok_or(Error::Identity)?;
    if SALT.get().is_none() {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let _ = SALT.set(bytes);
    }
    let mut digest = Sha256::new();
    digest.update(SALT.get().ok_or(Error::Identity)?);
    digest.update(address.as_bytes());
    let bytes: [u8; 32] = digest.finalize().into();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Ok(bytes
        .into_iter()
        .flat_map(|b| {
            [
                HEX[usize::from(b >> 4)] as char,
                HEX[usize::from(b & 15)] as char,
            ]
        })
        .collect())
}

pub(super) async fn verify() -> Result<(Command, Permit, String)> {
    static SLOTS: Semaphore = Semaphore::const_new(16);
    let permit = SLOTS.try_acquire().map_err(|_| Error::Busy)?;
    let [mut version, mut auth, cmd] = tokio::task::spawn_blocking(commands).await??;
    version.arg("--version");
    let (raw, permit) = inspect(version, permit).await?;
    let permit = permit?;
    if raw.trim_ascii_end() != VERSION.as_bytes() {
        return Err(Error::Version);
    }
    auth.args(["login", "--status"]);
    let (raw, permit) = inspect(auth, permit).await?;
    let permit = match permit {
        Err(Error::Process(crate::infrastructure::supervisor::Error::Rejected))
            if raw.is_empty() =>
        {
            return Err(Error::SignedOut);
        }
        other => other?,
    };
    Ok((cmd, permit, account(&raw)?))
}

pub(crate) async fn probe() -> Probe {
    static PROBES: Semaphore = Semaphore::const_new(2);
    let status = match PROBES.try_acquire() {
        Err(_) => Status::Unavailable,
        Ok(_permit) => match timeout(Duration::from_secs(6), verify()).await {
            Ok(Ok(_)) => Status::Ready,
            Ok(Err(Error::Missing)) => Status::Missing,
            Ok(Err(Error::SignedOut)) => Status::SignedOut,
            Ok(Err(Error::Version)) => Status::Unsupported,
            _ => Status::Unavailable,
        },
    };
    let model = crate::infrastructure::models::agy();
    let status = if model.is_none() && status == Status::Ready {
        Status::Unsupported
    } else {
        status
    };
    Probe {
        profile_revision: None,
        status,
        version: matches!(status, Status::Ready | Status::SignedOut).then(|| VERSION.to_owned()),
        models: if status == Status::Ready {
            vec![Model {
                id: model.unwrap_or_default().into(),
                inputs: vec!["text"],
                efforts: vec!["default".into()],
                default_effort: "default".into(),
            }]
        } else {
            vec![]
        },
    }
}

#[test]
fn only_bind_a_single_native_account() {
    let a = b"Signed in as tester@example.invalid (Google OAuth).\n";
    let b = b"Signed in as other@example.invalid (Google OAuth).\n";
    assert_eq!(account(a).unwrap(), account(a).unwrap());
    assert_ne!(account(a).unwrap(), account(b).unwrap());
    assert!(account(&[&a[..], &b[..]].concat()).is_err());
    assert!(account(b"not signed in").is_err());
}
