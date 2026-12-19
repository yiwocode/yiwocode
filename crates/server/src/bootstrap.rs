//! Assemble the local instance and project failures into safe process diagnostics.

mod config;

use crate::infrastructure::{data, database};
use crate::interfaces;
use std::error::Error;
use std::io::{self, Write};

type StartupResult<T> = Result<T, StartupError>;

#[derive(thiserror::Error)]
pub(crate) enum StartupError {
    #[error("{0}")]
    Config(#[from] config::ConfigError),
    #[error("{0}")]
    Directory(#[from] data::DirectoryError),
    #[error("{0}")]
    Database(#[from] database::DatabaseError),
    #[error("{0}")]
    Listener(
        #[source] interfaces::ListenerError,
        Option<Box<database::DatabaseError>>,
    ),
    #[error("cannot write output")]
    Output(#[source] io::Error),
    #[error("runtime: initialization failed")]
    Runtime(#[source] io::Error),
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
            Self::Listener(_, Some(_)) => true,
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

pub(crate) fn run() -> StartupResult<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.len() == 1 {
        let message = match args.peek().and_then(|arg| arg.to_str()) {
            Some("--help") => Some(
                "Usage: yiwocoded [--config FILE] [--mode local] [--listen IP:PORT] [--data-dir PATH]",
            ),
            Some("--version") => Some(yiwocode_server::VERSION),
            _ => None,
        };
        if let Some(message) = message {
            return writeln!(io::stdout(), "{message}").map_err(StartupError::Output);
        }
    }
    let config = config::load(&mut args)?;
    let lock = data::lock(&config.data_dir)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartupError::Runtime)?;
    let path = database::prepare(&config.data_dir)?;
    runtime.block_on(async {
        let database = database::open(path).await?;
        let result = interfaces::serve(config.listen).await;
        let closed = database::close(database).await;
        match result {
            Err(error) => Err(StartupError::Listener(error, closed.err().map(Box::new))),
            Ok(()) => closed.map_err(StartupError::from),
        }
    })?;
    drop(runtime);
    drop(lock);
    writeln!(io::stdout(), r#"{{"event":"stopped"}}"#).map_err(StartupError::Shutdown)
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
