//! The HTTP listener owns each upgraded connection through shutdown. No
//! detached reader, writer or unbounded application queue is created.

mod subscriptions;

use super::{
    CONNECTION_LIMIT, MAX_BODY, Reply, Result, Source, State, Transport,
    context::{hex, random},
    request::single,
    tickets,
};
use crate::{
    PasswordSession,
    application::login::{authorization::AuthorizationStore, commands::CommandStore},
};
use data_encoding::BASE64;
use futures_util::{SinkExt, StreamExt};
use hyper::{
    Method, Request, StatusCode, Version,
    upgrade::{OnUpgrade, Upgraded},
};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::json;
use std::{net::IpAddr, time::Duration};
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::derive_accept_key,
        protocol::{Role, WebSocketConfig},
    },
};
use yiwocode_protocol::{Text, error::ErrorCode::*, http};

type Socket = WebSocketStream<TokioIo<Upgraded>>;
const HEARTBEAT: Duration = Duration::from_secs(15);

pub(super) struct Upgrade {
    pub origin: tickets::Source,
    pub io: OnUpgrade,
}

pub(super) fn handshake(
    req: &Request<()>,
    source: &Source<'_>,
    peer: IpAddr,
    transport: &Transport<'_>,
) -> Result<(Reply, tickets::Source)> {
    let headers = req.headers();
    let field = |name| single(headers, name)?.ok_or(InvalidArgument);
    if req.method() != Method::GET
        || req.version() != Version::HTTP_11
        || !field("upgrade")?.eq_ignore_ascii_case("websocket")
        || !field("connection")?
            .split(',')
            .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
        || field("sec-websocket-version")? != "13"
        || headers.contains_key("transfer-encoding")
        || single(headers, "content-length")?.is_some_and(|v| v != "0")
    {
        return Err(InvalidArgument);
    }
    if matches!(transport, Transport::Cli(Some(_)))
        || (source.browser && !headers.contains_key("origin"))
    {
        return Err(Forbidden);
    }
    let key = field("sec-websocket-key")?;
    if !matches!(BASE64.decode(key.as_bytes()), Ok(value) if value.len() == 16) {
        return Err(InvalidArgument);
    }
    let mut reply = Reply::default();
    *reply.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    reply.headers_mut().insert(
        "connection",
        hyper::header::HeaderValue::from_static("Upgrade"),
    );
    reply.headers_mut().insert(
        "upgrade",
        hyper::header::HeaderValue::from_static("websocket"),
    );
    reply.headers_mut().insert(
        "sec-websocket-accept",
        derive_accept_key(key.as_bytes())
            .parse()
            .map_err(|_| StorageUnavailable)?,
    );
    Ok((reply, tickets::Source::new(source.host, peer, transport)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    #[serde(rename = "type")]
    kind: String,
    ticket: Text<64>,
    versions: Vec<u64>,
}

// A failed send must drop the stream without flushing pending data. Other
// rejection paths may close gracefully, without disclosing internal errors.
#[derive(thiserror::Error)]
enum End {
    #[error("socket authentication failed")]
    Login(#[from] crate::application::login::Failure),
    #[error("socket transport failed")]
    Transport(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("socket deadline exceeded")]
    Deadline(#[from] tokio::time::error::Elapsed),
    #[error("socket input rejected")]
    Rejected,
    #[error("socket closed")]
    Closed,
}

impl std::fmt::Debug for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

type SocketResult<T> = std::result::Result<T, End>;

async fn authenticate<S: AuthorizationStore>(
    state: &Mutex<State<'_, S>>,
    ws: &mut Socket,
    source: tickets::Source,
) -> SocketResult<PasswordSession> {
    let Message::Text(text) = ws.next().await.ok_or(End::Closed)?? else {
        return Err(End::Rejected);
    };
    let auth: Challenge =
        http::decode(http::VERSION, text.as_bytes()).map_err(|_| End::Rejected)?;
    if auth.kind != "auth.authenticate"
        || auth.versions.len() > 16
        || auth
            .versions
            .iter()
            .any(|v| !(1..=9007199254740991).contains(v))
    {
        return Err(End::Rejected);
    }
    let (actor, server) = {
        let mut state = state.lock().await;
        let now = (state.flow.clock)()?;
        let actor = state
            .tickets
            .consume(auth.ticket.as_str(), &source, now)
            .map_err(|_| End::Rejected)?;
        if !auth.versions.contains(&http::VERSION) {
            return Err(End::Rejected);
        }
        let server = state.flow.server_id(&actor).await?;
        (actor, server)
    };
    let response = json!({"type":"auth.authenticated", "version":http::VERSION,"displayKinds":["metric","status","widget","progress","thinking","badge","notification"],
        "connectionId":hex(&random::<16>().map_err(|_|End::Rejected)?), "serverId":server, "heartbeatMs":HEARTBEAT.as_millis()});
    ws.send(Message::text(response.to_string())).await?;
    Ok(actor)
}

pub(super) async fn run<S: CommandStore>(
    state: &Mutex<State<'_, S>>,
    upgrade: Upgrade,
    mut stopping: watch::Receiver<()>,
    changes: &watch::Sender<()>,
) {
    let Ok(Ok(io)) = timeout(CONNECTION_LIMIT, upgrade.io).await else {
        return;
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_frame_size(Some(MAX_BODY))
        .max_message_size(Some(MAX_BODY))
        .max_write_buffer_size(160 * 1024);
    let mut ws =
        WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Server, Some(config)).await;
    let actor = tokio::select! {
        biased;
        _ = stopping.changed() => return,
        result = timeout(CONNECTION_LIMIT, authenticate(state, &mut ws, upgrade.origin)) => match result {
            Ok(Ok(actor)) => actor,
            Ok(Err(End::Login(_) | End::Rejected)) => {let _ = timeout(CONNECTION_LIMIT, ws.close(None)).await; return;}
            _ => return,
        }
    };
    match connected(state, &mut ws, &actor, stopping, changes).await {
        Ok(()) | Err(End::Login(_) | End::Rejected | End::Closed) => {
            let _ = timeout(CONNECTION_LIMIT, ws.close(None)).await;
        }
        Err(End::Transport(_) | End::Deadline(_)) => {}
    }
}

async fn connected<S: CommandStore>(
    state: &Mutex<State<'_, S>>,
    ws: &mut Socket,
    actor: &PasswordSession,
    mut stopping: watch::Receiver<()>,
    notify: &watch::Sender<()>,
) -> SocketResult<()> {
    let mut changes = notify.subscribe();
    let mut subscriptions = subscriptions::Subscriptions::default();
    let mut sweep = tokio::time::interval(Duration::from_secs(1));
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next = Instant::now() + HEARTBEAT;
    let mut pending = None;
    loop {
        let frame = tokio::select! {
            _ = stopping.changed() => {
                // Keep revocation ordered with the final notice. The listener
                // bounds the entire drain, including lock acquisition.
                let mut service = state.lock().await;
                service.flow.server_id(actor).await?;
                ws.send(Message::text(r#"{"type":"server.draining"}"#)).await?;
                return Ok(());
            }
            _ = sweep.tick() => { subscriptions.wake(); None },
            _ = changes.changed() => { subscriptions.wake(); continue; }
            _ = tokio::task::yield_now(), if subscriptions.ready() => {
                timeout(CONNECTION_LIMIT, async {
                    let mut guard = state.lock().await;
                    let State {flow,active,..} = &mut *guard;
                    subscriptions.deliver(flow, active, actor, ws).await
                }).await??;
                continue;
            }
            item = ws.next() => Some(item.ok_or(End::Closed)??),
        };
        timeout(CONNECTION_LIMIT, async {
            state.lock().await.flow.server_id(actor).await
        })
        .await??;
        let outgoing = match frame {
            Some(Message::Text(input)) => {
                timeout(CONNECTION_LIMIT, async {
                    let mut guard = state.lock().await;
                    guard.flow.server_id(actor).await?;
                    let bytes = input.as_bytes();
                    if business_frame(bytes) {
                        let route = yiwocode_protocol::command::Route::WebSocket {
                            negotiated_version: http::VERSION,
                        };
                        drop(guard);
                        let reply = super::commands::submit(state, actor, route, bytes, None).await;
                        let mut guard = state.lock().await;
                        guard.flow.server_id(actor).await?;
                        if reply.status().is_success() {
                            // Wake readers after commit even when this writer disconnects.
                            notify.send_replace(());
                        }
                        subscriptions::send(ws, reply.into_body()).await
                    } else {
                        let State { flow, active, .. } = &mut *guard;
                        subscriptions.control(flow, active, actor, ws, bytes).await
                    }
                })
                .await??;
                continue;
            }
            Some(Message::Ping(_)) => {
                timeout(CONNECTION_LIMIT, ws.flush()).await??;
                continue;
            }
            Some(Message::Pong(bytes)) => {
                if pending.as_ref() == Some(&bytes) {
                    pending = None;
                }
                continue;
            }
            Some(_) => return Err(End::Rejected),
            None if Instant::now() < next => continue,
            None if pending.is_some() => return Err(End::Rejected),
            None => {
                next = Instant::now() + HEARTBEAT;
                let bytes =
                    hyper::body::Bytes::copy_from_slice(&random::<8>().map_err(|_| End::Rejected)?);
                pending = Some(bytes.clone());
                Message::Ping(bytes)
            }
        };
        timeout(CONNECTION_LIMIT, ws.send(outgoing)).await??;
    }
}

fn business_frame(bytes: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Tag {
        kind: String,
    }
    matches!(http::decode::<Tag>(http::VERSION, bytes), Ok(tag) if tag.kind == "command")
}
