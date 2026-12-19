//! Local-only YiwoCode service entry point.

mod config;
mod data;
mod database;
mod health;

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinSet;

const MAX_CONNECTIONS: usize = 64;
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

type Result<T> = std::result::Result<T, Failure>;

#[cfg_attr(test, derive(Debug))]
struct Failure {
    reason: &'static str,
    source: Option<io::Error>,
    version: Option<i64>,
}

impl Failure {
    fn at_version(mut self, version: i64) -> Self {
        self.version = Some(version);
        self
    }

    fn io(reason: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| Self {
            reason,
            source: Some(source),
            version: None,
        }
    }
}

impl From<&'static str> for Failure {
    fn from(reason: &'static str) -> Self {
        Self {
            reason,
            source: None,
            version: None,
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Diagnostic text is static. OS errors may otherwise disclose paths.
            let kind = error
                .source
                .map_or(io::ErrorKind::InvalidInput, |e| e.kind());
            let version = error
                .version
                .map_or_else(String::new, |v| format!(r#","version":{v}"#));
            let _ = writeln!(
                io::stderr(),
                r#"{{"error":"{}","kind":"{kind:?}"{version}}}"#,
                error.reason
            );
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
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
            return writeln!(io::stdout(), "{message}").map_err(Failure::io("cannot write output"));
        }
    }
    let config = config::load(&mut args)?;
    let lock = data::lock(&config.data_dir)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Failure::io("runtime: initialization failed"))?;
    let path = database::prepare(&config.data_dir)?;
    runtime.block_on(async {
        let database = database::open(path).await?;
        let result = serve(config).await;
        let closed = database::close(database).await;
        result.and(closed)
    })?;
    drop(runtime);
    drop(lock);
    writeln!(io::stdout(), r#"{{"event":"stopped"}}"#)
        .map_err(Failure::io("cannot report shutdown"))
}

async fn serve(config: config::Config) -> Result<()> {
    #[cfg(unix)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt()).map_err(Failure::io("signal: SIGINT unavailable"))?,
            signal(SignalKind::terminate()).map_err(Failure::io("signal: SIGTERM unavailable"))?,
        )
    };
    #[cfg(windows)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::windows::{ctrl_break, ctrl_c};
        (
            ctrl_c().map_err(Failure::io("signal: Ctrl+C unavailable"))?,
            ctrl_break().map_err(Failure::io("signal: Ctrl+Break unavailable"))?,
        )
    };
    let listener = TcpListener::bind(config.listen)
        .await
        .map_err(Failure::io("listen: bind failed"))?;
    let address = listener
        .local_addr()
        .map_err(Failure::io("listen: address unavailable"))?;
    writeln!(io::stdout(), r#"{{"event":"ready","listen":"{address}"}}"#)
        .map_err(Failure::io("cannot report readiness"))?;

    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = interrupt.recv() => break,
            _ = terminate.recv() => break,
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                result.map_err(|_| "health: connection task failed")?;
            }
            accepted = listener.accept(), if clients.len() < MAX_CONNECTIONS => {
                match accepted {
                    Ok((stream, peer)) if peer.ip().is_loopback() => {
                        clients.spawn(health::serve(stream, address));
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => continue,
                    Err(e) => return Err(Failure::io("listen: accept failed")(e)),
                }
            }
        }
    }
    drop(listener);
    let drain = async { while clients.join_next().await.is_some() {} };
    if tokio::time::timeout(DRAIN_TIMEOUT, drain).await.is_err() {
        clients.shutdown().await;
    }
    Ok(())
}
