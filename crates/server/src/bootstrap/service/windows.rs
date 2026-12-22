//! SCM callbacks share only stop intent and status with the listener.
use super::{Error, Install, StartupError, StartupResult};
use std::{
    ffi::OsString,
    io,
    process::Command,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
    service_dispatcher,
};

const NAME: &str = "YiwoCode";
static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: OnceLock<ServiceStatusHandle> = OnceLock::new();
define_windows_service!(service_main, entry);

pub(crate) fn dispatch() -> StartupResult<()> {
    service_dispatcher::start(NAME, service_main).map_err(Error::Dispatcher)?;
    Ok(())
}

fn status(
    handle: &ServiceStatusHandle,
    state: ServiceState,
    code: u32,
) -> windows_service::Result<()> {
    let pending = matches!(
        state,
        ServiceState::StartPending | ServiceState::StopPending
    );
    handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(code),
        checkpoint: u32::from(pending),
        wait_hint: Duration::from_secs(if pending { 60 } else { 0 }),
        process_id: None,
    })
}

pub(crate) fn running() -> io::Result<()> {
    if let Some(handle) = STATUS.get() {
        status(handle, ServiceState::Running, 0).map_err(io::Error::other)?;
    }
    Ok(())
}

pub(crate) fn stopping() -> bool {
    STOP.load(Ordering::Acquire)
}

fn entry(_: Vec<OsString>) {
    let Ok(handle) = service_control_handler::register(NAME, |event| match event {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            STOP.store(true, Ordering::Release);
            if let Some(h) = STATUS.get() {
                let _ = status(h, ServiceState::StopPending, 0);
            }
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let result = (|| -> Result<(), StartupError> {
        STATUS.set(handle).map_err(|_| Error::Manager)?;
        status(&handle, ServiceState::StartPending, 0).map_err(Error::Dispatcher)?;
        let config = super::super::config::load(std::env::args_os().skip(2))?;
        super::super::run(config, super::super::Command::Serve)
    })();
    let _ = status(
        &handle,
        ServiceState::Stopped,
        if result.is_ok() { 0 } else { 1 },
    );
}

pub(super) fn manage(op: &str, install: Option<Install>, now: bool) -> Result<bool, Error> {
    // All variable data travels separately from the fixed script. Windows
    // collects the service account credential directly in the foreground.
    let exe = match &install {
        Some(spec) => spec.exe.clone(),
        None => super::path(std::env::current_exe()?)?,
    };
    if exe.contains('%') {
        return Err(Error::Path);
    }
    let mut cmd = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-Command",
        include_str!("manage.ps1"),
    ])
    .env("YC_OPERATION", op)
    .env("YC_EXE", &exe)
    .env("YC_NOW", if now { "1" } else { "0" });
    if let Some(spec) = install {
        let mut line = format!("\"{exe}\" --windows-service");
        for arg in &spec.args {
            if arg.ends_with('\\') || arg.contains('%') {
                return Err(Error::Path);
            }
            line.push_str(&format!(" \"{arg}\""));
        }
        cmd.env("YC_LINE", line).env("YC_DATA", &spec.args[1]);
    }
    if op == "probe" {
        return match cmd.status()?.code() {
            Some(0) => Ok(true),
            Some(3) => Ok(false),
            _ => Err(Error::Manager),
        };
    }
    if !cmd.status()?.success() {
        return Err(Error::Manager);
    }
    Ok(true)
}
