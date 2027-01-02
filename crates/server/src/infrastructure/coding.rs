//! Verified observations shared by live native text receivers.
pub(crate) mod changes;
pub(crate) mod display;
mod totals;
#[cfg(target_os = "linux")]
pub(crate) mod workspace;
pub(crate) use totals::{ElapsedRate, NativeTotals};

/// Only validated fields for authorized viewers. Do not log these values.
pub(crate) enum Event {
    Started(String),
    ChildRequest,
    Child(ChildStage),
    Consumed(
        crate::application::login::follow_up::Key,
        crate::application::login::follow_up::LiveAction,
    ),
    Text(String),
    Thinking(crate::domain::display::thinking::Signal),
    Tool {
        ordinal: u16,
        stage: ToolStage,
        text: String,
    },
    Diff {
        revision: u32,
        text: String,
    },
    Approval {
        key: u64,
        detail: String,
        allow: bool,
        // Only the service's own optional tool gates can issue this identity.
        optional: Option<[u8; 32]>,
    },
    Question {
        format: Option<yiwocode_protocol::events::snapshot::ReplyFormat>,
        key: u64,
        detail: String,
        count: u8,
        timeout: std::time::Duration,
    },
    UnsupportedQuestion,
    Resolved(u64),
    Completed(Option<NativeTotals>),
    Failed,
    Interrupted,
}

impl Event {
    pub(crate) fn tool_approval(key: u64, detail: String, allow: bool, operation: &[u8]) -> Self {
        use sha2::{Digest, Sha256};
        let optional = allow.then(|| {
            let mut digest = Sha256::new();
            digest.update((operation.len() as u64).to_be_bytes());
            digest.update(operation);
            digest.update(detail.as_bytes());
            digest.finalize().into()
        });
        Self::Approval {
            key,
            detail,
            allow,
            optional,
        }
    }
}

/// Only the turn-local display identity leaves the receiver.
pub(crate) enum ChildStage {
    Spawned,
    Completed,
    Interrupted,
    Failed,
}

/// One verified item notification. A file change has no process exit code.
pub(crate) enum ToolStage {
    Started(&'static str),
    ModelRetry,
    // One complete observation, not completion of the activity it describes.
    Snapshot(&'static str),
    FailedSnapshot(&'static str),
    Output,
    Completed(Option<i32>),
    Reported(String),
    Failed,
}

use super::{acp, agy, claude, codex, grok, pi, rpi};

pub(super) fn valid_prompt(text: &str) -> bool {
    text.len() <= 65536 && !text.trim().is_empty()
}

/// One nonempty answer per native question, in the order displayed.
pub(super) fn valid_answers(value: &str, count: u8) -> bool {
    (1..=8).contains(&count)
        && value.len() <= 4096
        && value.lines().count() == usize::from(count)
        && value
            .lines()
            .all(|s| !s.trim().is_empty() && !s.contains(['\r', '\0']))
}

pub(crate) enum Live {
    Acp(Box<acp::live::Live>),
    Pi(Box<pi::live::Live>),
    Agy(Box<agy::live::Live>),
    Grok(Box<grok::live::Live>),
    Claude(Box<claude::live::Live>),
    Codex(Box<codex::live::Live>),
    Rpi(Box<rpi::live::Live>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("ACP receiver failed")]
    Acp(#[from] acp::live::Error),
    #[error("Pi receiver failed")]
    Pi(#[from] pi::live::Error),
    #[error("Grok receiver failed")]
    Grok(#[from] grok::live::Error),
    #[error("AGY receiver failed")]
    Agy(#[from] agy::live::Error),
    #[error("Claude Code receiver failed")]
    Claude(#[from] claude::live::Error),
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
        delivery: &Delivery,
        effort: &str,
        turn: &str,
        attempt: &str,
    ) -> Result<(), Error> {
        match self {
            Self::Codex(live) => live.deliver(delivery, effort).await?,
            Self::Grok(live) if matches!(delivery, Delivery::Compact) => live.compact(turn).await?,
            Self::Pi(live) if matches!(delivery, Delivery::Compact) => live.compact(turn).await?,
            Self::Claude(live) if matches!(delivery, Delivery::Compact) => {
                live.compact(turn).await?
            }
            Self::Pi(live) => live.start(delivery, turn, attempt).await?,
            Self::Rpi(live) => live.deliver(delivery, turn).await?,
            Self::Acp(_) | Self::Grok(_) | Self::Agy(_) | Self::Claude(_) => {
                let Delivery::Message(parts) = delivery else {
                    return Err(Error::Unsupported);
                };
                let [Input::Text(text)] = parts.as_slice() else {
                    return Err(Error::Unsupported);
                };
                match self {
                    Self::Acp(live) => live.start(text, turn).await?,
                    Self::Agy(live) => live.start(text, turn).await?,
                    Self::Grok(live) => live.start(text, turn).await?,
                    Self::Claude(live) => live.start(text, turn).await?,
                    Self::Rpi(_) | Self::Pi(_) | Self::Codex(_) => return Err(Error::Unsupported),
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<(), Error> {
        match self {
            Self::Codex(live) => live.interrupt(turn).await?,
            Self::Acp(live) => live.interrupt(turn).await?,
            Self::Agy(live) => live.interrupt(turn)?,
            Self::Grok(live) => live.interrupt(turn)?,
            Self::Claude(live) => live.interrupt(turn).await?,
            Self::Pi(live) => live.interrupt(turn).await?,
            Self::Rpi(live) => live.interrupt(turn).await?,
        }
        Ok(())
    }

    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<(), Error> {
        match self {
            Self::Claude(live) => live.decide(key, allow).await?,
            Self::Codex(live) => live.decide(key, allow).await?,
            #[cfg(target_os = "linux")]
            Self::Pi(live) => live.decide(key, allow).await?,
            #[cfg(not(target_os = "linux"))]
            Self::Pi(_) => return Err(Error::Unsupported),
            #[cfg(target_os = "linux")]
            Self::Rpi(live) => live.decide(key, allow).await?,
            #[cfg(not(target_os = "linux"))]
            Self::Rpi(_) => return Err(Error::Unsupported),
            Self::Acp(_) | Self::Grok(_) | Self::Agy(_) => {
                return Err(Error::Unsupported);
            }
        }
        Ok(())
    }

    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<(), Error> {
        match self {
            Self::Codex(live) => live.answer(key, value).await?,
            Self::Claude(live) => live.answer(key, value).await?,
            Self::Pi(live) => live.answer(key, value).await?,
            #[cfg(target_os = "linux")]
            Self::Rpi(live) => live.answer(key, value).await?,
            #[cfg(not(target_os = "linux"))]
            Self::Rpi(_) => return Err(Error::Unsupported),
            Self::Acp(_) | Self::Grok(_) | Self::Agy(_) => {
                return Err(Error::Unsupported);
            }
        }
        Ok(())
    }

    pub(crate) async fn next(&mut self) -> Result<Event, Error> {
        Ok(match self {
            Self::Acp(live) => live.next().await?,
            Self::Agy(live) => live.next().await?,
            Self::Grok(live) => live.next().await?,
            Self::Claude(live) => live.next().await?,
            Self::Codex(live) => live.next().await?,
            Self::Pi(live) => live.next().await?,
            Self::Rpi(live) => live.next().await?,
        })
    }
}

/// A materialized, version-checked turn. Never reopen a user-supplied path in the receiver.
pub(crate) enum Delivery {
    Codex { argument: String, operation: String },
    Message(Vec<Input>),
    Compact,
}

pub(crate) enum Input {
    Text(zeroize::Zeroizing<String>),
    Png(zeroize::Zeroizing<Vec<u8>>),
}
