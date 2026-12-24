//! Serve bounded loopback HTTP or authenticated HTTPS requests until a shutdown signal arrives.

pub(crate) mod commands;
mod http;
#[cfg(test)]
pub(crate) use http::project_handoff;
pub(crate) mod local;

use crate::application::login::{
    AuthResult, LoginFlow,
    authorization::AuthorizationStore,
    commands::CommandStore,
    device::DeviceStore,
    playback::{Open, PlaybackStore},
    revocation::ManagementStore,
};
use futures_util::stream::{FuturesUnordered, StreamExt};
use std::io::{self, Write};
use std::time::Duration;
use tokio::net::TcpListener;
use zeroize::Zeroizing;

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
    #[error("worker: stopped, verify durable dispatch state")]
    Playback(#[source] crate::application::login::projects::Error),
}

impl std::fmt::Debug for ListenerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Proxy {
    pub peer: std::net::IpAddr,
    pub port: u16,
}

fn accepts_peer(proxy: Option<Proxy>, peer: std::net::IpAddr) -> bool {
    // Local HTTP is constrained at bind time. NAT can rewrite even local peers.
    // Only a configured proxy may supply forwarded identity.
    proxy.is_none_or(|proxy| peer == proxy.peer)
}

pub(crate) struct Tls {
    pub proxy: Option<Proxy>,
    pub host: String,
    pub acceptor: tokio_rustls::TlsAcceptor,
}

#[derive(Clone, Copy)]
enum Endpoint<'a> {
    Local(std::net::SocketAddr),
    Secure(&'a str, u16),
    Proxy(&'a str, u16),
}

pub(crate) async fn serve<
    F: Future<Output = ()>,
    S: DeviceStore
        + AuthorizationStore
        + ManagementStore
        + CommandStore
        + PlaybackStore
        + crate::application::login::SetupStore,
>(
    (listen, tls, server_id): (std::net::SocketAddr, Option<Tls>, Option<&str>),
    publish: impl FnOnce(std::net::SocketAddr, bool) -> io::Result<F>,
    auto_mock: bool,
    handoff: crate::application::login::delivery::Receive,
    open: Open,
    login: Option<&mut LoginFlow<S>>,
    verify: impl AsyncFn(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
) -> Result<(), ListenerError> {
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
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    let mut login = login;
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    let probe = if let Some(flow) = login.as_deref_mut() {
        let probe = flow
            .store
            .connect_probe()
            .await
            .map_err(ListenerError::Playback)?;
        if probe.is_some() && !auto_mock {
            return Err(ListenerError::Playback(
                crate::application::login::projects::Error::Invalid,
            ));
        }
        probe
    } else {
        None
    };
    let proxy = tls.as_ref().and_then(|t| t.proxy);
    if (tls.is_none() || proxy.is_some()) && !listen.ip().is_loopback() {
        return Err(ListenerError::Bind(io::ErrorKind::PermissionDenied.into()));
    }
    let listener = TcpListener::bind(listen)
        .await
        .map_err(ListenerError::Bind)?;
    let address = listener.local_addr().map_err(ListenerError::Address)?;
    let ready = match &tls {
        Some(tls) if let Some(proxy) = proxy => {
            serde_json::json!({"event":"ready", "listen":address, "scheme":"https", "host":tls.host, "proxyPort":proxy.port})
        }
        Some(tls) => {
            serde_json::json!({"event":"ready", "listen":address, "scheme":"https", "host":tls.host})
        }
        None => serde_json::json!({"event":"ready", "listen":address}),
    };
    let stop = publish(address, tls.is_some()).map_err(ListenerError::Ready)?;
    writeln!(io::stdout(), "{ready}").map_err(ListenerError::Ready)?;

    // Borrow the one service for the lifetime of this listener. Dropping the
    // set cancels every remaining connection before bootstrap closes SQLite.
    let api = http::Api::new(login, verify, handoff, server_id.filter(|_| tls.is_none()));
    let (shutdown, stopping) = tokio::sync::watch::channel(());
    let mut clients = FuturesUnordered::new();
    // Drop the actual worker, including any held service guard, before
    // authenticated sockets acquire the same lock for shutdown.
    {
        let worker = api.playback(
            open,
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            probe,
        );
        let expiry = api.expire_previews();
        let coding = api.coding();
        tokio::pin!(worker, expiry, coding, stop);
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                _ = interrupt.recv() => break,
                _ = terminate.recv() => break,
                result=&mut coding=>return result.map_err(ListenerError::Playback),
                result=&mut expiry=>return result.map_err(ListenerError::Playback),
                result=&mut worker, if auto_mock=>return result.map_err(ListenerError::Playback),
                Some(()) = clients.next(), if !clients.is_empty() => {}
                accepted = listener.accept(), if clients.len() < MAX_CONNECTIONS => {
                    match accepted {
                        Ok((stream, peer)) if accepts_peer(proxy, peer.ip()) => {
                            clients.push(api.serve(stream, address, tls.as_ref(), peer.ip(), stopping.clone()));
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => continue,
                        Err(e) => return Err(ListenerError::Accept(e)),
                    }
                }
            }
        }
    }
    drop(listener);
    let _ = shutdown.send(());
    let drain = async { while clients.next().await.is_some() {} };
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, drain).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_listener_accepts_translated_source_but_proxy_requires_exact_peer() {
        let translated = [10, 0, 8, 2].into();
        let proxy = Proxy {
            peer: [127, 0, 0, 1].into(),
            port: 443,
        };
        assert!(accepts_peer(None, translated));
        assert!(accepts_peer(Some(proxy), proxy.peer));
        assert!(!accepts_peer(Some(proxy), translated));
        assert!(!accepts_peer(Some(proxy), [127, 0, 0, 2].into()));
    }
}
