//! A single stdin submission to one exact Grok Build conversation.
//! Tools and text stream before verification. Continuation requires a verified, clean exit.
mod history;
mod process;
#[cfg(all(test, unix))]
mod tests;
use super::{Grok, GrokError, GrokOutcome};
use crate::{
    infrastructure::models,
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
    #[cfg(not(any(target_os = "linux", windows)))]
    #[error("Grok tools unavailable on this platform")]
    ToolsUnavailable,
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

#[cfg(any(target_os = "linux", windows))]
fn configure(cmd: &mut Command, mode: &str, id: &str, model: &str) {
    cmd.args([
        "-m",
        model,
        "--output-format",
        "streaming-json",
        "--no-memory",
        "--no-subagents",
        "--disable-web-search",
        "--tools",
        "read_file,write,search_replace,run_terminal_cmd",
        "--permission-mode",
        "dontAsk",
        "-p",
        "-",
        mode,
        id,
    ]);
}

#[cfg(target_os = "linux")]
pub(crate) fn run(parent: &str, mode: &str, session: &str) -> std::process::ExitCode {
    use std::process::ExitCode;
    if !super::uuid(session) || !matches!(mode, "--session-id" | "--resume") {
        return ExitCode::from(2);
    }
    let Ok([mut cmd, _]) = process::commands() else {
        return ExitCode::from(2);
    };
    let Some(model) = models::grok() else {
        return ExitCode::from(2);
    };
    configure(&mut cmd, mode, session, model);
    supervisor::worker::run(parent, cmd, 130)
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

type Verified = (String, Option<Event>);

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
    checking: Option<JoinHandle<Result<Verified>>>,
    pub(crate) denied: bool,
    terminal: Option<Event>,
    request: Option<String>,
    usage: Option<NativeTotals>,
}

impl Live {
    pub(crate) async fn open(
        workspace: &Path,
        binding: &str,
        generation: i64,
        prior: Option<(String, String)>,
        tools: bool,
    ) -> Result<Self> {
        let model = models::grok().ok_or(Error::Model)?;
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
        if !tools {
            cmd.args(["-m", model, "--disallowed-tools", "write"])
                .args(reader.args());
        } else {
            #[cfg(not(any(target_os = "linux", windows)))]
            return Err(Error::ToolsUnavailable);
            #[cfg(any(target_os = "linux", windows))]
            {
                let mode = if reader.resumed {
                    "--resume"
                } else {
                    "--session-id"
                };
                #[cfg(target_os = "linux")]
                {
                    cmd = supervisor::worker::wrap(&cmd, "--internal-grok-worker");
                    cmd.env(models::GROK_ENV, model).args([mode, id]);
                }
                #[cfg(windows)]
                configure(&mut cmd, mode, id, model);
                reader.tools = Some(Default::default());
            }
        }
        cmd.current_dir(workspace).stdin(Stdio::piped());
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
            denied: false,
            terminal: None,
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

    pub(crate) fn rate_limited(&self) -> bool {
        self.reader
            .as_ref()
            .is_some_and(|reader| reader.rate_limited)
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
        if let Some(event) = self.terminal.take() {
            return Ok(event);
        }
        let child = self.child.as_mut().ok_or(Error::Identity)?;
        if !self.started {
            self.started = true;
            return Ok(Event::Started(self.turn.clone()));
        }
        if self.checking.is_none() {
            let reader = self.reader.as_mut().ok_or(Error::Identity)?;
            let mut buf = Zeroizing::new([0; 8192]);
            loop {
                if let Some(event) = reader.pending.pop_front() {
                    return Ok(event);
                }
                let len = child.output.read(&mut buf[..]).await?;
                if len == 0 {
                    break;
                }
                reader.feed(self.generation as u64, &buf[..len])?;
            }
            let exit = child.guard.join().await;
            let mut reader = self.reader.take().ok_or(Error::Identity)?;
            let tools = reader.tools.take().unwrap_or_default();
            if reader.phase == super::Phase::InterruptEnd
                && reader.line.is_empty()
                && matches!(exit, Err(supervisor::Error::ExitOneAfterInterrupt))
            {
                return Ok(Event::Interrupted);
            }
            drop(exit?);
            if reader.phase == super::Phase::Cancelled && reader.line.is_empty() && !tools.refused {
                return Ok(Event::Interrupted);
            }
            let refused = reader.phase == super::Phase::Cancelled;
            let text = if refused {
                if !tools.complete() {
                    return Err(Error::Identity);
                }
                std::mem::take(&mut *reader.text)
            } else {
                let report = reader.finish_report(true)?;
                let GrokOutcome::Completed { text, resume } = report.outcome else {
                    return Err(Error::Identity);
                };
                self.request = resume.request;
                self.usage = report.counters.usage().map(NativeTotals::grok);
                text
            };
            self.denied = tools.denied;
            let history = self.history.take().ok_or(Error::Identity)?;
            let prompt = std::mem::take(&mut self.prompt);
            self.checking = Some(tokio::task::spawn_blocking(move || {
                let digest = history.finish(&prompt, &text, &tools.calls, refused)?;
                Ok((digest, tools.patch()))
            }));
        }
        let (digest, patch) = self.checking.as_mut().ok_or(Error::Identity)?.await??;
        self.checking = None;
        let terminal = if let Some(request) = self.request.take() {
            self.completed = Some((request.to_ascii_lowercase(), digest));
            Event::Completed(self.usage.take())
        } else {
            Event::Interrupted
        };
        if let Some(patch) = patch {
            self.terminal = Some(terminal);
            return Ok(patch);
        }
        Ok(terminal)
    }
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn grok_passes_the_host_model_as_one_argument() {
    let mut cmd = Command::new("grok");
    configure(&mut cmd, "--resume", "id", "new/alias:1");
    assert_eq!(cmd.get_args().nth(1).unwrap(), "new/alias:1");
}
