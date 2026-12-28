//! A single stdin submission to one exact Grok Build conversation.
//! Tools and text stream before verification. Continuation requires a verified, clean exit.
mod efforts;
mod history;
mod process;
#[cfg(all(test, unix))]
mod tests;
use super::{Grok, GrokError, GrokOutcome};
#[cfg(target_os = "linux")]
use crate::infrastructure::models;
use crate::infrastructure::{
    coding::{Event, NativeTotals},
    supervisor::{self, Owned, Permit},
};
use history::History;
pub(crate) use history::{context, inspect};
pub(crate) use process::{configuration, options, probe, probe_binding};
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
    #[error("Grok turn serialization failed")]
    Serialization(#[from] serde_json::Error),
    #[error("Grok process failed")]
    Process(#[from] supervisor::Error),
    #[error("Grok history storage failed")]
    Storage(#[from] sqlx::Error),
    #[error("Grok worker failed")]
    Worker(#[from] tokio::task::JoinError),
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

use yiwocode_protocol::native::output::Fields;
pub(crate) enum Turn {
    Ordinary,
    Outline,
    Plan,
    Structured(Fields),
    Selected(&'static str),
}

impl Turn {
    fn schema(&self, cmd: &mut Command) {
        if let Self::Structured(fields) = self {
            cmd.arg("--json-schema").arg(fields.schema().to_string());
        }
    }
}

pub(crate) enum Start {
    New,
    Resume {
        generation: i64,
        request: String,
        digest: String,
    },
    Branch {
        parent: String,
        digest: String,
    },
}

#[cfg(target_os = "linux")]
const WORKER_SOURCE: &str = "YIWOCODE_INTERNAL_GROK_SOURCE";

fn branch(cmd: &mut Command, source: &str) -> Result<()> {
    if !super::uuid(source) {
        return Err(Error::Identity);
    }
    cmd.args(["--resume", source, "--fork-session"]);
    Ok(())
}

fn set_effort(cmd: &mut Command, effort: &str) {
    if effort != "default" {
        cmd.args(["--reasoning-effort", effort]);
    }
}

#[cfg(target_os = "linux")]
const WORKER_EFFORT: &str = "YIWOCODE_INTERNAL_GROK_EFFORT";

#[cfg(any(target_os = "linux", windows))]
fn configure(cmd: &mut Command, mode: &str, id: &str, model: &str, effort: &str, turn: &Turn) {
    let plan = matches!(turn, Turn::Plan);
    turn.schema(cmd);
    set_effort(cmd, effort);
    cmd.args([
        "-m",
        model,
        "--output-format",
        "streaming-json",
        "--no-memory",
        "--no-subagents",
    ]);
    if let Turn::Selected(name) = turn {
        // Keep one recognized filter even if this host does not know the
        // requested operation, then remove the anchor before any execution.
        cmd.arg("--tools").arg(format!("read_file,{name}")).args([
            "--disallowed-tools",
            if *name == "list_dir" {
                "read_file,glob"
            } else {
                "read_file"
            },
        ]);
        if *name != "web_fetch" {
            cmd.arg("--disable-web-search");
        }
    } else {
        cmd.args([
            "--disable-web-search",
            "--tools",
            if plan {
                "read_file"
            } else {
                "read_file,write,search_replace,run_terminal_cmd"
            },
        ]);
    }
    cmd.args([
        "--permission-mode",
        if plan { "plan" } else { "dontAsk" },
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
    let Some(model) = std::env::var(models::GROK_ENV)
        .ok()
        .filter(|v| yiwocode_protocol::native::model_id(v))
    else {
        return ExitCode::from(2);
    };
    let Some(effort) = std::env::var(WORKER_EFFORT)
        .ok()
        .filter(|v| yiwocode_protocol::native::grok_effort(v))
    else {
        return ExitCode::from(2);
    };
    let turn = match std::env::var("YIWOCODE_INTERNAL_GROK_TURN").as_deref() {
        Ok("ordinary") => Turn::Ordinary,
        Ok("plan") => Turn::Plan,
        Ok(name) if name.starts_with("tool/") => {
            match yiwocode_protocol::native::turn::grok_tool(&name[5..]) {
                Some(value) => Turn::Selected(value),
                None => return ExitCode::from(2),
            }
        }
        Ok(raw) => match serde_json::from_str::<Fields>(raw) {
            Ok(fields) if fields.valid() => Turn::Structured(fields),
            _ => return ExitCode::from(2),
        },
        _ => return ExitCode::from(2),
    };
    configure(&mut cmd, mode, session, &model, &effort, &turn);
    let Ok(source) = std::env::var(WORKER_SOURCE) else {
        return ExitCode::from(2);
    };
    if !source.is_empty()
        && (mode != "--session-id" || source == session || branch(&mut cmd, &source).is_err())
    {
        return ExitCode::from(2);
    }
    supervisor::worker::run(parent, cmd, 130)
}

pub(crate) async fn create(
    workspace: &Path,
    model: &str,
    effort: &str,
    parent: Option<(String, String)>,
) -> Result<String> {
    let (_, _, owner) = timeout(Duration::from_secs(8), process::verify(model, effort)).await??;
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
        let mut history = History::open(&cwd, &id, &owner, None)?;
        if let Some((parent, digest)) = parent {
            history.inherit(&cwd, &parent, &digest)?;
            history.plan()?;
        }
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
    fields: Option<Fields>,
    effort: String,
    prompt: Zeroizing<String>,
    turn: String,
    started: bool,
    checking: Option<JoinHandle<Result<Verified>>>,
    pub(crate) denied: bool,
    pub(crate) compactable: bool,
    terminal: Option<Event>,
    request: Option<String>,
    usage: Option<NativeTotals>,
}

impl Live {
    pub(crate) async fn open(
        workspace: &Path,
        binding: &str,
        start: Start,
        tools: bool,
        model: &str,
        effort: &str,
        turn: Turn,
    ) -> Result<Self> {
        let fork = matches!(start, Start::Branch { .. });
        if fork || !matches!(turn, Turn::Ordinary) {
            let flags = options().await;
            if fork && !flags.fork
                || match &turn {
                    Turn::Ordinary => false,
                    Turn::Outline => !flags.rules,
                    Turn::Plan => !tools || !flags.plan,
                    Turn::Selected(name) => {
                        !tools
                            || !flags.selection
                            || (*name == "list_dir" && flags.bundled_directory)
                            || yiwocode_protocol::native::turn::grok_tool(name).is_none()
                    }
                    Turn::Structured(f) => !flags.schema || !f.valid(),
                }
            {
                return Err(Error::Identity);
            }
        }
        let (mut cmd, permit, owner) =
            timeout(Duration::from_secs(8), process::verify(model, effort)).await??;
        let (epoch, id) = binding.split_once('/').ok_or(Error::Identity)?;
        let (generation, prior, source) = match start {
            Start::New => (1, None, None),
            Start::Resume {
                generation,
                request,
                digest,
            } if generation > 1 => (generation, Some((request, digest)), None),
            Start::Branch { parent, digest } => {
                let (login, source) = parent.split_once('/').ok_or(Error::Identity)?;
                if login != epoch || source == id || !super::uuid(source) {
                    return Err(Error::Identity);
                }
                (1, None, Some((source.to_owned(), digest)))
            }
            _ => return Err(Error::Identity),
        };
        if epoch != owner {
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
        reader.live_model = Some(model.to_owned());
        let thread = id.to_owned();
        let parent_source = source.clone();
        let selected = matches!(turn, Turn::Selected(_));
        let history = tokio::task::spawn_blocking(move || {
            let mut history = History::open(
                &cwd,
                &thread,
                &owner,
                prior.as_ref().map(|(_, hash)| hash.as_str()),
            )?;
            if let Some((parent, digest)) = parent_source {
                history.branch_from(&cwd, &parent, &digest)?;
            }
            if selected {
                history.select()?;
            }
            Ok::<_, Error>(history)
        })
        .await??;
        // The agent host stores planning reminders in the conversation
        // but a fresh invocation needs its own read-only tool restriction.
        let planning = history.host_plan();
        let turn = if planning && matches!(turn, Turn::Ordinary) {
            if !tools || !options().await.plan {
                return Err(Error::Identity);
            }
            Turn::Plan
        } else {
            turn
        };
        let tools = tools
            && !matches!(turn, Turn::Outline)
            && !(planning && matches!(turn, Turn::Structured(_)));
        if !tools {
            if matches!(turn, Turn::Outline) {
                cmd.args([
                    "--rules",
                    "Give a short numbered outline. Do not use tools.",
                ]);
            }
            turn.schema(&mut cmd);
            set_effort(&mut cmd, effort);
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
                    let option = match &turn {
                        Turn::Ordinary => "ordinary".to_owned(),
                        Turn::Outline => return Err(Error::Identity),
                        Turn::Plan => "plan".to_owned(),
                        Turn::Selected(name) => format!("tool/{name}"),
                        Turn::Structured(fields) => serde_json::to_string(fields)?,
                    };
                    cmd.env("YIWOCODE_INTERNAL_GROK_TURN", option)
                        .env(models::GROK_ENV, model)
                        .env(WORKER_EFFORT, effort)
                        .env(WORKER_SOURCE, source.as_ref().map_or("", |(id, _)| id))
                        .args([mode, id]);
                }
                #[cfg(windows)]
                configure(&mut cmd, mode, id, model, effort, &turn);
                let mut selection = super::tools::Tools::default();
                if let Turn::Selected(name) = &turn {
                    selection.selected = Some(*name);
                }
                reader.tools = Some(Box::new(selection));
            }
        }
        if (!cfg!(target_os = "linux") || !tools)
            && let Some((parent, _)) = &source
        {
            branch(&mut cmd, parent)?;
        }
        cmd.current_dir(workspace).stdin(Stdio::piped());
        Ok(Self {
            generation,
            command: Some((cmd, permit)),
            child: None,
            reader: Some(reader),
            history: Some(history),
            fields: if let Turn::Structured(fields) = turn {
                Some(fields)
            } else {
                None
            },
            effort: effort.into(),
            prompt: Zeroizing::default(),
            turn: String::new(),
            started: false,
            checking: None,
            denied: false,
            compactable: false,
            terminal: None,
            request: None,
            usage: None,
            completed: None,
        })
    }
    pub(crate) async fn compact(&mut self, turn: &str) -> Result<()> {
        let reader = self.reader.as_mut().ok_or(Error::Identity)?;
        if !reader.resumed || reader.identity.request.is_none() || self.fields.is_some() {
            return Err(Error::Identity);
        }
        reader.compact = Some(false);
        self.start("/compact", turn).await
    }
    pub(crate) async fn start(&mut self, text: &str, turn: &str) -> Result<()> {
        let (cmd, permit) = self.command.take().ok_or(Error::Identity)?;
        let bytes = self.reader.as_mut().ok_or(Error::Identity)?.prompt(text)?;
        let history = self.history.take().ok_or(Error::Identity)?;
        let compact = self.reader.as_ref().is_some_and(|r| r.compact.is_some());
        let (history, child) = timeout(Duration::from_secs(3), async move {
            let history = tokio::task::spawn_blocking(move || -> Result<_> {
                let mut history = history;
                if compact {
                    history.before_compact()?;
                }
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
            self.compactable = reader.compactable;
            let compact = reader.compact == Some(true);
            let model = reader.live_model.take().ok_or(Error::Identity)?;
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
            let request = reader.identity.request.clone();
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
                if let Some(fields) = &self.fields {
                    let value = yiwocode_protocol::checked_json(text.as_bytes())
                        .map_err(GrokError::Json)?;
                    if !fields.accepts(&value) {
                        return Err(Error::Identity);
                    }
                }
                self.request = resume.request;
                if !compact {
                    self.usage = report.counters.usage().map(NativeTotals::grok);
                }
                text
            };
            self.denied = tools.denied;
            let history = self.history.take().ok_or(Error::Identity)?;
            let prompt = std::mem::take(&mut self.prompt);
            let effort = std::mem::take(&mut self.effort);
            self.checking = Some(tokio::task::spawn_blocking(move || {
                if compact {
                    return Ok((history.finish_compact(&model)?, None));
                }
                let digest = history.finish(history::TurnReceipt {
                    prompt: &prompt,
                    reply: &text,
                    calls: &tools.calls,
                    refused,
                    model: &model,
                    effort: &effort,
                    request: request.as_deref(),
                })?;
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
    configure(
        &mut cmd,
        "--resume",
        "id",
        "new/alias:1",
        "default",
        &Turn::Ordinary,
    );
    assert_eq!(cmd.get_args().nth(1).unwrap(), "new/alias:1");
    assert!(!cmd.get_args().any(|arg| arg == "--reasoning-effort"));
    let mut selected = Command::new("grok");
    configure(
        &mut selected,
        "--resume",
        "id",
        "new/alias:1",
        "low",
        &Turn::Ordinary,
    );
    assert_eq!(selected.get_args().nth(1).unwrap(), "low");
}
