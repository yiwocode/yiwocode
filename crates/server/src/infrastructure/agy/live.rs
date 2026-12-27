//! Explicit local AGY conversation selection. No user input is delivered
//! until the host login, native init and workspace all match the binding.
mod process;
mod review;
#[cfg(all(test, unix))]
mod tests;
#[cfg(target_os = "linux")]
pub(crate) mod worker;
use super::{Agy, AgyError, MAX_FRAME, Phase, StreamEvent, records};
use crate::{
    infrastructure::models,
    infrastructure::{
        coding::Event,
        supervisor::{self, Owned},
    },
};
pub(crate) use process::probe;
use std::{io, num::NonZeroU64, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    time::timeout,
};
use zeroize::Zeroizing;

// Permission arrays in --settings replace host rules in 1.5.30.
// Never supply them. Headless Ask is a native refusal.
#[cfg(any(target_os = "linux", windows))]
fn options(model: &str) -> [&str; 6] {
    [
        "--mode",
        "accept-edits",
        "--model",
        model,
        "--settings",
        r#"{"enableTerminalSandbox":true}"#,
    ]
}
type Result<T> = std::result::Result<T, Error>;
#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("AGY executable not found")]
    Missing,
    #[error("AGY version unsupported")]
    Version,
    #[error("AGY signed out")]
    SignedOut,
    #[error("AGY identity mismatch")]
    Identity,
    #[error("AGY capacity exhausted")]
    Busy,
    #[error("AGY transport failed")]
    Io(#[from] io::Error),
    #[error("AGY transport timeout")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("AGY protocol failed")]
    Protocol(#[from] AgyError),
    #[error("AGY process failed")]
    Process(#[from] supervisor::Error),
    #[error("AGY worker failed")]
    Worker(#[from] tokio::task::JoinError),
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) struct Live {
    review: review::Review,
    rpc: Agy,
    guard: supervisor::Guard,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    partial: Zeroizing<Vec<u8>>,
    remaining: usize,
    turn: String,
    terminal: Option<Event>,
    revision: u16,
}

pub(crate) async fn create(path: &Path) -> Result<String> {
    timeout(Duration::from_secs(22), async {
        let mut live = Live::connect(path, None).await?;
        live.input.take();
        live.eof().await?;
        drop(live.guard.join().await?);
        Ok(format!(
            "{}/{}",
            live.rpc.identity.binding, live.rpc.identity.conversation
        ))
    })
    .await?
}

fn selector<'a>(stored: &'a str, account: &str) -> Result<&'a str> {
    let (owner, id) = stored.split_once('/').ok_or(Error::Identity)?;
    if owner != account || !records::uuid(id) {
        return Err(Error::Identity);
    }
    Ok(id)
}

// Generation one belongs to the empty creation process. Each subsequent
// generation corresponds to a writer lease. Position zero means no input yet.
fn restore(mut rpc: Agy, stored: &str, generation: i64, position: i64) -> Result<Agy> {
    let previous = u64::try_from(generation).map_err(|_| Error::Identity)?;
    let position = u64::try_from(position).map_err(|_| Error::Identity)?;
    if (previous == 0) != (position == 0) {
        return Err(Error::Identity);
    }
    let binding = rpc.identity.binding.clone();
    let cwd = rpc.identity.cwd.clone();
    rpc.identity.conversation = selector(stored, &binding)?.into();
    rpc.identity.generation = NonZeroU64::MIN
        .checked_add(previous)
        .ok_or(Error::Identity)?;
    // A partially streamed interrupted step also occupies its index.
    rpc.identity.occupied_step = position.checked_sub(1);
    let next = rpc
        .identity
        .generation
        .checked_add(1)
        .ok_or(Error::Identity)?;
    Ok(rpc.identity.resume(next, &binding, &cwd)?)
}

impl Live {
    pub(crate) fn bind(&mut self, reader: crate::infrastructure::roots::inputs::Workspace) {
        self.review.reader = Some(reader);
    }

    pub(crate) fn inventory(&self) -> Vec<&'static str> {
        if self.terminal.is_some() || self.guard.exited() {
            return vec![];
        }
        self.rpc
            .coding
            .as_ref()
            .map(|t| t.inventory())
            .unwrap_or_default()
    }

    pub(crate) fn denied(&self) -> bool {
        self.rpc.coding.as_ref().is_some_and(|tools| tools.denied)
    }
    pub(crate) fn reading(&self) -> (u16, Option<crate::domain::display::Item>) {
        if self.terminal.is_some() || self.guard.exited() {
            return (self.revision + 1, None);
        }
        (self.revision, self.rpc.step_reading())
    }

    pub(crate) fn generation(&self) -> u64 {
        self.rpc.identity.generation.get() - 1
    }

    pub(crate) fn position(&self) -> Option<i64> {
        let identity = &self.rpc.identity;
        let occupied = identity.last_step.max(identity.occupied_step)?;
        i64::try_from(occupied.checked_add(1)?).ok()
    }

    pub(crate) async fn open(
        path: &Path,
        stored: &str,
        generation: i64,
        position: i64,
    ) -> Result<Self> {
        timeout(
            Duration::from_secs(22),
            Self::connect(path, Some((stored, generation, position))),
        )
        .await?
    }

    async fn connect(path: &Path, stored: Option<(&str, i64, i64)>) -> Result<Self> {
        let model = models::agy().ok_or(Error::Identity)?;
        let (mut command, permit, account) = process::verify().await?;
        let mut rpc = Agy::local(
            NonZeroU64::MIN,
            &account,
            path.to_str().ok_or(Error::Identity)?,
        )?;
        if let Some((binding, generation, position)) = stored {
            rpc = restore(rpc, binding, generation, position)?;
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            rpc.coding = Some(Box::default());
            #[cfg(target_os = "linux")]
            {
                command = worker::wrap(&command, &rpc);
            }
            #[cfg(windows)]
            command.args(rpc.args()).args(options(model));
        }
        #[cfg(not(any(target_os="linux",windows)))]
        command.args(rpc.args()).args(["--mode","plan","--model",model,"--settings",r#"{"permissions":{"deny":["read_file(*)","write_file(*)","read_url(*)","execute_url(*)","download_url(*)","command(*)","mcp(*)"]}}"#]);
        command.current_dir(path).stdin(Stdio::piped());
        let child = Owned::launch(command, permit).await?;
        let mut live = Self {
            review: Default::default(),
            rpc,
            guard: child.guard,
            input: child.input,
            output: BufReader::new(child.output),
            partial: Zeroizing::default(),
            remaining: 4 * 1024 * 1024,
            turn: String::new(),
            terminal: None,
            revision: 0,
        };
        let line = live.line().await?;
        let init = yiwocode_protocol::checked_json(&line).map_err(AgyError::from)?;
        if init["event"] != "init"
            || init["init"]["model"] != model
            || !init["init"]["agent"].is_null()
        {
            return Err(Error::Identity);
        }
        live.rpc.feed(live.rpc.identity.generation.get(), &line)?;
        if !live.rpc.initialized || process::verify().await?.2 != account {
            return Err(Error::Identity);
        }
        Ok(live)
    }

    async fn line(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        let limit = MAX_FRAME - self.partial.len();
        (&mut self.output)
            .take(limit as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        let line = std::mem::take(&mut self.partial);
        if !line.ends_with(b"\n") {
            return Err(AgyError::Uncertain.into());
        }
        self.remaining = self
            .remaining
            .checked_sub(line.len())
            .ok_or(AgyError::Limit)?;
        Ok(line)
    }
    async fn eof(&mut self) -> Result<()> {
        if !self.output.fill_buf().await?.is_empty() {
            return Err(AgyError::Protocol.into());
        }
        Ok(())
    }
    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        if self.guard.exited() || !self.turn.is_empty() || turn.is_empty() {
            return Err(Error::Identity);
        }
        let wire = self.rpc.prompt(text)?;
        self.turn = format!("agy-{turn}");
        timeout(
            Duration::from_secs(2),
            self.input.as_mut().ok_or(Error::Identity)?.write_all(&wire),
        )
        .await??;
        Ok(())
    }
    pub(crate) fn interrupt(&mut self, id: &str) -> Result<()> {
        if self.turn != id || self.turn.is_empty() {
            return Err(AgyError::Uncertain.into());
        }
        // A result may already be buffered. Drain it under the existing
        // stop deadline and require both EOF and the matching worker exit.
        if self.guard.exited() || self.terminal.is_some() {
            return Ok(());
        }
        self.rpc
            .request_interrupt(self.rpc.identity.generation.get())?;
        // If the worker just exited, its guard still owns the exit status.
        // A disconnected signal channel alone never confirms cancellation.
        let _ = self.guard.interrupt();
        self.input.take();
        Ok(())
    }

    // Each pending read and final wait is retained across scheduler polls.
    pub(crate) async fn next(&mut self) -> Result<Event> {
        for _ in 0..32 {
            self.review.poll().await?;
            if let Some(event) = self.rpc.coding.as_mut().and_then(|t| t.events.pop_front()) {
                return Ok(event);
            }
            if self.terminal.is_some() {
                self.input.take();
                self.eof().await?;
                let exit = self.guard.join().await;
                let event = self.terminal.take().ok_or(AgyError::State)?;
                match (&event, exit) {
                    (Event::Completed(_), Ok(_)) => (),
                    (Event::Failed, Err(supervisor::Error::Rejected) | Ok(_))
                        if !self.rpc.interrupt_requested => {}
                    (Event::Interrupted, Err(supervisor::Error::ExitOneAfterInterrupt))
                        if self.rpc.phase == Phase::Interrupted => {}
                    _ => return Err(AgyError::Uncertain.into()),
                }
                return Ok(event);
            }
            let line = self.line().await?;
            let mut next = None;
            let before = self.rpc.confirmed_step();
            let events = self.rpc.feed(self.rpc.identity.generation.get(), &line)?;
            if let Some((path, edit)) = self.rpc.coding.as_mut().and_then(|t| t.sample.take()) {
                self.review.start(path, edit);
            }
            if self.rpc.confirmed_step() != before {
                self.revision = self
                    .revision
                    .checked_add(1)
                    .filter(|n| *n < 1024)
                    .ok_or(AgyError::Limit)?;
            }
            for event in events {
                match event {
                    StreamEvent::TurnStarted => next = Some(Event::Started(self.turn.clone())),
                    StreamEvent::Text(text) => next = Some(Event::Text(text)),
                    StreamEvent::MessageStarted | StreamEvent::MessageCompleted => (),
                    StreamEvent::TurnCompleted => {
                        if let Some(tools) = &mut self.rpc.coding {
                            self.review.finish(&mut tools.events);
                        }
                        self.terminal = Some(Event::Completed(None));
                    }
                    StreamEvent::TurnInterrupted => self.terminal = Some(Event::Interrupted),
                    StreamEvent::TurnFailed => self.terminal = Some(Event::Failed),
                    _ => return Err(AgyError::Unsupported.into()),
                }
            }
            if let Some(event) = next {
                return Ok(event);
            }
        }
        Err(AgyError::Limit.into())
    }
}

#[test]
fn refuse_foreign_and_invalid_native_selectors() {
    let id = "12345678-1234-4123-8123-123456789abc";
    let stored = format!("first/{id}");
    assert_eq!(selector(&stored, "first").unwrap(), id);
    assert!(selector(&stored, "second").is_err());
    assert!(selector("first/latest", "first").is_err());
}

#[test]
fn restore_requires_prior_exit_and_skips_occupied_indices() {
    const ID: &str = "12345678-1234-4123-8123-123456789abc";
    let resume = |generation, position| {
        restore(
            Agy::local(NonZeroU64::MIN, "owner", "/work").unwrap(),
            &format!("owner/{ID}"),
            generation,
            position,
        )
    };
    assert!(resume(1, 0).is_err());
    assert!(resume(0, 5).is_err());
    let mut rpc = resume(2, 5).unwrap();
    assert_eq!(rpc.identity.generation.get(), 4);
    let init = serde_json::json!({"event":"init","conversation_id":ID,"init":{"cwd":"/work","tools":[],"permission_mode":"request-review"}});
    rpc.feed(4, format!("{init}\n").as_bytes()).unwrap();
    let _wire = rpc.prompt("new").unwrap();
    let stale = serde_json::json!({"event":"step_update","step_update":{"conversation_id":ID,"step_index":4,"step_type":"user_input","state":"DONE"}});
    assert!(rpc.feed(4, format!("{stale}\n").as_bytes()).is_err());
}

#[test]
#[cfg(any(target_os = "linux", windows))]
fn agy_passes_the_host_model_as_one_argument() {
    let args = options("new/alias:1");
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--model", "new/alias:1"])
    );
}
