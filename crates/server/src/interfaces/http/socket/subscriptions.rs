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
    domain::authorization::SessionId,
    interfaces::http::{projects, replay, response},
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Unsubscribe {
    #[serde(rename = "type")]
    _kind: String,
    session_id: String,
}

enum Request {
    Subscribe(SessionId, Page),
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
    id: SessionId,
    after: i64,
    high: i64,
    revoked_at: i64,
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
) -> Result<Box<Recovery>, Error> {
    let Output::Recovery(view) = flow
        .sessions(actor, Operation::Recovery(id, Some(page)))
        .await?
    else {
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
        actor: &PasswordSession,
        ws: &mut Socket,
        bytes: &[u8],
    ) -> SocketResult<()> {
        let request = match decode(bytes) {
            Ok(request) => request,
            Err(code) => return reject(ws, code).await,
        };
        let (id, page) = match request {
            Request::Unsubscribe(id) => {
                self.0.retain(|c| c.id != id);
                return send(
                    ws,
                    json!({"type":"session.unsubscribed","sessionId":id.encode()}).to_string(),
                )
                .await;
            }
            Request::Subscribe(id, page) => (id, page),
        };
        self.0.retain(|c| c.id != id);
        if self.0.len() >= 16 {
            return reject(ws, CapacityExceeded).await;
        }
        let after = page.after;
        let view = match read(flow, actor, id, page).await {
            Ok(view) => view,
            Err(Error::Login(error)) => return Err(error.into()),
            Err(error) => return reject(ws, projects::error(error)).await,
        };
        self.0.push_back(Cursor {
            id,
            after,
            high: view.high,
            revoked_at: view.revoked_at,
            ready: true,
        });
        send(
            ws,
            json!({"type":"session.subscribed","sessionId":id.encode(),"serverId":view.server,
            "epoch":EPOCH,"highSeq":view.high})
            .to_string(),
        )
        .await
    }

    pub async fn deliver<S: SessionStore>(
        &mut self,
        flow: &mut LoginFlow<S>,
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
        let view = match read(flow, actor, cursor.id, page).await {
            Ok(view) => view,
            Err(Error::Login(error)) => return Err(error.into()),
            Err(Error::Cursor) => return reject(ws, CursorExpired).await,
            Err(_) => return Err(End::Rejected),
        };
        if view.revoked_at != cursor.revoked_at || view.high < cursor.high {
            return Err(End::Rejected);
        }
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
        }
        self.0.push_back(cursor);
        Ok(())
    }
}
