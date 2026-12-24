//! A single stdin submission to one exact Grok Build conversation. Only
//! visible text streams. Continuation requires a verified, clean exit.
mod history;
mod process;
#[cfg(all(test, unix))]
mod tests;
use super::{Grok, GrokError, GrokOutcome};
use crate::{
    domain::native::GROK_MODEL,
    infrastructure::{
        coding::{Event, NativeTotals},
        supervisor::{self, Owned, Permit},
    },
};
use history::History;
pub(crate) use process::probe;
use std::{
    io,
    num::NonZeroU64,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinHandle,
    time::timeout,
};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, Error>;
#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("Grok executable not found")]
    Missing,
    #[error("Grok model unavailable")]
    Model,
    #[error("Grok version unsupported")]
    Version,
    #[error("Grok signed out")]
    SignedOut,
    #[error("Grok identity mismatch")]
    Identity,
    #[error("Grok capacity exhausted")]
    Busy,
    #[error("Grok transport failed")]
    Io(#[from] io::Error),
    #[error("Grok transport timeout")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("Grok protocol failed")]
    Protocol(#[from] GrokError),
    #[error("Grok process failed")]
    Process(#[from] supervisor::Error),
    #[error("Grok worker failed")]
    Worker(#[from] tokio::task::JoinError),
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) async fn create(workspace: &Path) -> Result<String> {
    let (_, _, owner) = timeout(Duration::from_secs(8), process::verify()).await??;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(io::Error::other)?;
    raw[6] = raw[6] & 15 | 64;
    raw[8] = raw[8] & 63 | 128;
    let hex = format!("{:032x}", u128::from_be_bytes(raw));
    let id = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    let cwd = workspace.to_str().ok_or(Error::Identity)?.to_owned();
    tokio::task::spawn_blocking(move || {
        History::open(&cwd, &id, &owner, None)?;
        Ok(format!("{owner}/{id}"))
    })
    .await?
}

pub(crate) struct Live {
    pub(crate) generation: i64,
    pub(crate) completed: Option<(String, String)>,
    command: Option<(Command, Permit)>,
    child: Option<Owned>,
    reader: Option<Grok>,
    history: Option<History>,
    prompt: Zeroizing<String>,
    turn: String,
    started: bool,
    checking: Option<JoinHandle<Result<String>>>,
    request: Option<String>,
    usage: Option<NativeTotals>,
}

impl Live {
    pub(crate) async fn open(
        workspace: &Path,
        binding: &str,
        generation: i64,
        prior: Option<(String, String)>,
    ) -> Result<Self> {
        let (mut cmd, permit, owner) = timeout(Duration::from_secs(8), process::verify()).await??;
        let (epoch, id) = binding.split_once('/').ok_or(Error::Identity)?;
        if epoch != owner || generation < 1 || (generation == 1) != prior.is_none() {
            return Err(Error::Identity);
        }
        let cwd = workspace.to_str().ok_or(Error::Identity)?.to_owned();
        let n = NonZeroU64::new(generation as u64).ok_or(Error::Identity)?;
        let mut reader = Grok::new(n, binding, &cwd, id)?;
        if let Some((request, _)) = &prior {
            if !super::uuid(request) {
                return Err(Error::Identity);
            }
            reader.resumed = true;
            reader.identity.request = Some(request.clone());
        }
        reader.live = true;
        cmd.current_dir(workspace)
            .args(["-m", GROK_MODEL, "--disallowed-tools", "write"])
            .args(reader.args())
            .stdin(Stdio::piped());
        let id = id.to_owned();
        let history = tokio::task::spawn_blocking(move || {
            History::open(
                &cwd,
                &id,
                &owner,
                prior.as_ref().map(|(_, hash)| hash.as_str()),
            )
        })
        .await??;
        Ok(Self {
            generation,
            command: Some((cmd, permit)),
            child: None,
            reader: Some(reader),
            history: Some(history),
            prompt: Zeroizing::default(),
            turn: String::new(),
            started: false,
            checking: None,
            request: None,
            usage: None,
            completed: None,
        })
    }
    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        let (cmd, permit) = self.command.take().ok_or(Error::Identity)?;
        let bytes = self.reader.as_mut().ok_or(Error::Identity)?.prompt(text)?;
        let history = self.history.take().ok_or(Error::Identity)?;
        let (history, child) = timeout(Duration::from_secs(3), async move {
            let history = tokio::task::spawn_blocking(move || -> Result<_> {
                history.check()?;
                Ok(history)
            })
            .await??;
            let mut child = Owned::launch(cmd, permit).await?;
            child
                .input
                .take()
                .ok_or(Error::Identity)?
                .write_all(&bytes)
                .await?;
            Ok::<_, Error>((history, child))
        })
        .await??;
        self.history = Some(history);
        self.child = Some(child);
        self.turn = format!("grok-{turn}");
        self.prompt.push_str(text);
        Ok(())
    }

    pub(crate) fn interrupt(&mut self, turn: &str) -> Result<()> {
        if self.turn != turn {
            return Err(Error::Identity);
        }
        let child = self.child.as_ref().ok_or(Error::Identity)?;
        if !child.guard.exited() {
            child.guard.interrupt()?;
        }
        Ok(())
    }

    // Each poll can be dropped. Keep EOF, the worker join and history check
    // in the receiver. Never promote an interrupted pipe to native success.
    pub(crate) async fn next(&mut self) -> Result<Event> {
        let child = self.child.as_mut().ok_or(Error::Identity)?;
        if !self.started {
            self.started = true;
            return Ok(Event::Started(self.turn.clone()));
        }
        if self.checking.is_none() {
            let reader = self.reader.as_mut().ok_or(Error::Identity)?;
            let mut buf = Zeroizing::new([0; 8192]);
            loop {
                let len = child.output.read(&mut buf[..]).await?;
                if len == 0 {
                    break;
                }
                let offset = reader.text.len();
                reader.feed(self.generation as u64, &buf[..len])?;
                if reader.text.len() > offset {
                    return Ok(Event::Text(reader.text[offset..].to_owned()));
                }
            }
            drop(child.guard.join().await?);
            let report = self
                .reader
                .take()
                .ok_or(Error::Identity)?
                .finish_report(true)?;
            let GrokOutcome::Completed { text, resume } = report.outcome else {
                return Ok(Event::Interrupted);
            };
            self.request = resume.request;
            self.usage = report.counters.usage().map(NativeTotals::grok);
            let history = self.history.take().ok_or(Error::Identity)?;
            let prompt = std::mem::take(&mut self.prompt);
            self.checking = Some(tokio::task::spawn_blocking(move || {
                history.finish(&prompt, &text)
            }));
        }
        let digest = self.checking.as_mut().ok_or(Error::Identity)?.await??;
        self.checking = None;
        self.completed = Some((
            self.request
                .take()
                .ok_or(Error::Identity)?
                .to_ascii_lowercase(),
            digest,
        ));
        Ok(Event::Completed(self.usage.take()))
    }
}
