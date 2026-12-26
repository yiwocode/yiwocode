//! Launch only the native binary found on the server's absolute search path.
//! Child diagnostics are discarded and stdout is bounded before decoding.
use super::{CodexError, Error, Probe, Release, SLOTS, Status, blocked, inspect};
pub(in crate::infrastructure::codex) use crate::infrastructure::supervisor::Guard;
use crate::infrastructure::supervisor::{Owned, Permit};
use std::{
    env,
    ffi::OsString,
    io,
    path::PathBuf,
    process::{Command, Stdio},
};
use tokio::{
    io::AsyncReadExt,
    process::{ChildStdin, ChildStdout},
};

struct Host {
    program: PathBuf,
    path: OsString,
}

impl Host {
    fn find(search: OsString) -> io::Result<Option<Self>> {
        let dirs: Vec<_> = env::split_paths(&search)
            .filter(|p| p.is_absolute())
            .collect();
        let name = if cfg!(windows) { "codex.exe" } else { "codex" };
        for dir in &dirs {
            let program = dir.join(name);
            match program.metadata() {
                Ok(meta) if meta.is_file() => {
                    let path = env::join_paths(&dirs).map_err(io::Error::other)?;
                    return Ok(Some(Self { program, path }));
                }
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    fn command(&self) -> io::Result<Command> {
        let mut cmd = Command::new(&self.program);
        let root = self
            .program
            .ancestors()
            .last()
            .ok_or(io::ErrorKind::InvalidInput)?;
        cmd.current_dir(root)
            .env_clear()
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "HOME",
            "CODEX_HOME",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    }
}

fn parse_version(bytes: &[u8]) -> Result<String, CodexError> {
    let raw = std::str::from_utf8(bytes).map_err(|_| CodexError::Protocol)?;
    let version = raw
        .trim_end()
        .strip_prefix("codex-cli ")
        .ok_or(CodexError::Protocol)?;
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|s| !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(CodexError::Protocol);
    }
    Ok(version.to_owned())
}

async fn verified_host(
    permit: Permit,
    version: &mut Option<String>,
) -> Result<Option<(Permit, Host, Release)>, Error> {
    let (permit, host) = tokio::task::spawn_blocking(move || {
        (permit, Host::find(env::var_os("PATH").unwrap_or_default()))
    })
    .await?;
    let Some(host) = host? else {
        return Ok(None);
    };

    let mut cmd = host.command()?;
    cmd.arg("--version");
    let child = Owned::launch(cmd, permit).await?;
    let mut output = Vec::new();
    child.output.take(128).read_to_end(&mut output).await?;
    if output.len() == 128 {
        return Err(CodexError::Limit.into());
    }
    let permit = child.guard.wait().await?;
    *version = Some(parse_version(&output)?);
    let release = Release::verified(version.as_deref().ok_or(CodexError::State)?)?;
    Ok(Some((permit, host, release)))
}

pub(super) async fn discover(version: &mut Option<String>) -> Result<Probe, Error> {
    let Ok(permit) = SLOTS.try_acquire() else {
        return Ok(blocked(Status::Unavailable, None));
    };
    let Some((permit, host, release)) = verified_host(permit, version).await? else {
        return Ok(blocked(Status::Missing, None));
    };
    let mut cmd = host.command()?;
    cmd.args(["app-server", "--stdio"]).stdin(Stdio::piped());
    let child = Owned::launch(cmd, permit).await?;
    let mut output = child.output;
    let probe = inspect(release, &mut output, child.input.ok_or(CodexError::State)?).await?;
    if probe.status != Status::Ready {
        // An account refusal can precede the other outstanding reply. Stdin
        // is closed. Drain at most one bounded reply under the probe deadline
        // so a broken pipe cannot obscure the actual login recovery.
        let limit = super::MAX_FRAME as u64;
        let bytes = tokio::io::copy(&mut output.take(limit + 1), &mut tokio::io::sink()).await?;
        if bytes > limit {
            return Err(CodexError::Limit.into());
        }
    }
    drop(child.guard.wait().await?);
    Ok(probe)
}

pub(in crate::infrastructure::codex) async fn launch_turn()
-> Result<(ChildStdout, ChildStdin, Guard, Release), Error> {
    static RUNNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let permit = RUNNING.try_acquire().map_err(|_| CodexError::Limit)?;
    let (permit, host, release) = verified_host(permit, &mut None)
        .await?
        .ok_or(CodexError::Unsupported)?;
    let mut cmd = host.command()?;
    cmd.args([
        "app-server",
        "--stdio",
        "--disable",
        "apps",
        "--disable",
        "multi_agent",
        "--enable",
        "default_mode_request_user_input",
        "-c",
        "web_search=\"disabled\"",
    ])
    .stdin(Stdio::piped());
    let child = Owned::launch(cmd, permit).await?;
    Ok((
        child.output,
        child.input.ok_or(CodexError::State)?,
        child.guard,
        release,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_relative_search_entries_and_rejects_diagnostics_as_version() {
        let path = env::join_paths(["", ".", "bin"]).unwrap();
        assert!(Host::find(path).unwrap().is_none());
        assert_eq!(parse_version(b"codex-cli 0.179.0\r\n").unwrap(), "0.179.0");
        assert!(parse_version(b"codex-cli 0.179.0\nprivate marker").is_err());
    }

    #[cfg(unix)]
    async fn cancellation_reaps_before_returning_capacity(
        slots: &'static tokio::sync::Semaphore,
        deadline: bool,
    ) {
        use rustix::{
            io::Errno,
            process::{Pid, WaitId, WaitIdOptions as Flags, waitid},
        };
        use tokio::time::{Duration, timeout};
        let host = Host {
            program: "/bin/sh".into(),
            path: "/bin:/usr/bin".into(),
        };
        timeout(Duration::from_secs(2), async {
            let permit = slots.try_acquire().unwrap();
            let mut cmd = host.command().unwrap();
            cmd.args(["-c", "(printf x; exec sleep 10) & wait"]);
            let group = Owned::launch(cmd, permit).await.unwrap();
            let mut output = group.output;
            let id = Pid::from_raw(group.group as i32).unwrap();
            assert_eq!(output.read_u8().await.unwrap(), b'x');
            assert!(slots.try_acquire().is_err());
            if deadline {
                assert!(timeout(Duration::ZERO, group.guard.wait()).await.is_err());
            } else {
                drop(group.guard);
            }
            let _replacement = slots.acquire().await.unwrap();
            assert!(matches!(
                waitid(
                    WaitId::Pid(id),
                    Flags::EXITED | Flags::NOWAIT | Flags::NOHANG
                ),
                Err(Errno::CHILD)
            ));
            assert_eq!(output.read(&mut [0u8; 1]).await.unwrap(), 0);
        })
        .await
        .unwrap();
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_reaps_before_returning_capacity() {
        static LOCAL: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        cancellation_reaps_before_returning_capacity(&LOCAL, false).await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_reaps_before_returning_capacity() {
        static LOCAL: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        cancellation_reaps_before_returning_capacity(&LOCAL, true).await;
    }
}
