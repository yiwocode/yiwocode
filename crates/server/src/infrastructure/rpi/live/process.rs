//! Host discovery and controlled RPC launches. No client can
//! supply a program, environment, extra argument or arbitrary history path.
mod catalog;
pub(crate) mod resources;
use super::{Error, MAX_FRAME, Result, Rpi, RpiError, Value, session};
use crate::{
    domain::native::{Model, Probe, Status, rpi_target},
    infrastructure::supervisor::{self, Owned, Permit},
};
pub(super) use catalog::{catalog, revision};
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
const NO_MODELS: &[u8] =
    b"No models available. Use /login to log into a provider via OAuth or API key. See:";

fn command() -> Result<Command> {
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
    build()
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

pub(super) async fn verified(slots: &'static Semaphore) -> Result<(Command, Permit)> {
    configured(slots, false).await
}

async fn configured(slots: &'static Semaphore, scan: bool) -> Result<(Command, Permit)> {
    let permit = slots.try_acquire().map_err(|_| RpiError::Limit)?;
    let (permit, cmd) = tokio::task::spawn_blocking(move || (permit, command())).await?;
    let mut cmd = cmd?;
    cmd.stdin(Stdio::piped()).args([
        "--offline",
        "--mode",
        "rpc",
        // 0.1.11 ignores project-local configuration under this flag.
        "--no-approve",
        "--no-extensions",
        "--no-themes",
        "--no-context-files",
        // Context discovery and the host append file are separate inputs.
        "--append-system-prompt",
        "",
    ]);
    if !scan {
        cmd.args(["--no-skills", "--no-prompt-templates"]);
    }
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
        service_revision: revision(model),
        id,
        efforts: vec![effort.to_owned()],
        default_effort: effort.to_owned(),
        inputs: catalog::inputs(model),
    })
}

async fn discover() -> Result<Vec<Model>> {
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
    let write = input.write_all(catalog::REQUESTS).await;
    drop(input);
    let diagnostic = child.diagnostic.ok_or(RpiError::State)?;
    let (out, err) = tokio::try_join!(
        bounded(child.output, 4 * MAX_FRAME),
        bounded(diagnostic, 4096)
    )?;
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
    catalog(&out)
}

/// Report current choices only. Discovery grants no authority.
pub(crate) async fn probe() -> Probe {
    let (result, version) = tokio::join!(
        timeout(Duration::from_millis(3800), discover()),
        crate::infrastructure::agent_version::observe(|| command().ok())
    );
    let (status, models) = match result {
        Ok(Ok(models)) => (Status::Ready, models),
        Ok(Err(Error::Missing)) => (Status::Missing, vec![]),
        Ok(Err(Error::MissingModel)) => (Status::MissingModel, vec![]),
        _ => (Status::Unavailable, vec![]),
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
    source: Option<super::Source>,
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
    let (writer, resource) = match source {
        Some(super::Source::Import(file)) => (Some(file), None),
        Some(super::Source::Prompt(resource)) => {
            (None, Some(resources::Selection::resolve(&resource).await?))
        }
        None => (None, None),
    };
    if resource.is_some() && (prior.is_none() || !cfg!(target_os = "linux")) {
        return Err(RpiError::State.into());
    }

    #[cfg(target_os = "linux")]
    if prior.is_some() && writer.is_none() {
        let parent = dir.parent().ok_or(RpiError::State)?.to_owned();
        let (prepared, gate) = tokio::task::spawn_blocking(move || {
            let gate = super::gate::Gate::configure(&mut cmd, &parent, false).and_then(|gate| {
                if let Some(entry) = resource {
                    let path = gate
                        .as_ref()
                        .ok_or(RpiError::State)?
                        .scratch()
                        .join("resource");
                    super::data::create_directory(&path)?;
                    entry.install(&mut cmd, &path)?;
                }
                Ok(gate)
            });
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
