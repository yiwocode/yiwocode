//! Explicit host registration. Never persist the caller's entire command line or environment.
#[cfg(target_os = "linux")]
mod systemd;
#[cfg(windows)]
pub(crate) mod windows;

#[cfg(any(target_os = "linux", windows))]
use super::StartupError;
use super::StartupResult;

#[derive(thiserror::Error, Debug)]
pub(crate) enum Error {
    #[error("usage: yiwocoded service --help")]
    Usage,
    #[cfg(not(any(target_os = "linux", windows)))]
    #[error("service management requires systemd or Windows")]
    Unsupported,
    #[cfg(any(target_os = "linux", windows))]
    #[error("service: expected a trusted absolute path and private initialized data directory")]
    Path,
    #[error("service: host I/O failed")]
    Io(#[from] std::io::Error),
    #[cfg(any(target_os = "linux", windows))]
    #[error("service: manager failed, check privileges and service status before retrying")]
    Manager,
    #[cfg(target_os = "linux")]
    #[error("service: refusing a foreign or altered unit, a missing unit or a running uninstall")]
    Conflict,
    #[cfg(target_os = "linux")]
    #[error("service: cannot encode registration")]
    Record(#[from] serde_json::Error),
    #[cfg(windows)]
    #[error("service: could not attach to the service controller")]
    Dispatcher(#[from] windows_service::Error),
}

#[cfg(any(target_os = "linux", windows))]
#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct Install {
    exe: String,
    args: Vec<String>,
}

#[cfg(any(target_os = "linux", windows))]
fn path(value: std::path::PathBuf) -> Result<String, Error> {
    if !value.is_absolute() {
        return Err(Error::Path);
    }
    let text = value
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Path)?;
    if text.contains(['"', '\n', '\r']) || text.chars().any(char::is_control) {
        return Err(Error::Path);
    }
    Ok(text)
}

#[cfg(any(target_os = "linux", windows))]
fn registration(args: &[String]) -> Result<Install, StartupError> {
    use std::path::PathBuf;
    let mut file = std::env::var_os("YIWO_CONFIG").map(PathBuf::from);
    let mut explicit = false;
    let (chunks, rest) = args.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(Error::Usage.into());
    }
    for pair in chunks {
        match pair[0].as_str() {
            "--config" => file = Some(PathBuf::from(&pair[1])),
            "--data-dir" => (),
            "--listen" => explicit = true,
            _ => return Err(Error::Usage.into()),
        }
    }
    let cfg = super::config::load(args.iter().map(Into::into))?;
    if cfg.tls.is_some() {
        return Err(Error::Usage.into());
    }
    super::data::verify_owner(&cfg.data_dir)?;
    let mut saved = vec!["--data-dir".into(), path(cfg.data_dir)?];
    if let Some(file) = file {
        saved.extend(["--config".into(), path(file)?]);
    }
    if explicit || std::env::var_os("YIWO_LISTEN").is_some() {
        saved.extend(["--listen".into(), cfg.listen.to_string()]);
    }
    Ok(Install {
        exe: path(std::env::current_exe().map_err(Error::Io)?)?,
        args: saved,
    })
}

// The wizard runs inside yiwo. Resolve the installed sibling, never a PATH lookup.
#[cfg(any(target_os = "linux", windows))]
pub(super) fn wizard(
    op: &str,
    addr: std::net::SocketAddr,
    root: &std::path::Path,
) -> StartupResult<bool> {
    let exe = std::env::current_exe()
        .map_err(Error::Io)?
        .with_file_name(format!("yiwocoded{}", std::env::consts::EXE_SUFFIX));
    let meta = exe.symlink_metadata().map_err(Error::Io)?;
    if !meta.is_file() || crate::infrastructure::data::redirected(&meta) {
        return Err(Error::Path.into());
    }
    let mut spec = registration(&[
        "--listen".into(),
        addr.to_string(),
        "--data-dir".into(),
        path(root.to_owned())?,
    ])?;
    spec.exe = path(exe)?;
    #[cfg(target_os = "linux")]
    let result = systemd::manage(op, Some(spec), true)?;
    #[cfg(windows)]
    let result = windows::manage(op, Some(spec), true)?;
    Ok(result)
}

pub(super) fn manage(mut words: impl Iterator<Item = std::ffi::OsString>) -> StartupResult<()> {
    let op = words
        .next()
        .and_then(|a| a.into_string().ok())
        .ok_or(Error::Usage)?;
    let args = words
        .map(|a| a.into_string().map_err(|_| Error::Usage))
        .collect::<Result<Vec<_>, _>>()?;
    if !matches!(
        op.as_str(),
        "install" | "uninstall" | "start" | "stop" | "restart" | "enable" | "disable" | "status"
    ) || (op != "install" && !args.is_empty())
    {
        return Err(Error::Usage.into());
    }
    #[cfg(any(target_os = "linux", windows))]
    {
        let mut args = args;
        let now = if let Some(index) = args.iter().position(|a| a == "--now") {
            args.remove(index);
            true
        } else {
            false
        };
        let install = (op == "install").then(|| registration(&args)).transpose()?;
        #[cfg(target_os = "linux")]
        systemd::manage(&op, install, now)?;
        #[cfg(windows)]
        windows::manage(&op, install, now)?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    Err(Error::Unsupported.into())
}
