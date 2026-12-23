//! Launch only the native binary found on the server's absolute search path.
//! Child diagnostics are discarded and stdout is bounded before decoding.
use super::{CodexError, Error, Probe, SLOTS, Status, VERSION, blocked, inspect};
#[cfg(windows)]
use process_wrap::std::{ChildWrapper, CommandWrap, JobObject, KillOnDrop};
#[cfg(unix)]
use rustix::{
    io::Errno,
    process::{Pid, Signal, WaitId, WaitIdOptions as Flags, kill_process_group, waitid},
};
use std::{env, ffi::OsString, io, path::PathBuf, process::Stdio};
#[cfg(unix)]
use std::{os::unix::process::CommandExt, process::Child};
use std::{process::Command, sync::mpsc, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::{ChildStdin, ChildStdout},
    sync::{SemaphorePermit, oneshot},
    task::JoinHandle,
};

type Permit = SemaphorePermit<'static>;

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
        #[cfg(unix)]
        cmd.process_group(0);
        Ok(cmd)
    }
}

// The request owns only the pipes and cancellation signal. A worker
// holds the slot from before spawn until the child has been reaped.
struct Owned {
    output: ChildStdout,
    input: Option<ChildStdin>,
    _live: mpsc::Sender<()>,
    worker: JoinHandle<Result<Permit, Error>>,
    #[cfg(all(test, unix))]
    group: u32,
}

impl Owned {
    async fn launch(command: Command, permit: Permit) -> Result<Self, Error> {
        let (live, cancel) = mpsc::channel();
        let (send, receive) = oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            if send.is_closed() {
                return Err(io::Error::from(io::ErrorKind::Interrupted).into());
            }
            #[cfg(unix)]
            let mut child = {
                let mut cmd = command;
                cmd.spawn()?
            };
            #[cfg(windows)]
            let mut child = CommandWrap::from(command)
                .wrap(JobObject)
                .wrap(KillOnDrop)
                .spawn()?;
            #[cfg(unix)]
            let pipes = (child.stdout.take(), child.stdin.take(), child.id());
            #[cfg(windows)]
            let pipes = (child.stdout().take(), child.stdin().take(), child.id());
            let _ = send.send(pipes);
            supervise(child, cancel, permit)
        });
        let Ok((out, input, _id)) = receive.await else {
            drop(worker.await??);
            return Err(CodexError::State.into());
        };
        Ok(Self {
            output: ChildStdout::from_std(out.ok_or(CodexError::State)?)?,
            input: input.map(ChildStdin::from_std).transpose()?,
            _live: live,
            worker,
            #[cfg(all(test, unix))]
            group: _id,
        })
    }
}

fn cancelled(cancel: &mpsc::Receiver<()>) -> bool {
    !matches!(
        cancel.recv_timeout(Duration::from_millis(5)),
        Err(mpsc::RecvTimeoutError::Timeout)
    )
}

#[cfg(windows)]
fn supervise(
    mut child: Box<dyn ChildWrapper>,
    cancel: mpsc::Receiver<()>,
    permit: Permit,
) -> Result<Permit, Error> {
    // JobObject spawns suspended and only resumes after assignment. Both
    // try_wait and kill wait for the job, including descendants.
    let cause = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(permit),
            Ok(Some(_)) => return Err(CodexError::Rejected.into()),
            Err(e) => break e,
            Ok(None) => {}
        }
        if cancelled(&cancel) {
            break io::Error::from(io::ErrorKind::Interrupted);
        }
    };
    if let Err(error) = child.kill() {
        permit.forget();
        return Err(error.into());
    }
    Err(cause.into())
}

#[cfg(unix)]
fn supervise(
    mut child: Child,
    cancel: mpsc::Receiver<()>,
    permit: Permit,
) -> Result<Permit, Error> {
    let id = Pid::from_child(&child);
    // Do not reap until the whole group has been signalled. Holding the
    // leader prevents its numeric process group id from being recycled.
    let observed = loop {
        match waitid(
            WaitId::Pid(id),
            Flags::EXITED | Flags::NOHANG | Flags::NOWAIT,
        ) {
            Ok(Some(_)) => break Ok(()),
            Err(Errno::INTR) => continue,
            Err(Errno::CHILD) => {
                // Another waiter invalidated ownership. Never target a stale PID.
                permit.forget();
                return Err(io::Error::from(Errno::CHILD).into());
            }
            Err(e) => break Err(io::Error::from(e)),
            Ok(None) => {}
        }
        if cancelled(&cancel) {
            break Err(io::Error::from(io::ErrorKind::Interrupted));
        }
    };
    if let Err(e) = kill_process_group(id, Signal::KILL)
        && e != Errno::SRCH
    {
        // Group state is unknown. Keep this slot closed even if the
        // direct child can be recovered.
        permit.forget();
        let _ = child.kill();
        child.wait()?;
        return Err(io::Error::from(e).into());
    }
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            permit.forget();
            return Err(error.into());
        }
    };
    observed?;
    if !status.success() {
        return Err(CodexError::Rejected.into());
    }
    Ok(permit)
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
) -> Result<Option<(Permit, Host)>, Error> {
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
    let permit = child.worker.await??;
    *version = Some(parse_version(&output)?);
    if version.as_deref() != Some(VERSION) {
        return Err(CodexError::Unsupported.into());
    }
    Ok(Some((permit, host)))
}

pub(super) async fn discover(version: &mut Option<String>) -> Result<Probe, Error> {
    let Ok(permit) = SLOTS.try_acquire() else {
        return Ok(blocked(Status::Unavailable, None));
    };
    let Some((permit, host)) = verified_host(permit, version).await? else {
        return Ok(blocked(Status::Missing, None));
    };
    let mut cmd = host.command()?;
    cmd.args(["app-server", "--stdio"]).stdin(Stdio::piped());
    let child = Owned::launch(cmd, permit).await?;
    let probe = inspect(child.output, child.input.ok_or(CodexError::State)?).await?;
    drop(child.worker.await??);
    Ok(probe)
}

// A live thread can outlast the request that created it. The supervisor
// retains its own capacity until it finishes reaping the owned process tree.
pub(in crate::infrastructure::codex) struct Guard {
    _live: mpsc::Sender<()>,
    worker: JoinHandle<Result<Permit, Error>>,
}

impl Guard {
    pub(in crate::infrastructure::codex) fn exited(&self) -> bool {
        self.worker.is_finished()
    }
}

pub(in crate::infrastructure::codex) async fn launch_turn()
-> Result<(ChildStdout, ChildStdin, Guard), Error> {
    static RUNNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let permit = RUNNING.try_acquire().map_err(|_| CodexError::Limit)?;
    let (permit, host) = verified_host(permit, &mut None)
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
        "-c",
        "web_search=\"disabled\"",
    ])
    .stdin(Stdio::piped());
    let child = Owned::launch(cmd, permit).await?;
    Ok((
        child.output,
        child.input.ok_or(CodexError::State)?,
        Guard {
            _live: child._live,
            worker: child.worker,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_relative_search_entries_and_rejects_diagnostics_as_version() {
        let path = env::join_paths(["", ".", "bin"]).unwrap();
        assert!(Host::find(path).unwrap().is_none());
        assert_eq!(parse_version(b"codex-cli 0.179.0\r\n").unwrap(), VERSION);
        assert!(parse_version(b"codex-cli 0.179.0\nprivate marker").is_err());
    }

    #[cfg(unix)]
    async fn cancellation_reaps_before_returning_capacity(
        slots: &'static tokio::sync::Semaphore,
        deadline: bool,
    ) {
        use rustix::{
            io::Errno,
            process::{WaitId, WaitIdOptions as Flags, waitid},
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
                assert!(
                    timeout(Duration::ZERO, async move {
                        let _live = group._live;
                        group.worker.await
                    })
                    .await
                    .is_err()
                );
            } else {
                drop(group._live);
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
