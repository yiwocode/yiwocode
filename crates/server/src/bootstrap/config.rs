//! Resolve startup settings before creating the data directory or binding a socket.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

type ConfigResult<T> = Result<T, ConfigError>;

#[derive(thiserror::Error)]
pub(crate) enum ConfigError {
    #[error("config: cannot open file")]
    Open(#[source] std::io::Error),
    #[error("config: cannot inspect file")]
    Inspect(#[source] std::io::Error),
    #[error("config: cannot read UTF-8 text")]
    Read(#[source] std::io::Error),
    #[error("config: expected a regular file")]
    NotFile,
    #[error("config: exceeds 64 KiB")]
    TooLarge,
    #[error("config: unknown section")]
    UnknownSection,
    #[error("config: expected a table")]
    ExpectedTable,
    #[error("config.logging: expected level info and format json")]
    Logging,
    #[error("config.server: unknown field")]
    UnknownField,
    #[error("config.server: expected a string")]
    ExpectedString,
    #[error("environment: unknown YIWO_ variable")]
    UnknownVariable,
    #[error("environment: invalid text")]
    InvalidText,
    #[error("config: missing path")]
    MissingConfig,
    #[error("mode: missing value")]
    MissingMode,
    #[error("listen: missing address")]
    MissingListen,
    #[error("data_dir: missing path")]
    MissingDirectory,
    #[error("project_root: invalid or missing path")]
    ProjectRoot,
    #[error("rpi_fixture: expected a supported offline scenario")]
    Fixture,
    #[error("mfa_key_file: missing path")]
    KeyPath,
    #[error("mock_runtime: expected auto, changes, interactive, follow-up or paused")]
    MockRuntime,
    #[error("mock_handoff: expected accept, reject or lose-reply")]
    MockHandoff,
    #[error("mock_limits: expected 1 to 8 turns and 1 to 32 residents")]
    MockLimits,
    #[error("argument: unknown option")]
    UnknownOption,
    #[error("argument: duplicate option")]
    DuplicateOption,
    #[error("config: invalid path or missing home")]
    ConfigPath,
    #[error("mode: only local is supported")]
    UnsupportedMode,
    #[error("listen: loopback required")]
    NonLoopback,
    #[error(
        "tls: require explicit --listen, --tls-host, --tls-cert-file, --tls-key-file, --tls-ca-file and --mfa-key-file"
    )]
    TlsOptions,
    #[error(
        "tls: use --tls-extra-listen IP:PORT and --tls-extra-host HOST together with direct TLS and a concrete address"
    )]
    ExtraTls,
    #[error(
        "proxy: require loopback TLS, --trusted-proxy IP, --proxy-port PORT and --proxy-ca-file PATH"
    )]
    Proxy,
    #[error("proxy: expected a numeric peer IP")]
    ProxyAddress(#[source] std::net::AddrParseError),
    #[error("proxy: expected a nonzero port")]
    ProxyPort(#[source] std::num::ParseIntError),
    #[error("data_dir: invalid path or missing home")]
    DataPath,
    #[error("config: invalid TOML")]
    Toml(#[source] Box<toml::de::Error>),
    #[error("listen: expected numeric IP and port")]
    Address(#[source] std::net::AddrParseError),
}

impl std::fmt::Debug for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(super) struct Config {
    pub listen: SocketAddr,
    pub tls: Option<super::tls::Files>,
    pub data_dir: PathBuf,
    pub mfa_key_file: Option<PathBuf>,
    pub auto_mock: bool,
    pub handoff: crate::application::login::delivery::Receive,
    pub interactive: bool,
    pub changes: bool,
    pub follow_up: bool,
    pub limits: crate::MockLimits,
    pub fixture: Option<crate::domain::profiles::Fixture>,
    pub project_root: Option<PathBuf>,
}

const LIMIT: u64 = 64 * 1024;
type Settings = BTreeMap<&'static str, String>;

fn file_settings(path: &Path) -> ConfigResult<Settings> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        // A FIFO can otherwise block open before we can check its type.
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = options.open(path).map_err(ConfigError::Open)?;
    if !file.metadata().map_err(ConfigError::Inspect)?.is_file() {
        return Err(ConfigError::NotFile);
    }
    let mut text = String::new();
    file.take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(ConfigError::Read)?;
    if text.len() as u64 > LIMIT {
        return Err(ConfigError::TooLarge);
    }
    // TOML errors may include entire lines, including secrets.
    let tables = text
        .parse::<toml::Table>()
        .map_err(|e| ConfigError::Toml(Box::new(e)))?;
    let mut result = Settings::new();
    for (section, value) in tables {
        if !matches!(section.as_str(), "server" | "logging") {
            return Err(ConfigError::UnknownSection);
        }
        let fields = value.as_table().ok_or(ConfigError::ExpectedTable)?;
        for (key, value) in fields {
            let field = match (section.as_str(), key.as_str()) {
                ("server", "mock_turns") => "mock_turns",
                ("server", "mock_residents") => "mock_residents",
                ("server", "mock_runtime") => "mock_runtime",
                ("server", "mode") => "mode",
                ("server", "listen") => "listen",
                ("server", "rpi_fixture") => "rpi_fixture",
                ("server", "project_root") => "project_root",
                ("server", "data_dir") => "data_dir",
                ("logging", "level") if value.as_str() == Some("info") => continue,
                ("logging", "format") if value.as_str() == Some("json") => continue,
                ("logging", _) => {
                    return Err(ConfigError::Logging);
                }
                _ => return Err(ConfigError::UnknownField),
            };
            let text = value.as_str().ok_or(ConfigError::ExpectedString)?;
            result.insert(field, text.to_owned());
        }
    }
    Ok(result)
}

fn expand(value: &str, invalid: ConfigError) -> ConfigResult<PathBuf> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(invalid);
    }
    let path = Path::new(value);
    if let Ok(suffix) = path.strip_prefix("~") {
        let home = env::home_dir().filter(|p| p.is_absolute()).ok_or(invalid)?;
        return Ok(home.join(suffix));
    }
    Ok(path.to_owned())
}

pub(super) fn load(mut args: impl Iterator<Item = OsString>) -> ConfigResult<Config> {
    let mut overrides = Settings::new();
    for (key, value) in env::vars_os() {
        let Some(name) = key.to_str().and_then(|key| key.strip_prefix("YIWO_")) else {
            continue;
        };
        let field = match name {
            "CLIENT_DIR" | "LOCALE" | "THEME" | "EPHEMERAL" => continue,
            "CONFIG" => "config",
            "MODE" => "mode",
            "LISTEN" => "listen",
            "MOCK_TURNS" => "mock_turns",
            "MOCK_RESIDENTS" => "mock_residents",
            "MOCK_RUNTIME" => "mock_runtime",
            "RPI_FIXTURE" => "rpi_fixture",
            "PROJECT_ROOT" => "project_root",
            "DATA_DIR" => "data_dir",
            _ => return Err(ConfigError::UnknownVariable),
        };
        overrides.insert(
            field,
            value.into_string().map_err(|_| ConfigError::InvalidText)?,
        );
    }
    let mut flags = Settings::new();
    let mut allow_network = false;
    while let Some(arg) = args.next() {
        if arg == "--allow-non-loopback" {
            if allow_network {
                return Err(ConfigError::DuplicateOption);
            }
            allow_network = true;
            continue;
        }
        let (field, missing) = match arg.to_str() {
            Some("--trusted-proxy") => ("proxy_ip", ConfigError::Proxy),
            Some("--proxy-port") => ("proxy_port", ConfigError::Proxy),
            Some("--proxy-ca-file") => ("proxy_ca", ConfigError::Proxy),
            Some("--tls-extra-listen") => ("tls_extra_listen", ConfigError::ExtraTls),
            Some("--tls-extra-host") => ("tls_extra_host", ConfigError::ExtraTls),
            Some("--tls-host") => ("tls_host", ConfigError::TlsOptions),
            Some("--tls-cert-file") => ("tls_cert", ConfigError::TlsOptions),
            Some("--tls-key-file") => ("tls_key", ConfigError::TlsOptions),
            Some("--tls-ca-file") => ("tls_ca", ConfigError::TlsOptions),
            Some("--config") => ("config", ConfigError::MissingConfig),
            Some("--mode") => ("mode", ConfigError::MissingMode),
            Some("--listen") => ("listen", ConfigError::MissingListen),
            Some("--mfa-key-file") => ("mfa_key_file", ConfigError::KeyPath),
            Some("--mock-turns") => ("mock_turns", ConfigError::MockLimits),
            Some("--mock-residents") => ("mock_residents", ConfigError::MockLimits),
            Some("--mock-handoff") => ("mock_handoff", ConfigError::MockHandoff),
            Some("--mock-runtime") => ("mock_runtime", ConfigError::MockRuntime),
            Some("--rpi-fixture") => ("rpi_fixture", ConfigError::Fixture),
            Some("--project-root") => ("project_root", ConfigError::ProjectRoot),
            Some("--data-dir") => ("data_dir", ConfigError::MissingDirectory),
            _ => return Err(ConfigError::UnknownOption),
        };
        let value = args
            .next()
            .and_then(|v| v.into_string().ok())
            .filter(|v| !v.starts_with("--"))
            .ok_or(missing)?;
        if flags.insert(field, value).is_some() {
            return Err(ConfigError::DuplicateOption);
        }
    }
    // No inherited setting can grant permission or choose the exposed interface.
    let proxy = if flags.keys().any(|key| key.starts_with("proxy_")) {
        let field = |key: &str| flags.get(key).ok_or(ConfigError::Proxy);
        let peer = field("proxy_ip")?
            .parse::<std::net::IpAddr>()
            .map_err(ConfigError::ProxyAddress)?;
        let port = field("proxy_port")?
            .parse::<std::num::NonZeroU16>()
            .map_err(ConfigError::ProxyPort)?;
        if !allow_network || !peer.is_loopback() {
            return Err(ConfigError::Proxy);
        }
        Some((
            crate::interfaces::Proxy {
                peer,
                port: port.get(),
            },
            PathBuf::from(field("proxy_ca")?),
        ))
    } else {
        None
    };
    let tls = if allow_network {
        let required = |key: &str| {
            flags
                .get(key)
                .filter(|s| !s.trim().is_empty())
                .ok_or(ConfigError::TlsOptions)
        };
        required("listen")?;
        required("mfa_key_file")?;
        let extra = match (flags.get("tls_extra_listen"), flags.get("tls_extra_host")) {
            (None, None) => None,
            (Some(address), Some(host)) if proxy.is_none() && !host.trim().is_empty() => {
                let address = address
                    .parse::<SocketAddr>()
                    .map_err(ConfigError::Address)?;
                if address.ip().is_unspecified() || address.ip().is_multicast() {
                    return Err(ConfigError::ExtraTls);
                }
                Some((address, host.clone()))
            }
            _ => return Err(ConfigError::ExtraTls),
        };
        Some(super::tls::Files {
            extra,
            proxy,
            host: required("tls_host")?.clone(),
            cert: required("tls_cert")?.into(),
            key: required("tls_key")?.into(),
            ca: required("tls_ca")?.into(),
        })
    } else {
        if flags.keys().any(|field| field.starts_with("tls_")) {
            return Err(ConfigError::NonLoopback);
        }
        None
    };
    overrides.extend(flags);
    let mut settings = match overrides.remove("config") {
        Some(path) => file_settings(&expand(&path, ConfigError::ConfigPath)?)?,
        None => Settings::new(),
    };
    settings.extend(overrides);
    if settings.get("mode").is_some_and(|mode| mode != "local") {
        return Err(ConfigError::UnsupportedMode);
    }
    let listen = settings
        .get("listen")
        .map_or("127.0.0.1:8443", String::as_str)
        .parse::<SocketAddr>()
        .map_err(ConfigError::Address)?;
    if let Some((proxy, _)) = tls.as_ref().and_then(|t| t.proxy.as_ref())
        && (!listen.ip().is_loopback() || listen.is_ipv4() != proxy.peer.is_ipv4())
    {
        return Err(ConfigError::Proxy);
    }
    if !listen.ip().is_loopback() && tls.is_none() {
        return Err(ConfigError::NonLoopback);
    }
    let data_dir = expand(
        settings
            .get("data_dir")
            .map_or("~/.yiwocode", String::as_str),
        ConfigError::DataPath,
    )?;
    let project_root = settings
        .get("project_root")
        .map(|v| expand(v, ConfigError::ProjectRoot))
        .transpose()?;
    let fixture = settings
        .get("rpi_fixture")
        .map(|state| crate::domain::profiles::Fixture::parse(state).ok_or(ConfigError::Fixture))
        .transpose()?;
    let auto_mock = match settings.get("mock_runtime").map(String::as_str) {
        None | Some("auto" | "interactive" | "follow-up" | "changes") => true,
        Some("paused") => false,
        _ => return Err(ConfigError::MockRuntime),
    };
    let bound = |field: &str| {
        settings
            .get(field)
            .map(|n| {
                n.parse::<u8>()
                    .ok()
                    .filter(|v| v.to_string() == *n)
                    .ok_or(ConfigError::MockLimits)
            })
            .transpose()
    };
    let limits = crate::MockLimits::host(bound("mock_turns")?, bound("mock_residents")?)
        .ok_or(ConfigError::MockLimits)?;
    Ok(Config {
        tls,
        limits,
        mfa_key_file: settings.get("mfa_key_file").map(PathBuf::from),
        auto_mock,
        handoff: match settings.get("mock_handoff").map(String::as_str) {
            None | Some("accept") => crate::infrastructure::mock::transfer::accept,
            Some("reject") => crate::infrastructure::mock::transfer::reject,
            Some("lose-reply") => crate::infrastructure::mock::transfer::lose_reply,
            _ => return Err(ConfigError::MockHandoff),
        },
        follow_up: settings
            .get("mock_runtime")
            .is_some_and(|s| s == "follow-up"),
        changes: settings.get("mock_runtime").is_some_and(|s| s == "changes"),
        interactive: settings
            .get("mock_runtime")
            .is_some_and(|s| s == "interactive"),
        fixture,
        listen,
        data_dir,
        project_root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn proxy_parse_errors_keep_private_typed_sources() {
        for (ip, port, address) in [
            ("secret-ip", "443", true),
            ("127.0.0.1", "secret-port", false),
        ] {
            let args = [
                "--allow-non-loopback",
                "--trusted-proxy",
                ip,
                "--proxy-port",
                port,
            ];
            let Err(error) = load(args.into_iter().map(OsString::from)) else {
                panic!("invalid test arguments accepted");
            };
            let source = error.source().expect("typed parse error");
            if address {
                assert!(source.is::<std::net::AddrParseError>());
            } else {
                assert!(source.is::<std::num::ParseIntError>());
            }
            assert!(!format!("{error:?} {error}").contains("secret"));
        }
    }

    #[test]
    fn startup_invalid_toml_has_a_private_source() {
        let source = "private-marker = [".parse::<toml::Table>().unwrap_err();
        let error = ConfigError::Toml(Box::new(source));
        assert!(
            error
                .source()
                .unwrap()
                .to_string()
                .contains("private-marker")
        );
        assert_eq!(format!("{error:?}"), "config: invalid TOML");
    }
}
