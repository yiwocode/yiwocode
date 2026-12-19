//! Keep only a ticket digest and a bound device session in this listener.
//! Consume under the same lock used for issue, before any asynchronous check.

use super::{
    Reply, Result, Transport,
    context::{hex, random},
    response,
};
use crate::PasswordSession;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};
use yiwocode_protocol::{error::ErrorCode::*, http::TicketResponse};

const TTL: i64 = 30;

#[derive(PartialEq, Eq)]
pub(super) struct Source {
    host: String,
    peer: IpAddr,
    browser: Option<[u8; 32]>,
}

impl Source {
    pub fn new(host: &str, peer: IpAddr, transport: &Transport<'_>) -> Result<Self> {
        let browser = match transport {
            Transport::Web(jar) => {
                Some(Sha256::digest(jar.access.ok_or(AuthRequired)?.as_bytes()).into())
            }
            Transport::Cli(_) => None,
        };
        Ok(Self {
            host: host.into(),
            peer,
            browser,
        })
    }
}

struct Window {
    issued: i64,
    expires: i64,
    started: Instant,
}

impl Window {
    fn valid(&self, now: i64, instant: Instant) -> bool {
        (self.issued..self.expires).contains(&now)
            && instant.duration_since(self.started) < Duration::from_secs(TTL as u64)
    }
}

struct Ticket {
    source: Source,
    window: Window,
    actor: PasswordSession,
}

#[derive(Default)]
pub(super) struct Tickets(HashMap<[u8; 32], Ticket>);

impl Tickets {
    pub fn issue(&mut self, actor: PasswordSession, source: Source, now: i64) -> Result<Reply> {
        let started = Instant::now();
        self.0.retain(|_, item| item.window.valid(now, started));
        if self.0.len() >= 1024
            || self
                .0
                .values()
                .filter(|item| item.actor.login_id == actor.login_id)
                .count()
                >= 8
        {
            return Err(CapacityExceeded);
        }
        let expires = now.saturating_add(TTL).min(actor.expires_at());
        if expires <= now {
            return Err(AuthRequired);
        }
        let response = TicketResponse {
            ticket: hex(&random::<32>()?)
                .try_into()
                .map_err(|_| StorageUnavailable)?,
            expires_at: response::timestamp(expires)?,
        };
        let key = Sha256::digest(response.ticket.as_str().as_bytes()).into();
        let reply = serde_json::to_string(&response).map_err(|_| StorageUnavailable)?;
        self.0.insert(
            key,
            Ticket {
                source,
                window: Window {
                    issued: now,
                    expires,
                    started,
                },
                actor,
            },
        );
        Ok(Reply::new(reply))
    }

    pub fn consume(&mut self, ticket: &str, source: &Source, now: i64) -> Result<PasswordSession> {
        let key: [u8; 32] = Sha256::digest(ticket.as_bytes()).into();
        let item = self.0.remove(&key).ok_or(AuthRequired)?;
        if item.source != *source || !item.window.valid(now, Instant::now()) {
            return Err(AuthRequired);
        }
        Ok(item.actor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_expiry_uses_both_clocks() {
        let started = Instant::now();
        let window = Window {
            issued: 123,
            expires: 153,
            started,
        };
        assert!(window.valid(152, started + Duration::from_secs(29)));
        assert!(!window.valid(122, started));
        assert!(!window.valid(153, started));
        assert!(!window.valid(124, started + Duration::from_secs(30)));
    }
}
