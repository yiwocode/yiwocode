//! Assemble the service instance and project failures into safe process diagnostics.
pub(crate) mod login;

mod config;
mod restore;
mod retention;
mod service;
pub(crate) mod setup;
mod tls;

use crate::application::{self, AdminError};
use crate::infrastructure::{admin, control, data, database, login::replacement};
use crate::interfaces;
use std::error::Error;
use std::io::{self, Write};

type StartupResult<T> = Result<T, StartupError>;

#[derive(thiserror::Error)]
pub(crate) enum StartupError {
    #[error("setup: input cancelled or invalid")]
    SetupInput(#[source] io::Error),
    #[error(
        "setup: check yiwo server status. A running instance must be initialized and use local HTTP. Stop an uninitialized service before running setup."
    )]
    SetupState,
    #[error(
        "setup: check the original service configuration, data and keys. Start existing installations with their original settings before reconnecting."
    )]
    SetupExisting,
    #[error("setup: check the private client directory and project permissions")]
    SetupClient(#[source] Box<yiwocode_client::Error>),
    #[error(
        "setup: check the private data and key directories, port and installed yiwocoded sibling. Run yiwo server status before retrying."
    )]
    Wizard(#[source] io::Error),
    #[error("setup: certificate generation failed")]
    Certificate(#[from] rcgen::Error),
    #[error("{0}")]
    Config(#[from] config::ConfigError),
    #[error("{0}")]
    Registration(#[from] service::Error),
    #[error("{0}")]
    Tls(#[from] tls::Error),
    #[error("listen: initialize the administrator locally first")]
    Uninitialized,
    #[error("{0}")]
    Directory(#[from] data::DirectoryError),
    #[error("{0}")]
    Database(#[from] database::DatabaseError),
    #[error("{0}")]
    Listener(#[from] interfaces::ListenerError),
    #[error("usage: yiwo admin <init|recover> [--config FILE] [--data-dir PATH]")]
    Usage,
    #[error("usage: yiwo server backup --data-dir ABSOLUTE_PATH")]
    BackupUsage,
    #[error("usage: yiwo server <start|status|stop> --data-dir ABSOLUTE_PATH")]
    ServiceUsage,
    #[error("{0}")]
    Service(#[from] control::Error),
    #[error(
        "usage: yiwo server retention --data-dir ABSOLUTE_PATH --days 1..36500 [--confirm SHA256]"
    )]
    RetentionUsage,
    #[error(
        "usage: yiwo server restore --backup FILE --sha256 HEX --into PRIVATE_PARENT --mode recover|clone [--mfa-key-file FILE] [--fenced-backup FILE --fenced-sha256 HEX]"
    )]
    RestoreUsage,
    #[error("{0}")]
    Admin(#[from] AdminError),
    #[error("{0}")]
    Cleanup(#[source] Box<Self>, Box<database::DatabaseError>),
    #[error("cannot write output")]
    Output(#[source] io::Error),
    #[error("runtime: initialization failed")]
    Runtime(#[source] io::Error),
    #[error("project_root: cannot open a separate trusted directory")]
    ProjectRoot(#[source] io::Error),
    #[error("mfa: private factor key unavailable")]
    FactorKey(#[source] io::Error),
    #[error("dispatch: cannot reconcile persisted work")]
    Dispatch(#[source] crate::application::login::projects::Error),
    #[error("cannot report shutdown")]
    Shutdown(#[source] io::Error),
}

impl std::fmt::Debug for StartupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl StartupError {
    // Only static messages and typed metadata cross this boundary. Even a
    // source's Display implementation may reveal SQL, file paths or TOML.
    pub(crate) fn report(&self, mut output: impl Write) -> io::Result<()> {
        let (kind, version) = match self {
            Self::Database(error) => (error.kind(), error.version()),
            _ => {
                let mut cause = self.source();
                let mut kind = io::ErrorKind::InvalidInput;
                while let Some(error) = cause {
                    if let Some(source) = error.downcast_ref::<io::Error>() {
                        kind = source.kind();
                        break;
                    }
                    cause = error.source();
                }
                (kind, None)
            }
        };
        let version = version.map_or_else(String::new, |v| format!(r#","version":{v}"#));
        let cleanup = match self {
            Self::Cleanup(..) => true,
            Self::Database(error) => error.cleanup_failed(),
            _ => false,
        };
        let flag = if cleanup {
            r#","cleanup_failed":true"#
        } else {
            ""
        };
        writeln!(
            output,
            r#"{{"error":"{self}","kind":"{kind:?}"{version}{flag}}}"#
        )
    }
}

pub(crate) fn exit(result: StartupResult<()>) -> std::process::ExitCode {
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let _ = error.report(io::stderr());
            std::process::ExitCode::FAILURE
        }
    }
}

pub(crate) fn configured_data_dir() -> Option<std::path::PathBuf> {
    Some(config::load(std::iter::empty()).ok()?.data_dir)
}

pub(crate) fn run_admin() -> StartupResult<()> {
    let mut args = std::env::args_os().skip(1);
    let group = args.next();
    if group.as_deref() == Some(std::ffi::OsStr::new("server")) {
        let operation = args.next();
        if let Some(op @ ("start" | "status" | "stop")) =
            operation.as_ref().and_then(|s| s.to_str())
        {
            let root = match args.next() {
                None if matches!(op, "status" | "stop") => {
                    config::load(std::iter::empty())?.data_dir
                }
                Some(flag) if flag == "--data-dir" => {
                    std::path::PathBuf::from(args.next().ok_or(StartupError::ServiceUsage)?)
                }
                _ => return Err(StartupError::ServiceUsage),
            };
            if !root.is_absolute() {
                return Err(StartupError::ServiceUsage);
            }
            if op == "start" {
                data::verify_owner(&root)?;
                let config = config::load(
                    [
                        std::ffi::OsString::from("--data-dir"),
                        root.into_os_string(),
                    ]
                    .into_iter()
                    .chain(args),
                )?;
                if config.tls.is_some() {
                    return Err(StartupError::ServiceUsage);
                }
                return run(config, Command::Serve);
            }
            if args.len() != 0 {
                return Err(StartupError::ServiceUsage);
            }
            use control::State;
            use serde_json::json;
            let process = control::inspect(&root, op == "stop")?;
            if op == "status" && std::io::IsTerminal::is_terminal(&io::stdout()) {
                setup::show_health(&root, &process);
            }
            let state = match process {
                State::Ready { initialized, tls } => {
                    json!({"state":"ready","initialized":initialized,"transport":if tls {"https"} else {"http"}})
                }
                State::Stopped => json!({"state":"stopped"}),
                State::Busy => json!({"state":"busy"}),
                State::StopRequested => json!({"state":"stopRequested"}),
            };
            return writeln!(io::stdout(), "{state}").map_err(StartupError::Output);
        }
        if operation.as_deref() == Some(std::ffi::OsStr::new("retention")) {
            return retention::run(args);
        }
        if operation.as_deref() == Some(std::ffi::OsStr::new("restore")) {
            return restore::run(args);
        }
        if args.len() != 2
            || operation.as_deref() != Some(std::ffi::OsStr::new("backup"))
            || args.next().as_deref() != Some(std::ffi::OsStr::new("--data-dir"))
        {
            return Err(StartupError::BackupUsage);
        }
        let root = std::path::PathBuf::from(args.next().ok_or(StartupError::BackupUsage)?);
        if !root.is_absolute() {
            return Err(StartupError::BackupUsage);
        }
        data::verify_owner(&root)?;
        let receipt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(StartupError::Runtime)?
            .block_on(database::backup::create(&root))?;
        return writeln!(io::stdout(), "{receipt}").map_err(StartupError::Output);
    }
    if group.as_deref() != Some(std::ffi::OsStr::new("admin")) {
        return Err(StartupError::Usage);
    }
    let command = match args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .as_deref()
    {
        Some("init") => Command::Initialize,
        Some("recover") => Command::Recover,
        _ => return Err(StartupError::Usage),
    };
    let config = config::load(args)?;
    if config.tls.is_some() {
        return Err(StartupError::Usage);
    }
    interfaces::local::require_terminal()?;
    run(config, command)
}

enum Command<'a> {
    Wizard(&'a mut setup::Login),
    Serve,
    Initialize,
    Setup,
    Recover,
}

pub(crate) fn run_server() -> StartupResult<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "service") {
        args.next();
        return service::manage(args);
    }
    #[cfg(windows)]
    if args.peek().is_some_and(|a| a == "--windows-service") {
        return service::windows::dispatch();
    }
    run(config::load(args)?, Command::Serve)
}

fn run(config: config::Config, mut command: Command<'_>) -> StartupResult<()> {
    if matches!(command, Command::Recover) {
        data::verify_owner(&config.data_dir)?;
    }
    let lock = data::lock(&config.data_dir)?;
    let roots = if matches!(command, Command::Serve) {
        config
            .project_root
            .as_deref()
            .map(|path| crate::infrastructure::roots::Parent::open(path, &config.data_dir))
            .transpose()
            .map_err(StartupError::ProjectRoot)?
    } else {
        None
    };
    let tls = config
        .tls
        .map(|files| files.load(&config.data_dir, config.project_root.as_deref()))
        .transpose()?;
    let protection = if matches!(command, Command::Serve) {
        config
            .mfa_key_file
            .as_deref()
            .map(|path| {
                data::factor_key(path, &config.data_dir, config.project_root.as_deref())
                    .map(|key| crate::infrastructure::login::Protection {
                        key,
                        exposure: if tls.is_some() {
                            crate::Exposure::Public
                        } else {
                            crate::Exposure::Local
                        },
                    })
                    .map_err(StartupError::FactorKey)
            })
            .transpose()?
    } else {
        None
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartupError::Runtime)?;
    let path = match command {
        Command::Wizard(ref login) if !login.server.is_empty() => {
            database::existing(&config.data_dir)?
        }
        Command::Wizard(_) if database::present(&config.data_dir)? => {
            return Err(StartupError::SetupExisting);
        }
        Command::Serve if tls.is_some() => database::existing(&config.data_dir)?,
        Command::Recover => database::existing(&config.data_dir)?,
        _ => database::prepare(&config.data_dir)?,
    };
    runtime.block_on(async {
        let mut database = database::open(path).await?;
        let result = match &mut command {
            Command::Wizard(login) => setup::initialize(&mut database, &config.data_dir, login)
                .await
                .map_err(StartupError::from),
            Command::Serve => match admin::initialized_id(&mut database).await {
                Ok(None) if tls.is_some() => Err(StartupError::Uninitialized),
                Ok(server_id) => {
                    let initialized = server_id.is_some();
                    let mut flow = login::flow(database);
                    flow.store.1 = protection;
                    flow.store.2 = roots;
                    flow.store.3 = config.fixture;
                    flow.limits = config.limits;
                    let result = match flow.recover_mock().await {
                        Ok(()) => interfaces::serve(
                            (config.listen, tls, server_id.as_deref()),
                            |address, secure| {
                                let ready = control::Ready::publish(
                                    &config.data_dir,
                                    server_id.as_deref(),
                                    secure,
                                    address,
                                )?;
                                #[cfg(windows)]
                                service::windows::running()?;
                                #[cfg(windows)]
                                let host_stop = service::windows::stopping;
                                #[cfg(not(windows))]
                                let host_stop = || false;
                                Ok(ready.stopping(host_stop))
                            },
                            config.auto_mock,
                            config.handoff,
                            if config.changes {
                                |receiver| Some(Box::new(receiver.take_changes_stream()?))
                            } else if config.interactive {
                                |receiver| Some(Box::new(receiver.take_interactive_stream()?))
                            } else if config.follow_up {
                                |receiver| Some(Box::new(receiver.take_follow_up_stream()?))
                            } else {
                                |receiver| Some(Box::new(receiver.take_stream()?))
                            },
                            initialized.then_some(&mut flow),
                            crate::infrastructure::login::verify,
                        )
                        .await
                        .map_err(StartupError::from),
                        Err(error) => Err(StartupError::Dispatch(error)),
                    };
                    database = flow.store.0;
                    result
                }
                Err(error) => Err(StartupError::Admin(error)),
            },
            Command::Initialize | Command::Setup | Command::Recover => {
                let mut store = admin::LocalStore {
                    db: &mut database,
                    root: &config.data_dir,
                };
                let read = interfaces::local::read_password;
                if matches!(command, Command::Recover) {
                    application::recovery::recover(&mut store, read, replacement).await
                } else if matches!(command, Command::Setup) {
                    match admin::initialized_id(store.db).await {
                        Ok(Some(_)) => Ok(()),
                        Ok(None) => application::initialize(&mut store, read, admin::hash).await,
                        Err(error) => Err(error),
                    }
                } else {
                    application::initialize(&mut store, read, admin::hash).await
                }
                .map_err(StartupError::from)
            }
        };
        let closed = database::shutdown(database).await;
        match (result, closed) {
            (Err(primary), Err(secondary)) => Err(StartupError::Cleanup(
                Box::new(primary),
                Box::new(secondary),
            )),
            (result, Ok(())) => result,
            (Ok(()), Err(error)) => Err(StartupError::Database(error)),
        }
    })?;
    drop(runtime);
    drop(lock);
    match command {
        Command::Serve => {
            writeln!(io::stdout(), r#"{{"event":"stopped"}}"#).map_err(StartupError::Shutdown)
        }
        Command::Recover => {
            writeln!(io::stdout(), r#"{{"event":"admin_recovered"}}"#).map_err(StartupError::Output)
        }
        Command::Setup | Command::Wizard(_) => Ok(()),
        Command::Initialize => writeln!(io::stdout(), r#"{{"event":"admin_initialized"}}"#)
            .map_err(StartupError::Output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_keeps_io_source_private() {
        let error = StartupError::Output(io::Error::other("private-marker"));
        assert!(error.source().unwrap().is::<io::Error>());
        assert_eq!(error.to_string(), "cannot write output");
        assert!(!format!("{error:?}").contains("private-marker"));
    }

    #[test]
    fn startup_diagnostic_preserves_version_without_driver_text() {
        let error = StartupError::Database(database::DatabaseError::Migration {
            version: 7,
            source: Box::new(database::DatabaseError::Sqlite(sqlx::Error::Protocol(
                "private-marker".into(),
            ))),
        });
        let mut output = Vec::new();
        error.report(&mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            concat!(
                r#"{"error":"database: SQLite operation failed","kind":"Other","version":7}"#,
                "\n"
            )
        );
        assert!(!format!("{error:?}").contains("private-marker"));
    }
}
