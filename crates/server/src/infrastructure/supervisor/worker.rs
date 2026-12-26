//! Native commands may start their own sessions. Use one single-threaded
//! subreaper per launch, with no other children or competing waiters.
use rustix::{
    io::Errno,
    process::{self, Pid, Signal, WaitId, WaitIdOptions as Flags, WaitOptions},
};
use std::{
    fs, io,
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};
use tokio::signal::unix::{SignalKind, signal};

const CHILDREN: &str = "/proc/thread-self/children";

pub(crate) fn wrap(native: &Command, flag: &str) -> Command {
    let mut cmd = Command::new("/proc/self/exe");
    cmd.env_clear()
        .envs(native.get_envs().filter_map(|(key, val)| Some((key, val?))))
        .arg(flag)
        .arg(std::process::id().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

pub(crate) fn run(parent: &str, cmd: Command, interrupt_code: i32) -> ExitCode {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::from(2);
    };
    ExitCode::from(
        runtime
            .block_on(launch(parent, cmd, interrupt_code))
            .unwrap_or(2),
    )
}

async fn launch(parent: &str, mut cmd: Command, interrupt_code: i32) -> io::Result<u8> {
    let mut cancel = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    process::set_parent_process_death_signal(Some(Signal::TERM)).map_err(io::Error::from)?;
    if !process::getppid().is_some_and(|p| p.as_raw_nonzero().get().to_string() == parent) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    process::set_child_subreaper(Some(Pid::INIT)).map_err(io::Error::from)?;
    fs::read_to_string(CHILDREN)?;
    process::pidfd_open(process::getpid(), process::PidfdFlags::empty())
        .map_err(io::Error::from)?;

    let mut exit = signal(SignalKind::child())?;
    let mut native = cmd
        .current_dir(std::env::current_dir()?)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .spawn()?;
    // Keep the original output pipe open until cleanup is confirmed.
    let code = loop {
        match native.try_wait() {
            Ok(Some(status)) => {
                break match status.code() {
                    Some(0) => 0,
                    Some(code) if code == interrupt_code => 1,
                    _ => 2,
                };
            }
            Err(_) => break 125,
            Ok(None) => (),
        }
        tokio::select! {
            _ = exit.recv()=>(),
            _ = interrupt.recv()=>{let _=process::kill_process(Pid::from_child(&native), Signal::INT);}
            _ = cancel.recv()=>break 2,
        }
    };
    Ok(if reap().is_ok() { code } else { 125 })
}

fn reap() -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        match process::wait(WaitOptions::NOHANG) {
            Err(Errno::CHILD) => return Ok(()),
            Ok(Some(_)) | Err(Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
            Ok(None) => (),
        }
        // /proc can omit children during adoption. Only ECHILD above
        // establishes completion. Pin and verify parentage before signalling.
        for word in fs::read_to_string(CHILDREN)?.split_whitespace() {
            let pid = word
                .parse::<i32>()
                .ok()
                .and_then(Pid::from_raw)
                .ok_or(io::ErrorKind::InvalidData)?;
            let Ok(fd) = process::pidfd_open(pid, process::PidfdFlags::empty()) else {
                continue;
            };
            if let Ok(None) = process::waitid(
                WaitId::Pid(pid),
                Flags::EXITED | Flags::NOHANG | Flags::NOWAIT,
            ) {
                let _ = process::pidfd_send_signal(fd, Signal::KILL);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(io::ErrorKind::TimedOut.into())
}
