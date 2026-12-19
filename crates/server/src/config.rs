//! Resolve startup settings before creating the data directory or binding a socket.

use crate::{Failure, Result};
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub(crate) struct Config {
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
}

const LIMIT: u64 = 64 * 1024;
type Settings = BTreeMap<&'static str, String>;

fn file_settings(path: &Path) -> Result<Settings> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        // A FIFO can otherwise block open before we can check its type.
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = options
        .open(path)
        .map_err(Failure::io("config: cannot open file"))?;
    if !file
        .metadata()
        .map_err(Failure::io("config: cannot inspect file"))?
        .is_file()
    {
        return Err("config: expected a regular file".into());
    }
    let mut text = String::new();
    file.take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(Failure::io("config: cannot read UTF-8 text"))?;
    if text.len() as u64 > LIMIT {
        return Err("config: exceeds 64 KiB".into());
    }
    // TOML errors may include entire lines, including secrets.
    let tables = text
        .parse::<toml::Table>()
        .map_err(|_| "config: invalid TOML")?;
    let mut result = Settings::new();
    for (section, value) in tables {
        if !matches!(section.as_str(), "server" | "logging") {
            return Err("config: unknown section".into());
        }
        let fields = value.as_table().ok_or("config: expected a table")?;
        for (key, value) in fields {
            let field = match (section.as_str(), key.as_str()) {
                ("server", "mode") => "mode",
                ("server", "listen") => "listen",
                ("server", "data_dir") => "data_dir",
                ("logging", "level") if value.as_str() == Some("info") => continue,
                ("logging", "format") if value.as_str() == Some("json") => continue,
                ("logging", _) => {
                    return Err("config.logging: expected level info and format json".into());
                }
                _ => return Err("config.server: unknown field".into()),
            };
            let text = value.as_str().ok_or("config.server: expected a string")?;
            result.insert(field, text.to_owned());
        }
    }
    Ok(result)
}

fn expand(value: &str, invalid: &'static str) -> Result<PathBuf> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(invalid.into());
    }
    let path = Path::new(value);
    if let Ok(suffix) = path.strip_prefix("~") {
        let home = env::home_dir().filter(|p| p.is_absolute()).ok_or(invalid)?;
        return Ok(home.join(suffix));
    }
    Ok(path.to_owned())
}

pub(crate) fn load(mut args: impl Iterator<Item = OsString>) -> Result<Config> {
    let mut overrides = Settings::new();
    for (key, value) in env::vars_os() {
        let Some(name) = key.to_str().and_then(|key| key.strip_prefix("YIWO_")) else {
            continue;
        };
        let field = match name {
            "CONFIG" => "config",
            "MODE" => "mode",
            "LISTEN" => "listen",
            "DATA_DIR" => "data_dir",
            _ => return Err("environment: unknown YIWO_ variable".into()),
        };
        overrides.insert(
            field,
            value
                .into_string()
                .map_err(|_| "environment: invalid text")?,
        );
    }
    let mut flags = Settings::new();
    while let Some(arg) = args.next() {
        let (field, missing) = match arg.to_str() {
            Some("--config") => ("config", "config: missing path"),
            Some("--mode") => ("mode", "mode: missing value"),
            Some("--listen") => ("listen", "listen: missing address"),
            Some("--data-dir") => ("data_dir", "data_dir: missing path"),
            _ => return Err("argument: unknown option".into()),
        };
        let value = args
            .next()
            .and_then(|v| v.into_string().ok())
            .filter(|v| !v.starts_with("--"))
            .ok_or(missing)?;
        if flags.insert(field, value).is_some() {
            return Err("argument: duplicate option".into());
        }
    }
    overrides.extend(flags);
    let mut settings = match overrides.remove("config") {
        Some(path) => file_settings(&expand(&path, "config: invalid path or missing home")?)?,
        None => Settings::new(),
    };
    settings.extend(overrides);
    if settings.get("mode").is_some_and(|mode| mode != "local") {
        return Err("mode: only local is supported".into());
    }
    let listen = settings
        .get("listen")
        .map_or("127.0.0.1:8443", String::as_str)
        .parse::<SocketAddr>()
        .map_err(|_| "listen: expected numeric IP and port")?;
    if !listen.ip().is_loopback() {
        return Err("listen: loopback required".into());
    }
    let data_dir = expand(
        settings
            .get("data_dir")
            .map_or("~/.yiwocode", String::as_str),
        "data_dir: invalid path or missing home",
    )?;
    Ok(Config { listen, data_dir })
}
