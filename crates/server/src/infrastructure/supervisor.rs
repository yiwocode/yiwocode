//! Own each native process group or job until cleanup, including on cancellation.
mod directory;
#[cfg(target_os = "linux")]
pub(crate) mod worker;
#[cfg(windows)]
use process_wrap::std::{ChildWrapper, CommandWrap, JobObject, KillOnDrop};
#[cfg(unix)]
use rustix::{
    io::Errno,
    process::{Pid, Signal, WaitId, WaitIdOptions as Flags, kill_process_group, waitid},
};
use std::io;
#[cfg(unix)]
use std::{os::unix::process::CommandExt, process::Child};
use std::{process::Command, sync::mpsc, time::Duration};
use tokio::{
    process::{ChildStderr, ChildStdin, ChildStdout},
    sync::{SemaphorePermit, oneshot},
    task::JoinHandle,
};

pub(crate) type Permit = SemaphorePermit<'static>;

#[derive(thiserror::Error, Debug)]
pub(crate) enum Error {
    #[error("native process exited unsuccessfully")]
    Rejected,
    #[error("native process exited with code one after an interrupt request")]
    ExitOneAfterInterrupt,
    #[error("native process pipes unavailable")]
    Pipes,
    #[error("native process IO failed")]
    Io(#[from] io::Error),
    #[error("native process supervisor failed")]
    Worker(#[from] tokio::task::JoinError),
}

impl Guard {
    pub(crate) fn exited(&self) -> bool {
        self.worker.is_finished()
    }

    pub(crate) fn stop(&self) {
        let _ = self._live.send(Control::Stop);
    }

    /// The worker owns the unreaped child. Never expose a PID to a caller.
    pub(crate) fn interrupt(&self) -> Result<(), Error> {
        self._live
            .send(Control::Interrupt)
            .map_err(|_| Error::Rejected)
    }

    pub(crate) async fn join(&mut self) -> Result<Permit, Error> {
        successful((&mut self.worker).await??)
    }

    /// For protocols that explicitly acknowledge a nonzero termination.
    pub(crate) async fn join_code(&mut self, expected: i32) -> Result<Permit, Error> {
        let (permit, status) = (&mut self.worker).await??;
        if status.code() != Some(expected) {
            return Err(Error::Rejected);
        }
        Ok(permit)
    }

    pub(crate) async fn wait(self) -> Result<Permit, Error> {
        successful(self.worker.await??)
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn tool_status(self) -> Result<Option<i32>, Error> {
        Ok(self.tool_result().await?.1)
    }

    /// Sequential inspections can reuse their slot only after confirmed cleanup.
    #[cfg(target_os = "linux")]
    pub(crate) async fn tool_result(self) -> Result<(Permit, Option<i32>), Error> {
        let (permit, status) = self.worker.await??;
        Ok((permit, status.code()))
    }
}

// The request owns only the pipes and cancellation signal. A worker
// holds the slot from before spawn until the child has been reaped.
pub(crate) struct Owned {
    pub(crate) output: ChildStdout,
    pub(crate) input: Option<ChildStdin>,
    pub(crate) diagnostic: Option<ChildStderr>,
    pub(crate) guard: Guard,
    #[cfg(all(test, unix))]
    pub(crate) group: u32,
}

enum Control {
    Stop,
    Interrupt,
}

type Reaped = (Permit, std::process::ExitStatus);

fn successful((permit, status): Reaped) -> Result<Permit, Error> {
    if !status.success() {
        return Err(Error::Rejected);
    }
    Ok(permit)
}

pub(crate) struct Guard {
    _live: mpsc::Sender<Control>,
    worker: JoinHandle<Result<Reaped, Error>>,
}

// The platform identity is allocated after the ACP handshake.
pub(crate) type Reservation = std::sync::Arc<std::sync::OnceLock<std::sync::Arc<()>>>;

// Keep custody in the same worker as the process, even if its caller is
// cancelled between spawn and receiving the pipes.
struct Custody {
    #[cfg(target_os = "linux")]
    subreaper: bool,
    reservation: Option<Reservation>,
    writer: Option<std::fs::File>,
    directory: Option<directory::Directory>,
    permit: Permit,
}

impl Custody {
    fn quarantine(self) {
        // Unknown cleanup must not allow another writer before shutdown.
        self.permit.forget();
        std::mem::forget(self.reservation);
        std::mem::forget(self.directory);
        if let Some(writer) = self.writer {
            std::mem::forget(writer);
        }
    }
}

#[derive(PartialEq, Eq)]
enum Workspace {
    Existing,
    CreatePrivate,
}

impl Owned {
    pub(crate) async fn launch(command: Command, permit: Permit) -> Result<Self, Error> {
        Self::launch_with_writer(command, permit, None).await
    }

    pub(crate) async fn launch_with_writer(
        command: Command,
        permit: Permit,
        writer: Option<std::fs::File>,
    ) -> Result<Self, Error> {
        Self::launch_held(command, permit, writer, None, Workspace::Existing).await
    }

    pub(crate) async fn launch_reserved(
        command: Command,
        permit: Permit,
        reservation: Reservation,
    ) -> Result<Self, Error> {
        Self::launch_held(
            command,
            permit,
            None,
            Some(reservation),
            Workspace::Existing,
        )
        .await
    }

    /// The current directory must be a fresh name under private host storage.
    pub(crate) async fn launch_private(
        command: Command,
        permit: Permit,
        writer: Option<std::fs::File>,
    ) -> Result<Self, Error> {
        Self::launch_held(command, permit, writer, None, Workspace::CreatePrivate).await
    }

    async fn launch_held(
        command: Command,
        permit: Permit,
        writer: Option<std::fs::File>,
        reservation: Option<Reservation>,
        workspace: Workspace,
    ) -> Result<Self, Error> {
        let (live, cancel) = mpsc::channel();
        let (send, receive) = oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            if send.is_closed() {
                return Err(io::Error::from(io::ErrorKind::Interrupted).into());
            }
            let directory = if workspace == Workspace::CreatePrivate {
                let path = command
                    .get_current_dir()
                    .filter(|p| p.is_absolute())
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
                Some(directory::Directory::fresh(path.to_owned())?)
            } else {
                None
            };
            #[cfg(target_os = "linux")]
            let subreaper = command.get_program() == "/proc/self/exe"
                && command.get_args().next().is_some_and(|arg| {
                    arg == "--internal-agy-worker" || arg == "--internal-grok-worker"
                });
            #[cfg(unix)]
            let mut child = {
                let mut cmd = command;
                cmd.process_group(0);
                cmd.spawn()?
            };
            #[cfg(windows)]
            let mut child = CommandWrap::from(command)
                .wrap(JobObject)
                .wrap(KillOnDrop)
                .spawn()?;
            #[cfg(unix)]
            let pipes = (
                child.stdout.take(),
                child.stdin.take(),
                child.stderr.take(),
                child.id(),
            );
            #[cfg(windows)]
            let pipes = (
                child.stdout().take(),
                child.stdin().take(),
                child.stderr().take(),
                child.id(),
            );
            let _ = send.send(pipes);
            supervise(
                child,
                cancel,
                Custody {
                    #[cfg(target_os = "linux")]
                    subreaper,
                    permit,
                    writer,
                    reservation,
                    directory,
                },
            )
        });
        let Ok((out, input, diagnostic, _id)) = receive.await else {
            drop(worker.await??);
            return Err(Error::Pipes);
        };
        Ok(Self {
            output: ChildStdout::from_std(out.ok_or(Error::Pipes)?)?,
            input: input.map(ChildStdin::from_std).transpose()?,
            diagnostic: diagnostic.map(ChildStderr::from_std).transpose()?,
            guard: Guard {
                _live: live,
                worker,
            },
            #[cfg(all(test, unix))]
            group: _id,
        })
    }
}

#[cfg(windows)]
fn cancelled(cancel: &mpsc::Receiver<Control>) -> bool {
    !matches!(
        cancel.recv_timeout(Duration::from_millis(5)),
        Err(mpsc::RecvTimeoutError::Timeout)
    )
}

#[cfg(windows)]
fn supervise(
    mut child: Box<dyn ChildWrapper>,
    cancel: mpsc::Receiver<Control>,
    custody: Custody,
) -> Result<Reaped, Error> {
    // JobObject spawns suspended and only resumes after assignment. Both
    // try_wait and kill wait for the job, including descendants.
    let cause = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok((custody.permit, status)),
            Err(e) => break e,
            Ok(None) => {}
        }
        if cancelled(&cancel) {
            break io::Error::from(io::ErrorKind::Interrupted);
        }
    };
    if let Err(error) = child.kill() {
        custody.quarantine();
        return Err(error.into());
    }
    Err(cause.into())
}

#[cfg(unix)]
fn supervise(
    mut child: Child,
    cancel: mpsc::Receiver<Control>,
    custody: Custody,
) -> Result<Reaped, Error> {
    let id = Pid::from_child(&child);
    // Do not reap until the whole group has been signalled. Holding the
    // leader prevents its numeric process group id from being recycled.
    let mut interrupted = false;
    #[cfg(target_os = "linux")]
    let mut stopping = None;
    let observed = loop {
        match waitid(
            WaitId::Pid(id),
            Flags::EXITED | Flags::NOHANG | Flags::NOWAIT,
        ) {
            Ok(Some(_)) => break Ok(()),
            Err(Errno::INTR) => continue,
            Err(Errno::CHILD) => {
                // Another waiter invalidated ownership. Never target a stale PID.
                custody.quarantine();
                return Err(io::Error::from(Errno::CHILD).into());
            }
            Err(e) => break Err(io::Error::from(e)),
            Ok(None) => {}
        }
        #[cfg(target_os = "linux")]
        if let Some(deadline) = stopping {
            if std::time::Instant::now() >= deadline {
                break Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        match cancel.recv_timeout(Duration::from_millis(5)) {
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Ok(Control::Interrupt) if !interrupted => {
                if let Err(e) = rustix::process::kill_process(id, Signal::INT) {
                    break Err(io::Error::from(e));
                }
                interrupted = true;
            }
            #[cfg(target_os = "linux")]
            _ if custody.subreaper => {
                // Let the subreaper collect descendants outside this process group.
                let _ = rustix::process::kill_process(id, Signal::TERM);
                stopping = Some(std::time::Instant::now() + Duration::from_secs(2));
            }
            _ => break Err(io::Error::from(io::ErrorKind::Interrupted)),
        }
    };
    if let Err(e) = kill_process_group(id, Signal::KILL)
        && e != Errno::SRCH
    {
        // Group state is unknown. Keep this slot closed even if the
        // direct child can be recovered.
        custody.quarantine();
        let _ = child.kill();
        child.wait()?;
        return Err(io::Error::from(e).into());
    }
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            custody.quarantine();
            return Err(error.into());
        }
    };
    #[cfg(target_os = "linux")]
    if custody.subreaper {
        if !matches!(status.code(), Some(0..=2)) {
            custody.quarantine();
            return Err(io::Error::other("Native cleanup unconfirmed").into());
        }
        if stopping.is_some() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
    }
    observed?;
    if interrupted && status.code() == Some(1) {
        return Err(Error::ExitOneAfterInterrupt);
    }
    Ok((custody.permit, status))
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn cancelled_child_retains_the_native_writer_until_reaped() {
    use std::{
        fs::{File, TryLockError},
        path::Path,
        process::Stdio,
    };
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/tmp");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("writer-{}.lock", std::process::id()));
    let writer = File::create_new(&path).unwrap();
    let scratch = dir.join(format!("claude-timer-{}", getrandom::u64().unwrap()));
    let marker = scratch.join("marker");
    writer.try_lock().unwrap();
    let other = File::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut command = Command::new("/bin/sh");
    command
        .env_clear()
        .args(["-c", "exec /bin/sleep 30"])
        .current_dir(&scratch)
        .stdout(Stdio::piped());
    let reservation = Reservation::default();
    let child = Owned::launch_held(
        command,
        SLOT.try_acquire().unwrap(),
        Some(writer),
        Some(reservation.clone()),
        Workspace::CreatePrivate,
    )
    .await
    .unwrap();
    let slot = std::sync::Arc::new(());
    let weak = std::sync::Arc::downgrade(&slot);
    reservation.set(slot).unwrap();
    drop(reservation);
    let id = Pid::from_raw(child.group as i32).unwrap();
    std::fs::write(&marker, "").unwrap();
    // Hold the supervisor control channel open after dropping the request.
    let live = child.guard._live.clone();
    drop(child);
    assert!(marker.exists());
    assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
    assert!(weak.upgrade().is_some());
    drop(live);
    let _permit = tokio::time::timeout(Duration::from_secs(5), SLOT.acquire())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        waitid(
            WaitId::Pid(id),
            Flags::EXITED | Flags::NOHANG | Flags::NOWAIT
        ),
        Err(Errno::CHILD)
    ));
    assert!(!scratch.exists());
    assert!(weak.upgrade().is_none());
    // A concurrent fork can briefly retain a duplicate until exec closes it.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match other.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(5)).await,
                Err(error) => panic!("unexpected writer error: {error}"),
            }
        }
    })
    .await
    .unwrap();
}
