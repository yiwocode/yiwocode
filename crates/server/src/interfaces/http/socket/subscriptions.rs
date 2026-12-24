//! Retain cursors only. Each delivery reads one authorized event and hands it
//! directly to the transport under the service's revocation ordering lock.

use super::{End, Socket, SocketResult};
use crate::{
    application::login::{
        LoginFlow, PasswordSession,
        projects::Error,
        replay::{Data, EPOCH, Page, Recovery},
        sessions::{Operation, Output, SessionStore},
    },
    domain::{authorization::SessionId, display::Kind},
    interfaces::http::{display, projects, replay, response},
};
use futures_util::SinkExt;
use serde::Deserialize;
use serde_json::json;
use std::{collections::VecDeque, time::Duration};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use yiwocode_protocol::{
    error::ErrorCode::{self, *},
    http,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Subscribe {
    #[serde(rename = "type")]
    _kind: String,
    session_id: String,
    after_seq: i64,
    epoch: String,
    #[serde(default, deserialize_with = "requested")]
    display_kinds: Option<Vec<String>>,
}

fn requested<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    Vec::<String>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Unsubscribe {
    #[serde(rename = "type")]
    _kind: String,
    session_id: String,
}

enum Request {
    Subscribe(SessionId, Page, Option<Vec<Kind>>),
    Unsubscribe(SessionId),
}

fn decode(bytes: &[u8]) -> Result<Request, ErrorCode> {
    #[derive(Deserialize)]
    struct Tag {
        #[serde(rename = "type")]
        kind: String,
    }
    let tag: Tag = http::decode(http::VERSION, bytes).map_err(|_| InvalidArgument)?;
    match tag.kind.as_str() {
        "session.subscribe" => {
            let input: Subscribe =
                http::decode(http::VERSION, bytes).map_err(|_| InvalidArgument)?;
            if !(0..=9007199254740991).contains(&input.after_seq)
                || !(1..=128).contains(&input.epoch.len())
            {
                return Err(InvalidArgument);
            }
            Ok(Request::Subscribe(
                SessionId::decode(&input.session_id).ok_or(NotFound)?,
                Page {
                    epoch: input.epoch,
                    after: input.after_seq,
                    limit: 1,
                },
                input
                    .display_kinds
                    .as_deref()
                    .map(display::kinds)
                    .transpose()?,
            ))
        }
        "session.unsubscribe" => {
            let input: Unsubscribe =
                http::decode(http::VERSION, bytes).map_err(|_| InvalidArgument)?;
            Ok(Request::Unsubscribe(
                SessionId::decode(&input.session_id).ok_or(NotFound)?,
            ))
        }
        _ => Err(InvalidArgument),
    }
}

struct Cursor {
    _controller: Option<std::sync::Arc<()>>,
    id: SessionId,
    after: i64,
    high: i64,
    revoked_at: i64,
    owner_access_loss: i64,
    last_transition: i64,
    kinds: Vec<Kind>,
    sent: Option<(u64, bool, Option<u64>)>,
    delivered: u64,
    ready: bool,
}

#[derive(Default)]
pub(super) struct Subscriptions(VecDeque<Cursor>);

pub(super) async fn send(ws: &mut Socket, text: String) -> SocketResult<()> {
    // Never keep a database transaction open here. Bound the service lock
    // through the write, and drop (never flush) a stalled transport.
    timeout(Duration::from_millis(100), ws.send(Message::text(text))).await??;
    Ok(())
}

async fn reject(ws: &mut Socket, code: ErrorCode) -> SocketResult<()> {
    send(ws, response::error(code).into_body()).await
}

async fn read<S: SessionStore>(
    flow: &mut LoginFlow<S>,
    actor: &PasswordSession,
    id: SessionId,
    page: Page,
    kinds: &[Kind],
) -> Result<Box<Recovery>, Error> {
    let op = if kinds.is_empty() {
        Operation::Recovery(id, Some(page))
    } else {
        Operation::Display(id, Some(page), kinds.to_vec())
    };
    let Output::Recovery(view) = flow.sessions(actor, op).await? else {
        return Err(Error::Invalid);
    };
    Ok(view)
}

impl Subscriptions {
    pub fn wake(&mut self) {
        for cursor in &mut self.0 {
            cursor.ready = true;
        }
    }

    pub fn ready(&self) -> bool {
        self.0.iter().any(|c| c.ready)
    }

    pub async fn control<S: SessionStore>(
        &mut self,
        flow: &mut LoginFlow<S>,
        active: &mut crate::application::login::playback::Pool,
        actor: &PasswordSession,
        ws: &mut Socket,
        bytes: &[u8],
    ) -> SocketResult<()> {
        let request = match decode(bytes) {
            Ok(request) => request,
            Err(code) => return reject(ws, code).await,
        };
        let (id, page, requested) = match request {
            Request::Unsubscribe(id) => {
                self.0.retain(|c| c.id != id);
                return send(
                    ws,
                    json!({"type":"session.unsubscribed","sessionId":id.encode()}).to_string(),
                )
                .await;
            }
            Request::Subscribe(id, page, kinds) => (id, page, kinds),
        };
        self.0.retain(|c| c.id != id);
        if self.0.len() >= 16 {
            return reject(ws, CapacityExceeded).await;
        }
        let after = page.after;
        let view = match read(
            flow,
            actor,
            id,
            page,
            requested.as_deref().unwrap_or_default(),
        )
        .await
        {
            Ok(view) => view,
            Err(Error::Login(error)) => return Err(error.into()),
            Err(error) => return reject(ws, projects::error(error)).await,
        };
        let mut ack = json!({"type":"session.subscribed","sessionId":id.encode(),"serverId":view.server,
            "epoch":EPOCH,"highSeq":view.high});
        if requested.is_some() {
            ack["displayKinds"] = json!(display::names(&view.kinds))
        }
        self.0.push_back(Cursor {
            _controller: if view.controller {
                active.attach(id)
            } else {
                None
            },
            id,
            after,
            high: view.high,
            revoked_at: view.revoked_at,
            owner_access_loss: view.owner_access_loss,
            last_transition: view.last_transition,
            kinds: view.kinds,
            sent: None,
            delivered: 0,
            ready: true,
        });
        send(ws, ack.to_string()).await
    }

    pub async fn deliver<S: SessionStore>(
        &mut self,
        flow: &mut LoginFlow<S>,
        active: &mut crate::application::login::playback::Pool,
        actor: &PasswordSession,
        ws: &mut Socket,
    ) -> SocketResult<()> {
        let Some(index) = self.0.iter().position(|c| c.ready) else {
            return Ok(());
        };
        let mut cursor = self.0.remove(index).ok_or(End::Rejected)?;
        let page = Page {
            epoch: EPOCH.into(),
            after: cursor.after,
            limit: 1,
        };
        let view = match read(flow, actor, cursor.id, page, &cursor.kinds).await {
            Ok(view) => view,
            Err(Error::Login(error)) => return Err(error.into()),
            Err(Error::Cursor) => return reject(ws, CursorExpired).await,
            Err(_) => return Err(End::Rejected),
        };
        if !cursor.current(&view) {
            return Err(End::Rejected);
        }
        cursor._controller = if view.controller {
            active.attach(cursor.id)
        } else {
            None
        };
        // Keep the first high fixed through replay. At the boundary read
        // again even if the append notification was already coalesced.
        if cursor.after == cursor.high {
            cursor.high = view.high;
        }
        let Data::Events { items, .. } = view.data else {
            return Err(End::Rejected);
        };
        if let Some(event) = items.first() {
            let value = replay::event(&cursor.id.encode(), event).map_err(|_| End::Rejected)?;
            send(ws, value.to_string()).await?;
            cursor.after = event.seq;
        } else {
            cursor.ready = false;
            if !cursor.kinds.is_empty() {
                cursor.latest(flow, actor, ws).await?;
            }
        }
        self.0.push_back(cursor);
        Ok(())
    }
}

impl Cursor {
    fn current(&self, r: &Recovery) -> bool {
        r.revoked_at == self.revoked_at
            && r.high >= self.high
            && (self.kinds.is_empty()
                || (r.owner_access_loss == self.owner_access_loss
                    && r.last_transition == self.last_transition
                    && r.kinds == self.kinds))
    }

    // No task or frame queue survives replacement. Only project after
    // delivery catches up, under the same lock as the bounded socket write.
    async fn latest<S: SessionStore>(
        &mut self,
        flow: &mut LoginFlow<S>,
        actor: &PasswordSession,
        ws: &mut Socket,
    ) -> SocketResult<()> {
        let op = Operation::Display(self.id, None, self.kinds.clone());
        let Output::Recovery(r) = flow.sessions(actor, op).await.map_err(|_| End::Rejected)? else {
            return Err(End::Rejected);
        };
        if !self.current(&r) {
            return Err(End::Rejected);
        }
        if r.high > self.after {
            self.ready = true;
            return Ok(());
        }
        let f = r.display.as_ref().ok_or(End::Rejected)?;
        let private = f.coverage.is_some()
            || f.items
                .iter()
                .any(|item| matches!(item.kind(), Kind::Widget | Kind::Progress));
        let revision = f.thinking.as_ref().map(|t| t.revision);
        if let Some((last, prior, previous)) = self.sent {
            if f.serial < last || (f.serial == last && private != prior) {
                return Err(End::Rejected);
            }
            if f.serial == last && revision == previous {
                return Ok(());
            }
        }
        // Live thinking can change between two durable events. The socket
        // serial must still increase for every replacement, including clears.
        let mut value = display::frame(&r).map_err(|_| End::Rejected)?;
        let serial = f.serial.max(self.delivered + 1);
        if serial > crate::domain::display::MAX {
            return Err(End::Rejected);
        }
        value["serial"] = json!(serial);
        self.delivered = serial;
        send(ws, value.to_string()).await?;
        self.sent = Some((f.serial, private, revision));
        Ok(())
    }
}
