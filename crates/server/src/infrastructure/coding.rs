//! Verified observations shared by live native text receivers.
/// Only validated fields for authorized viewers. Do not log these values.
pub(crate) enum Event {
    Started(String),
    Text(String),
    Tool(String),
    Diff(String),
    Approval {
        key: u64,
        detail: String,
        allow: bool,
    },
    Resolved(u64),
    Completed,
    Failed,
    Interrupted,
}

use super::{codex, rpi};

pub(super) fn valid_prompt(text: &str) -> bool {
    text.len() <= 65536 && !text.trim().is_empty()
}

pub(crate) enum Live {
    Codex(Box<codex::live::Live>),
    Rpi(Box<rpi::live::Live>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("Codex receiver failed")]
    Codex(#[from] codex::live::Error),
    #[error("RPi receiver failed")]
    Rpi(#[from] rpi::live::Error),
    #[error("operation not supported on this receiver")]
    Unsupported,
}

impl Live {
    pub(crate) async fn start(
        &mut self,
        text: &str,
        effort: &str,
        turn: &str,
    ) -> Result<(), Error> {
        match self {
            Self::Codex(live) => live.start(text, effort).await?,
            Self::Rpi(live) => live.start(text, turn).await?,
        }
        Ok(())
    }

    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<(), Error> {
        match self {
            Self::Codex(live) => live.interrupt(turn).await?,
            Self::Rpi(live) => live.interrupt(turn).await?,
        }
        Ok(())
    }

    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<(), Error> {
        match self {
            Self::Codex(live) => live.decide(key, allow).await?,
            Self::Rpi(_) => return Err(Error::Unsupported),
        }
        Ok(())
    }

    pub(crate) async fn next(&mut self) -> Result<Event, Error> {
        Ok(match self {
            Self::Codex(live) => live.next().await?,
            Self::Rpi(live) => live.next().await?,
        })
    }
}
