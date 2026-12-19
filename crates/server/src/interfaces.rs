//! Serve the loopback health endpoint until a shutdown signal arrives.

mod health;
pub(crate) mod local;

use std::io::{self, Write};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinSet;

const MAX_CONNECTIONS: usize = 64;
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(thiserror::Error)]
pub(crate) enum ListenerError {
    #[cfg(unix)]
    #[error("signal: SIGINT unavailable")]
    Interrupt(#[source] io::Error),
    #[cfg(unix)]
    #[error("signal: SIGTERM unavailable")]
    Terminate(#[source] io::Error),
    #[cfg(windows)]
    #[error("signal: Ctrl+C unavailable")]
    CtrlC(#[source] io::Error),
    #[cfg(windows)]
    #[error("signal: Ctrl+Break unavailable")]
    CtrlBreak(#[source] io::Error),
    #[error("listen: bind failed")]
    Bind(#[source] io::Error),
    #[error("listen: address unavailable")]
    Address(#[source] io::Error),
    #[error("cannot report readiness")]
    Ready(#[source] io::Error),
    #[error("listen: accept failed")]
    Accept(#[source] io::Error),
    #[error("health: connection task failed")]
    Connection(#[source] tokio::task::JoinError),
}

impl std::fmt::Debug for ListenerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) async fn serve(listen: std::net::SocketAddr) -> Result<(), ListenerError> {
    #[cfg(unix)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt()).map_err(ListenerError::Interrupt)?,
            signal(SignalKind::terminate()).map_err(ListenerError::Terminate)?,
        )
    };
    #[cfg(windows)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::windows::{ctrl_break, ctrl_c};
        (
            ctrl_c().map_err(ListenerError::CtrlC)?,
            ctrl_break().map_err(ListenerError::CtrlBreak)?,
        )
    };
    let listener = TcpListener::bind(listen)
        .await
        .map_err(ListenerError::Bind)?;
    let address = listener.local_addr().map_err(ListenerError::Address)?;
    writeln!(io::stdout(), r#"{{"event":"ready","listen":"{address}"}}"#)
        .map_err(ListenerError::Ready)?;

    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = interrupt.recv() => break,
            _ = terminate.recv() => break,
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                result.map_err(ListenerError::Connection)?;
            }
            accepted = listener.accept(), if clients.len() < MAX_CONNECTIONS => {
                match accepted {
                    Ok((stream, peer)) if peer.ip().is_loopback() => {
                        clients.spawn(health::serve(stream, address));
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => continue,
                    Err(e) => return Err(ListenerError::Accept(e)),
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
