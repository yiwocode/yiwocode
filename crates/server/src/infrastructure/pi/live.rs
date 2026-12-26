//! One supervised Pi SDK run per durable delivery. No transcript leaves the
//! native directory except authorized answer and display deltas and validated usage.
pub(crate) mod dialogs;
mod process;
#[cfg(test)]
mod tests;

use crate::{
    application::login::follow_up::{Key, LiveAction, Submission},
    domain::{
        display::{
            MAX,
            Measurement::{Estimated, Native},
            context::{ContextReading, ContextUpdate},
            usage::Count,
        },
        native::{Model, Probe, Status, rpi_target},
    },
    infrastructure::{
        coding::{ChildStage, Event, NativeTotals},
        data, supervisor,
    },
};
use serde::Deserialize;
use serde_json::json;
use std::{io, path::Path, time::Duration};
use tokio::time::timeout;

const VERSION: &str = "1.11.0";
type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("Pi SDK or Node not installed")]
    Missing,
    #[error("unsupported Pi SDK")]
    Unsupported,
    #[error("Pi model unavailable")]
    Model,
    #[error("inconsistent Pi SDK observation")]
    Protocol,
    #[error("Pi SDK transport failed")]
    Io(#[from] io::Error),
    #[error("Pi SDK frame failed")]
    Json(#[from] serde_json::Error),
    #[error("Pi SDK timeout")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("Pi SDK process failed")]
    Process(#[from] supervisor::Error),
    #[error("Pi SDK directory failed")]
    Directory(#[from] data::DirectoryError),
    #[error("Pi SDK initialization failed")]
    Worker(#[from] tokio::task::JoinError),
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Frame {
    Missing,
    Ready {
        id: String,
        model: String,
        effort: String,
        used: Option<u64>,
        limit: u64,
    },
    Started {
        entry: String,
    },
    Withdrawn,
    Extension {
        request: serde_json::Value,
    },
    Answered {
        key: u64,
    },
    ChildRequest,
    ChildStarted {
        id: String,
        call: String,
    },
    ChildEnded {
        id: String,
        call: String,
        state: String,
    },
    ThinkingStart,
    ThinkingEnd,
    ThinkingDelta {
        text: String,
    },
    Text {
        text: String,
    },
    Context {
        used: Option<u64>,
        limit: u64,
    },
    Consumed {
        attempt: String,
        turn: String,
        generation: i64,
        mode: String,
        entry: String,
    },
    End {
        reason: String,
        removed: Option<Removed>,
        hash: String,
        inputs: u64,
        outputs: u64,
    },
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub(crate) struct Prior<'a> {
    pub subagent: bool,
    pub directory: &'a Path,
    pub id: &'a str,
    pub history: Option<&'a str>,
    pub generation: i64,
}

async fn initialize(cwd: &Path, prior: Option<&Prior<'_>>) -> Result<(Live, Model)> {
    let directory = prior.map(|p| p.directory.to_owned());
    let mut pipe = process::Pipe::launch(directory.clone()).await?;
    #[cfg(target_os = "linux")]
    let tools = if let Some(prior) = prior.filter(|p| !p.subagent)
        && crate::infrastructure::coding::workspace::sandbox_available().await
    {
        crate::infrastructure::coding::workspace::Workspace::open(
            prior.directory.parent().ok_or(Error::Protocol)?,
            cwd,
            "Pi",
        )?
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let workspace = tools.as_ref().map(|tools| tools.directory());
    #[cfg(not(target_os = "linux"))]
    let workspace: Option<&Path> = None;
    pipe.send(json!({"workspace":workspace,"subagent":prior.is_some_and(|p|p.subagent),"cwd":cwd,"directory":directory,"id":prior.map(|p|p.id),"history":prior.and_then(|p|p.history)})).await?;
    let frame = pipe.read().await?;
    if matches!(frame, Frame::Missing) {
        return Err(Error::Model);
    }
    let Frame::Ready {
        id,
        model,
        effort,
        used,
        limit,
    } = frame
    else {
        return Err(Error::Protocol);
    };
    if !valid_id(&id)
        || prior.is_some_and(|p| p.id != id)
        || rpi_target(&model, &effort).is_none()
        || limit == 0
        || limit > MAX
        || used.is_some_and(|n| n > MAX)
    {
        return Err(Error::Protocol);
    }
    if prior.is_none() {
        pipe.finish().await?
    }
    let target = Model {
        id: model,
        efforts: vec![effort.clone()],
        default_effort: effort,
        inputs: vec!["text"],
    };
    Ok((
        Live {
            #[cfg(target_os = "linux")]
            tools,
            pipe,
            child: if prior.is_some_and(|p| p.subagent) {
                Child::Ready
            } else {
                Child::Disabled
            },
            id,
            generation: prior.map_or(0, |p| p.generation),
            turn: None,
            entry: None,
            dialogs: dialogs::Dialogs::new(prior.map_or(0, |p| p.generation as u64)),
            receipt: Receipt::default(),
            interrupted: false,
            revision: 1,
            used,
            limit,
            bytes: 0,
            terminal: None,
            history: None,
        },
        target,
    ))
}

pub(crate) async fn probe() -> Probe {
    let root = if cfg!(windows) {
        Path::new(r"C:\")
    } else {
        Path::new("/")
    };
    let (status, version, models) =
        match timeout(Duration::from_millis(3800), initialize(root, None)).await {
            Ok(Ok((_, model))) => (Status::Ready, Some(VERSION.into()), vec![model]),
            Ok(Err(Error::Missing)) => (Status::Missing, None, vec![]),
            Ok(Err(Error::Unsupported)) => (Status::Unsupported, None, vec![]),
            Ok(Err(Error::Model)) => (Status::MissingModel, Some(VERSION.into()), vec![]),
            _ => (Status::Unavailable, None, vec![]),
        };
    Probe {
        profile_revision: None,
        status,
        version,
        models,
    }
}

pub(crate) async fn create(cwd: &Path, model: &str, effort: &str) -> Result<String> {
    let (live, target) = timeout(Duration::from_secs(5), initialize(cwd, None)).await??;
    if target.id != model || target.default_effort != effort {
        return Err(Error::Model);
    }
    Ok(live.id)
}

pub(crate) struct Live {
    dialogs: dialogs::Dialogs,
    #[cfg(target_os = "linux")]
    tools: Option<crate::infrastructure::coding::workspace::Workspace>,
    child: Child,
    pipe: process::Pipe,
    id: String,
    pub generation: i64,
    turn: Option<String>,
    entry: Option<String>,
    receipt: Receipt,
    interrupted: bool,
    revision: u16,
    used: Option<u64>,
    limit: u64,
    bytes: usize,
    terminal: Option<Event>,
    pub history: Option<String>,
}

impl Live {
    pub(crate) async fn open(
        cwd: &Path,
        model: &str,
        effort: &str,
        prior: Prior<'_>,
    ) -> Result<Self> {
        if !valid_id(prior.id) || prior.generation <= 0 {
            return Err(Error::Protocol);
        }
        let (live, target) =
            timeout(Duration::from_secs(6), initialize(cwd, Some(&prior))).await??;
        if target.id != model || target.default_effort != effort {
            return Err(Error::Model);
        }
        Ok(live)
    }
    pub(crate) fn reading(&self) -> (u16, ContextUpdate<'static>) {
        let count = |tokens| Count {
            tokens,
            source: Native,
        };
        (
            self.revision,
            ContextUpdate::Reading(ContextReading {
                used: self.used.map(|tokens| Count {
                    tokens,
                    source: Estimated,
                }),
                limit: Some(count(self.limit)),
                aligned: true,
                complete_partition: false,
                parts: &[],
            }),
        )
    }
    pub(crate) async fn start(&mut self, text: &str, turn: &str, attempt: &str) -> Result<()> {
        if self.turn.is_some() || !crate::infrastructure::coding::valid_prompt(text) {
            return Err(Error::Protocol);
        }
        self.turn = Some(turn.into());
        self.pipe.send(json!({"type":"start","text":text,"turn":turn,"attempt":attempt,"generation":self.generation})).await
    }
    // Only used after an SDK end, history validation and process exit.
    pub(crate) fn removed(&self) -> Option<&(Key, LiveAction)> {
        self.receipt
            .pending
            .as_ref()
            .filter(|_| !self.receipt.consumed && self.history.is_some())
    }

    pub(crate) async fn interrupt(&mut self, _native: &str) -> Result<()> {
        self.interrupted = true;
        #[cfg(target_os = "linux")]
        drop(self.tools.take());
        self.pipe
            .send(json!({"type":"abort","turn":self.turn,"generation":self.generation}))
            .await
    }
    pub(crate) async fn grant_child(&mut self) -> Result<()> {
        if self.interrupted || !matches!(self.child, Child::Requested) {
            return Err(Error::Protocol);
        }
        self.child = Child::Allowed;
        self.pipe
            .send(json!({"type":"grant_child","turn":self.turn,"generation":self.generation}))
            .await
    }

    pub(crate) fn accepts_input(&self) -> bool {
        self.entry.is_some()
            && self.receipt.pending.is_none()
            && !self.interrupted
            && self.terminal.is_none()
    }
    pub(crate) async fn submit(&mut self, mode: LiveAction, input: Submission) -> Result<()> {
        if !self.accepts_input()
            || Some(&input.key.turn) != self.turn.as_ref()
            || input.key.generation != self.generation
            || !crate::infrastructure::coding::valid_prompt(&input.text)
        {
            return Err(Error::Protocol);
        }
        let op = match mode {
            LiveAction::Steer => "steer",
            LiveAction::FollowUp => "follow_up",
        };
        let frame = json!({"type":op,"turn":input.key.turn,"generation":input.key.generation,"attempt":input.key.attempt,"text":input.text.as_str()});
        self.receipt.pending = Some((input.key, mode));
        self.pipe.send(frame).await
    }
    #[cfg(target_os = "linux")]
    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<()> {
        self.tools
            .as_mut()
            .ok_or(Error::Protocol)?
            .decide(key, allow)
            .await?;
        Ok(())
    }

    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<()> {
        if self.interrupted || self.entry.is_none() {
            return Err(Error::Protocol);
        }
        let response = self.dialogs.answer(key, value)?;
        self.pipe.send(json!({"type":"answer","turn":self.turn,"generation":self.generation,"key":key,"response":response})).await
    }

    pub(crate) async fn next(&mut self) -> Result<Event> {
        loop {
            if self.terminal.is_some() {
                self.pipe.finish().await?;
                return self.terminal.take().ok_or(Error::Protocol);
            }
            #[cfg(target_os = "linux")]
            // The RPC response and the next tool arrive on separate transports.
            // Confirm the answer before admitting the next workspace request.
            let frame = if let Some(tools) = &mut self.tools
                && self.entry.is_some()
                && !self.dialogs.pending()
            {
                tokio::select! {biased;
                    event=tools.next()=>return Ok(event?),
                    frame=self.pipe.read()=>frame?,
                }
            } else {
                self.pipe.read().await?
            };
            #[cfg(not(target_os = "linux"))]
            let frame = self.pipe.read().await?;
            if let Some(event) = self.observe(frame)? {
                return Ok(event);
            }
        }
    }

    fn observe(&mut self, frame: Frame) -> Result<Option<Event>> {
        use crate::domain::display::thinking::Signal;
        match frame {
            Frame::Started { entry } if self.entry.is_none() && valid_entry(&entry) => {
                let native = format!("{}-{entry}", self.id);
                self.entry = Some(entry);
                return Ok(Some(Event::Started(native)));
            }
            _ if self.entry.is_none() => return Err(Error::Protocol),
            Frame::Context { used, limit }
                if limit == self.limit && used.is_none_or(|n| n <= MAX) =>
            {
                self.used = used;
                self.revision = self.revision.checked_add(1).ok_or(Error::Protocol)?;
            }
            Frame::Withdrawn if self.dialogs.pending() => {
                return Ok(Some(Event::UnsupportedQuestion));
            }
            Frame::Extension { request } if matches!(self.child, Child::Disabled) => {
                if !self.interrupted {
                    return self.dialogs.request(request).map(Some);
                }
            }
            Frame::Answered { key } => return self.dialogs.resolve(key).map(Some),
            Frame::ChildRequest if matches!(self.child, Child::Ready) => {
                self.child = Child::Requested;
                return Ok(Some(Event::ChildRequest));
            }
            child @ (Frame::ChildStarted { .. } | Frame::ChildEnded { .. }) => {
                return self
                    .child
                    .accept(&self.id, child)
                    .map(|stage| Some(Event::Child(stage)));
            }
            Frame::ThinkingStart => return Ok(Some(Event::Thinking(Signal::Start))),
            Frame::ThinkingEnd => return Ok(Some(Event::Thinking(Signal::End))),
            Frame::ThinkingDelta { text } => return Ok(Some(Event::Thinking(Signal::Delta(text)))),
            Frame::Text { text } if !text.is_empty() && self.bytes + text.len() <= 65536 => {
                self.bytes += text.len();
                return Ok(Some(Event::Text(text)));
            }
            input @ Frame::Consumed { .. } => {
                return self.receipt.consume(self.entry.as_deref(), input).map(Some);
            }
            Frame::End {
                reason,
                removed,
                hash,
                inputs,
                outputs,
            } if hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && inputs <= MAX
                && outputs <= MAX =>
            {
                if matches!(self.child, Child::Running { .. })
                    || (self.dialogs.pending() && !self.interrupted)
                {
                    return Err(Error::Protocol);
                }
                #[cfg(target_os = "linux")]
                if self.tools.as_ref().is_some_and(|tools| !tools.idle()) {
                    return Err(Error::Protocol);
                }
                self.receipt.verify_end(removed)?;
                self.history = Some(hash);
                self.terminal = Some(match reason.as_str() {
                    "stop" if self.bytes > 0 => Event::Completed(Some(NativeTotals::Pi {
                        input: inputs,
                        output: outputs,
                    })),
                    "aborted" if self.interrupted => Event::Interrupted,
                    "error" => Event::Failed,
                    _ => return Err(Error::Protocol),
                })
            }
            _ => return Err(Error::Protocol),
        }
        Ok(None)
    }
}

enum Child {
    Disabled,
    Ready,
    Requested,
    Allowed,
    Running { id: String, call: String },
    Ended,
}

impl Child {
    fn accept(&mut self, parent: &str, frame: Frame) -> Result<ChildStage> {
        match frame {
            Frame::ChildStarted { id, call }
                if matches!(self, Self::Allowed)
                    && valid_id(&id)
                    && !parent.eq_ignore_ascii_case(&id)
                    && !call.trim().is_empty()
                    && call.len() <= 256
                    && !call.chars().any(char::is_control) =>
            {
                *self = Self::Running { id, call };
                Ok(ChildStage::Spawned)
            }
            Frame::ChildEnded { id, call, state } if matches!(self, Self::Running {id:running,call:tool} if *running == id && *tool == call) =>
            {
                let stage = match state.as_str() {
                    "completed" => ChildStage::Completed,
                    "interrupted" => ChildStage::Interrupted,
                    "failed" => ChildStage::Failed,
                    _ => return Err(Error::Protocol),
                };
                *self = Self::Ended;
                Ok(stage)
            }
            _ => Err(Error::Protocol),
        }
    }
}

fn valid_entry(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Removed {
    attempt: String,
    generation: i64,
    turn: String,
    mode: String,
}

#[derive(Default)]
struct Receipt {
    pending: Option<(Key, LiveAction)>,
    consumed: bool,
}

impl Receipt {
    fn verify_end(&self, removed: Option<Removed>) -> Result<()> {
        match (&self.pending, self.consumed, removed) {
            (None, false, None) | (Some(_), true, None) => Ok(()),
            (Some((key, action)), false, Some(r))
                if key.attempt == r.attempt
                    && key.generation == r.generation
                    && key.turn == r.turn
                    && matches!(
                        (action, r.mode.as_str()),
                        (LiveAction::Steer, "steer") | (LiveAction::FollowUp, "follow_up")
                    ) =>
            {
                Ok(())
            }
            _ => Err(Error::Protocol),
        }
    }

    fn consume(&mut self, parent: Option<&str>, frame: Frame) -> Result<Event> {
        let Frame::Consumed {
            attempt,
            turn,
            generation,
            mode,
            entry,
        } = frame
        else {
            return Err(Error::Protocol);
        };
        let (key, action) = self.pending.as_ref().ok_or(Error::Protocol)?;
        if self.consumed
            || !valid_entry(&entry)
            || parent.is_none_or(|id| id == entry)
            || key.turn != turn
            || key.generation != generation
            || key.attempt != attempt
            || !matches!(
                (action, mode.as_str()),
                (LiveAction::Steer, "steer") | (LiveAction::FollowUp, "follow_up")
            )
        {
            return Err(Error::Protocol);
        }
        self.consumed = true;
        Ok(Event::Consumed(key.clone(), *action))
    }
}
