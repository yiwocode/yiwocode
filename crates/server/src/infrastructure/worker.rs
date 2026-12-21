//! One launch per dedicated worker. No ambient process-wide reaper in the server.
//! The owner starts a new session. Only its children can join the managed group.
use super::acp::{Acp, AcpAccess, AcpError, AcpFeatures, AcpLauncher};
use rustix::{
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    io::Errno,
    process::{self, Pid, Signal, WaitId, WaitIdOptions, WaitOptions},
};
use std::{
    io::{self, Read, Write},
    num::NonZeroU64,
    os::{fd::AsFd, unix::process::CommandExt},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const STEP: Duration = Duration::from_millis(2);
const CHUNK: usize = 8192;
const DEADLINE: Duration = Duration::from_secs(1);
const OBSERVE: WaitIdOptions = WaitIdOptions::EXITED
    .union(WaitIdOptions::NOHANG)
    .union(WaitIdOptions::NOWAIT);

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("invalid worker launch")]
    Invalid,
    #[error("worker isolation or spawn failed")]
    Launch(#[source] io::Error),
    #[error("worker stream failed after launch")]
    Stream(#[source] io::Error),
    #[error("worker termination uncertain")]
    Unknown(#[source] io::Error),
    #[error("worker stream setup failed and termination is uncertain")]
    SetupUnknown {
        #[source]
        setup: io::Error,
        cleanup: Option<Box<WorkerError>>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// OS cleanup only. Does not establish a provider result.
    Reaped {
        leader: ExitStatus,
        descendants: usize,
        forced: bool,
    },
    Incomplete,
}

pub struct OwnedTree {
    child: Child,
    generation: NonZeroU64,
    group: Pid,
    diagnostics: u64,
    pinned: bool,
}

fn nonblocking(fd: Option<&impl AsFd>) -> io::Result<()> {
    let fd = fd.ok_or(io::ErrorKind::BrokenPipe)?;
    fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?;
    Ok(())
}

fn read(pipe: &mut Option<impl Read>, buf: &mut [u8]) -> io::Result<usize> {
    let Some(reader) = pipe else { return Ok(0) };
    match reader.read(buf) {
        Ok(0) => {
            *pipe = None;
            Ok(0)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(0)
        }
        other => other,
    }
}

fn setup_error(setup: io::Error, stop: Result<Stop, WorkerError>) -> WorkerError {
    match stop {
        Ok(Stop::Reaped { .. }) => WorkerError::Stream(setup),
        Ok(Stop::Incomplete) => WorkerError::SetupUnknown {
            setup,
            cleanup: None,
        },
        Err(error) => WorkerError::SetupUnknown {
            setup,
            cleanup: Some(Box::new(error)),
        },
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AcpLaunchError {
    #[error("ACP launch denied")]
    Policy(#[from] AcpError),
    #[error("ACP worker launch failed")]
    Worker(#[from] WorkerError),
}

impl OwnedTree {
    /// Launch only the host-approved, empty-environment ACP profile in a
    /// dedicated worker. The trusted host pins immutable file identities,
    /// supplies fresh authorization and owns the worker until termination.
    /// Use the same generation for every inbound record and recheck access
    /// before dispatch. Never fall back to a general launcher on denial.
    pub fn launch_acp(
        generation: NonZeroU64,
        approved: AcpLauncher<'_>,
        requested: AcpLauncher<'_>,
        policy: AcpFeatures,
        access: AcpAccess<'_>,
    ) -> Result<(Self, Acp), AcpLaunchError> {
        if approved.environment != "empty" {
            return Err(AcpError::Denied.into());
        }
        let adapter = Acp::new(generation, approved, requested, policy, access)?;
        let tree = Self::launch(
            Path::new(approved.program),
            approved.argv,
            Path::new(approved.cwd),
            &[],
            generation,
        )?;
        Ok((tree, adapter))
    }

    /// Only call from a fresh, dedicated worker with default child signal
    /// handling and no competing spawns or waiters. The host must authorize
    /// and pin the program, arguments, environment allowlist and directory.
    /// Never pass transport values here. Isolation persists until worker exit.
    pub fn launch(
        exe: &Path,
        args: &[&str],
        cwd: &Path,
        environment: &[(&str, &str)],
        generation: NonZeroU64,
    ) -> Result<Self, WorkerError> {
        if !exe.is_absolute()
            || !cwd.is_absolute()
            || !exe.metadata().map_err(WorkerError::Launch)?.is_file()
            || !cwd.metadata().map_err(WorkerError::Launch)?.is_dir()
        {
            return Err(WorkerError::Invalid);
        }
        match process::waitid(WaitId::All, OBSERVE) {
            Err(Errno::CHILD) => {}
            Ok(_) => return Err(WorkerError::Invalid),
            Err(e) => return Err(WorkerError::Launch(e.into())),
        }
        process::setsid()
            .and_then(|_| process::set_child_subreaper(Some(Pid::INIT)))
            .map_err(|e| WorkerError::Launch(e.into()))?;
        let child = Command::new(exe)
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(environment.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(WorkerError::Launch)?;
        let mut tree = Self {
            group: Pid::from_child(&child),
            child,
            generation,
            diagnostics: 0,
            pinned: true,
        };
        if let Err(e) = nonblocking(tree.child.stdin.as_ref())
            .and_then(|_| nonblocking(tree.child.stdout.as_ref()))
            .and_then(|_| nonblocking(tree.child.stderr.as_ref()))
        {
            tree.child.stderr.take();
            tree.child.stdout.take();
            return Err(setup_error(e, tree.stop(Duration::ZERO)));
        }
        Ok(tree)
    }

    pub fn generation(&self) -> NonZeroU64 {
        self.generation
    }
    pub fn diagnostic_bytes(&self) -> u64 {
        self.diagnostics
    }
    pub fn output_closed(&self) -> bool {
        self.child.stdout.is_none()
    }

    /// A single bounded, nonblocking write. The adapter owns frame size,
    /// backpressure, remaining bytes and any native cancellation message.
    pub fn send(&mut self, bytes: &[u8]) -> Result<usize, WorkerError> {
        let input = self
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| WorkerError::Stream(io::ErrorKind::BrokenPipe.into()))?;
        match input.write(&bytes[..bytes.len().min(CHUNK)]) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(0)
            }
            other => other.map_err(WorkerError::Stream),
        }
    }

    /// Drain each stream once per tick. Never retain or forward diagnostics.
    pub fn poll(&mut self, buf: &mut [u8]) -> Result<usize, WorkerError> {
        if buf.is_empty() {
            return Err(WorkerError::Invalid);
        }
        let n = read(&mut self.child.stderr, &mut [0; CHUNK]).map_err(WorkerError::Stream)?;
        self.diagnostics = self.diagnostics.saturating_add(n as u64);
        let len = buf.len().min(CHUNK);
        read(&mut self.child.stdout, &mut buf[..len]).map_err(WorkerError::Stream)
    }

    /// Call after adapter cancellation or completion. Close stdin, allow
    /// bounded cooperative shutdown, then fence any remaining group members.
    pub fn stop(mut self, grace: Duration) -> Result<Stop, WorkerError> {
        self.finish(grace.min(Duration::from_secs(30)))
    }

    fn finish(&mut self, grace: Duration) -> Result<Stop, WorkerError> {
        self.child.stdin.take();
        let start = Instant::now();
        let mut forced = loop {
            // Keep the leader unreaped until the last group signal. With a
            // single waiter its PID cannot be recycled between these calls.
            match process::waitid(WaitId::Pid(self.group), OBSERVE) {
                Ok(Some(_)) => break false,
                Ok(None) if start.elapsed() >= grace => break true,
                Ok(None) => {
                    let _ = self.poll(&mut [0; CHUNK]);
                    thread::sleep(STEP);
                }
                Err(e) => return Err(WorkerError::Unknown(e.into())),
            }
        };
        match process::kill_process_group(self.group, Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(e) => return Err(WorkerError::Unknown(e.into())),
        }
        self.pinned = false;
        let deadline = Instant::now() + DEADLINE;
        let leader = loop {
            if let Some(status) = self.child.try_wait().map_err(WorkerError::Unknown)? {
                break status;
            }
            if Instant::now() >= deadline {
                return Ok(Stop::Incomplete);
            }
            thread::sleep(STEP);
        };
        let mut descendants = 0;
        while Instant::now() < deadline {
            match process::waitpgid(self.group, WaitOptions::NOHANG) {
                Ok(Some((_, status))) => {
                    forced |= status.terminating_signal() == Some(Signal::KILL.as_raw());
                    descendants += 1;
                }
                Ok(None) => thread::sleep(STEP),
                Err(Errno::CHILD) => {
                    // An escaped descendant is still ours as subreaper, but
                    // outside the verified group. Never signal it by PID.
                    return match process::waitid(WaitId::All, OBSERVE) {
                        Err(Errno::CHILD) => Ok(Stop::Reaped {
                            leader,
                            descendants,
                            forced,
                        }),
                        Ok(_) => Ok(Stop::Incomplete),
                        Err(e) => Err(WorkerError::Unknown(e.into())),
                    };
                }
                Err(e) => return Err(WorkerError::Unknown(e.into())),
            }
        }
        Ok(Stop::Incomplete)
    }
}

impl Drop for OwnedTree {
    fn drop(&mut self) {
        if self.pinned {
            let _ = self.finish(Duration::ZERO);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_preserves_setup_and_cleanup_sources() {
        let error = setup_error(
            io::ErrorKind::BrokenPipe.into(),
            Err(WorkerError::Unknown(io::ErrorKind::PermissionDenied.into())),
        );
        let WorkerError::SetupUnknown {
            setup,
            cleanup: Some(cleanup),
        } = error
        else {
            panic!("lost worker errors")
        };
        assert_eq!(setup.kind(), io::ErrorKind::BrokenPipe);
        assert!(
            matches!(*cleanup,WorkerError::Unknown(e) if e.kind()==io::ErrorKind::PermissionDenied)
        );
        assert!(matches!(
            setup_error(io::ErrorKind::BrokenPipe.into(), Ok(Stop::Incomplete)),
            WorkerError::SetupUnknown { cleanup: None, .. }
        ));
    }
}
