//! Version-pinned host discovery and controlled RPC launches. No client can
//! supply a program, environment, extra argument or arbitrary history path.
use super::{Error, MAX_FRAME, Result, Rpi, RpiError, Value, session};
use crate::{
    domain::native::{Model, Probe, Status, rpi_target},
    infrastructure::supervisor::{self, Owned, Permit},
};
use std::{
    env, io,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::Semaphore,
    time::timeout,
};
use zeroize::Zeroizing;

pub(super) const PREAMBLE: &str =
    "Respond to the user in plain text. Tools and workspace access are disabled.";
pub(super) const CODING: &str = "Use the provided workspace tools when asked to code. Use relative paths and request only necessary operations. Each call requires approval. After denial stop that action for this turn. If the user explicitly asks again in a later turn, request a new call and wait for fresh approval. Report actual test results.";
const VERSION: &str = "0.1.11";
const NO_MODELS: &[u8] =
    b"No models available. Use /login to log into a provider via OAuth or API key. See:";

fn commands() -> Result<(Command, Command)> {
    let search = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = env::split_paths(&search)
        .filter(|d| d.is_absolute())
        .collect();
    let name = if cfg!(windows) { "rpi.exe" } else { "rpi" };
    let mut program = None;
    for dir in &dirs {
        let candidate = dir.join(name);
        match candidate.metadata() {
            Ok(m) if m.is_file() => {
                program = Some(candidate);
                break;
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let program = program.ok_or(Error::Missing)?;
    let build = || -> Result<Command> {
        let mut cmd = Command::new(&program);
        cmd.current_dir(program.ancestors().last().ok_or(RpiError::State)?)
            .env_clear()
            .env("PATH", env::join_paths(&dirs).map_err(io::Error::other)?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "HOME",
            "RPI_CODING_AGENT_DIR",
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = env::var_os(key) {
                if !Path::new(&value).is_absolute() {
                    return Err(RpiError::State.into());
                }
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    };
    Ok((build()?, build()?))
}

async fn bounded(stream: impl AsyncRead + Unpin, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut buffer = Zeroizing::default();
    stream
        .take(limit as u64 + 1)
        .read_to_end(&mut buffer)
        .await?;
    if buffer.len() > limit {
        return Err(RpiError::Limit.into());
    }
    Ok(buffer)
}

async fn verified(slots: &'static Semaphore) -> Result<(Command, Permit)> {
    let permit = slots.try_acquire().map_err(|_| RpiError::Limit)?;
    let (permit, cmd) = tokio::task::spawn_blocking(move || (permit, commands())).await?;
    let (mut check, mut cmd) = cmd?;
    check.arg("--version");
    let child = Owned::launch(check, permit).await?;
    let raw = bounded(child.output, 128).await?;
    let permit = child.guard.wait().await?;
    if raw.trim_ascii_end() != VERSION.as_bytes() {
        return Err(Error::Unsupported);
    }
    cmd.stdin(Stdio::piped()).args([
        "--offline",
        "--mode",
        "rpc",
        // 0.1.11 ignores project-local configuration under this flag.
        "--no-approve",
        "--no-extensions",
        "--no-skills",
        "--no-prompt-templates",
        "--no-themes",
        "--no-context-files",
    ]);
    Ok((cmd, permit))
}

pub(super) fn target(model: &str, effort: &str) -> Result<Rpi> {
    let (provider, id) = rpi_target(model, effort).ok_or(RpiError::Model)?;
    Ok(Rpi::new(NonZeroU64::MIN, provider, id)?)
}

pub(super) fn inspect(frame: &Value) -> Result<Model> {
    let data = &frame["data"];
    let model = &data["model"];
    let provider = model["provider"].as_str().ok_or(RpiError::Model)?;
    let id = model["id"].as_str().ok_or(RpiError::Model)?;
    let effort = data["thinkingLevel"].as_str().ok_or(RpiError::Model)?;
    let id = format!("{provider}/{id}");
    let mut rpc = target(&id, effort)?;
    rpc.probe()?;
    rpc.accept(frame)?;
    if !rpc.ready()
        || !rpc.native_id().is_some_and(session::valid_id)
        || data["messageCount"] != 0
        || !data["sessionFile"].is_null()
        || !model["input"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == "text"))
    {
        return Err(RpiError::Protocol.into());
    }
    Ok(Model {
        id,
        efforts: vec![effort.to_owned()],
        default_effort: effort.to_owned(),
        inputs: vec!["text"],
    })
}

async fn discover() -> Result<Model> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let (mut cmd, permit) = verified(&SLOTS).await?;
    cmd.args([
        "--no-tools",
        "--no-mcp",
        "--system-prompt",
        PREAMBLE,
        "--no-session",
    ])
    .stderr(Stdio::piped());
    let child = Owned::launch(cmd, permit).await?;
    let mut input = child.input.ok_or(RpiError::State)?;
    let write = input
        .write_all(b"{\"type\":\"get_state\",\"id\":\"1-1\"}\n")
        .await;
    drop(input);
    let diagnostic = child.diagnostic.ok_or(RpiError::State)?;
    let (out, err) = tokio::try_join!(bounded(child.output, MAX_FRAME), bounded(diagnostic, 4096))?;
    match child.guard.wait().await {
        Err(supervisor::Error::Rejected)
            if out.is_empty()
                && err
                    .split(|b| *b == b'\n')
                    .next()
                    .is_some_and(|line| line.trim_ascii_end() == NO_MODELS) =>
        {
            return Err(Error::MissingModel);
        }
        result => drop(result?),
    }
    write?;
    let line = out.strip_suffix(b"\n").ok_or(RpiError::Protocol)?;
    inspect(&yiwocode_protocol::checked_json(line).map_err(RpiError::from)?)
}

/// Report only a bounded text target. This observation proves no login or grant.
pub(crate) async fn probe() -> Probe {
    let (status, version, models) = match timeout(Duration::from_millis(3800), discover()).await {
        Ok(Ok(model)) => (Status::Ready, Some(VERSION.into()), vec![model]),
        Ok(Err(Error::Missing)) => (Status::Missing, None, vec![]),
        Ok(Err(Error::Unsupported)) => (Status::Unsupported, None, vec![]),
        Ok(Err(Error::MissingModel)) => (Status::MissingModel, Some(VERSION.into()), vec![]),
        _ => (Status::Unavailable, None, vec![]),
    };
    Probe {
        profile_revision: None,
        status,
        version,
        models,
    }
}

/// Check the actual permission hook without starting MCP, host plugins,
/// a session, or an inference request. Dispatch repeats this handshake.
#[cfg(target_os = "linux")]
pub(crate) async fn available(parent: PathBuf) -> bool {
    static PROBES: Semaphore = Semaphore::const_new(2);
    async fn check(parent: PathBuf) -> Result<bool> {
        let (mut cmd, permit) = verified(&PROBES).await?;
        let (cmd, gate) = tokio::task::spawn_blocking(move || {
            cmd.arg("--no-session");
            let gate = super::gate::Gate::configure(&mut cmd, &parent, true);
            (cmd, gate)
        })
        .await?;
        let Some(gate) = gate? else { return Ok(false) };
        let child = Owned::launch(cmd, permit).await?;
        let mut input = child.input.ok_or(RpiError::State)?;
        input
            .write_all(b"{\"type\":\"get_state\",\"id\":\"1-1\"}\n")
            .await?;
        drop(input);
        let out = bounded(child.output, MAX_FRAME).await?;
        drop(child.guard.wait().await?);
        let mut lines = out.split(|b| *b == b'\n');
        let frame = yiwocode_protocol::checked_json(lines.next().ok_or(RpiError::Protocol)?)
            .map_err(RpiError::from)?;
        let state = yiwocode_protocol::checked_json(lines.next().ok_or(RpiError::Protocol)?)
            .map_err(RpiError::from)?;
        Ok(gate.ready(&frame)
            && inspect(&state).is_ok()
            && lines.next() == Some(&[][..])
            && lines.next().is_none())
    }
    timeout(Duration::from_millis(3800), check(parent))
        .await
        .is_ok_and(|v| v.unwrap_or(false))
}

pub(super) async fn launch(
    workspace: &Path,
    dir: &Path,
    model: &str,
    effort: &str,
    prior: Option<(&str, bool)>,
    writer: Option<std::fs::File>,
    #[cfg(target_os = "linux")] tools: &mut Option<super::gate::Gate>,
) -> Result<(Owned, Option<PathBuf>)> {
    static RUNNING: Semaphore = Semaphore::const_new(8);
    let (mut cmd, permit) = verified(&RUNNING).await?;
    let (cwd, sessions, id) = (
        workspace.to_owned(),
        dir.to_owned(),
        prior.map(|(id, used)| (id.to_owned(), used)),
    );
    let (permit, path) = tokio::task::spawn_blocking(move || {
        let path = session::prepare(
            &cwd,
            &sessions,
            id.as_ref().map(|(id, used)| (id.as_str(), *used)),
        );
        (permit, path)
    })
    .await?;
    let path = path?;
    #[cfg(target_os = "linux")]
    if prior.is_some() && writer.is_none() {
        let parent = dir.parent().ok_or(RpiError::State)?.to_owned();
        let (prepared, gate) = tokio::task::spawn_blocking(move || {
            let gate = super::gate::Gate::configure(&mut cmd, &parent, false);
            (cmd, gate)
        })
        .await?;
        cmd = prepared;
        *tools = gate?;
    }
    #[cfg(target_os = "linux")]
    let enabled = tools.is_some();
    #[cfg(not(target_os = "linux"))]
    let enabled = false;
    if enabled {
        cmd.args(["--system-prompt", CODING]);
    } else {
        cmd.args(["--no-tools", "--no-mcp", "--system-prompt", PREAMBLE]);
    }
    cmd.current_dir(workspace)
        .args(["--model", model, "--thinking", effort, "--session-dir"])
        .arg(dir);
    if let Some(file) = &path {
        cmd.arg("--session").arg(file);
    } else if let Some((id, false)) = prior {
        cmd.args(["--session-id", id]);
    }
    Ok((Owned::launch_with_writer(cmd, permit, writer).await?, path))
}
