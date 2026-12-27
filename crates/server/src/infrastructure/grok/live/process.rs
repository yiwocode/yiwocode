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
    time::Duration,
};
use tokio::{io::AsyncReadExt, sync::Semaphore, time::timeout};
use zeroize::Zeroizing;

const VERSION: &str = "1.0.116";

pub(super) fn commands() -> Result<[Command; 3]> {
    let search = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = env::split_paths(&search)
        .filter(|d| d.is_absolute())
        .collect();
    let name = if cfg!(windows) { "grok.exe" } else { "grok" };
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

pub(super) async fn verify() -> Result<(Command, Permit, String)> {
    static SLOTS: Semaphore = Semaphore::const_new(16);
    let permit = SLOTS.try_acquire().map_err(|_| Error::Busy)?;
    let [mut version, mut auth, cmd] = tokio::task::spawn_blocking(commands).await??;
    version.arg("--version");
    let (raw, permit) = inspect(version, permit).await?;
    let permit = permit?;
    if raw.trim_ascii_end() != b"grok 1.0.116 (d45bc0d81417)" {
        return Err(Error::Version);
    }

    let owner = tokio::task::spawn_blocking(super::history::epoch).await??;
    auth.arg("models");
    let (raw, permit) = inspect(auth, permit).await?;
    let permit = permit?;
    let model = crate::infrastructure::models::grok().ok_or(Error::Model)?;
    if !std::str::from_utf8(&raw)
        .map_err(|_| Error::Identity)?
        .lines()
        .any(|s| s.trim().trim_start_matches("* ").split_whitespace().next() == Some(model))
    {
        return Err(Error::Model);
    }
    Ok((cmd, permit, owner))
}

pub(crate) async fn probe() -> Probe {
    static PROBES: Semaphore = Semaphore::const_new(2);
    let status = match PROBES.try_acquire() {
        Err(_) => Status::Unavailable,
        Ok(_permit) => match timeout(Duration::from_secs(6), verify()).await {
            Ok(Ok(_)) => Status::Ready,
            Ok(Err(Error::Model)) => Status::MissingModel,
            Ok(Err(Error::Missing)) => Status::Missing,
            Ok(Err(Error::SignedOut)) => Status::SignedOut,
            Ok(Err(Error::Version)) => Status::Unsupported,
            _ => Status::Unavailable,
        },
    };
    Probe {
        profile_revision: None,
        status,
        version: matches!(
            status,
            Status::Ready | Status::SignedOut | Status::MissingModel
        )
        .then(|| VERSION.to_owned()),
        models: if status == Status::Ready {
            vec![Model {
                id: crate::infrastructure::models::grok()
                    .unwrap_or_default()
                    .into(),
                inputs: vec!["text"],
                efforts: vec!["default".into()],
                default_effort: "default".into(),
            }]
        } else {
            vec![]
        },
    }
}
