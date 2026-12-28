//! Native executable and login checks never take a client-supplied path or command.
use super::{Error, Result};
use crate::{
    domain::native::{Model, Probe, Status},
    infrastructure::supervisor::{Owned, Permit},
};
use std::{
    env, io,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{io::AsyncReadExt, sync::Semaphore, time::timeout};
use zeroize::Zeroizing;

pub(super) fn commands() -> Result<[Command; 2]> {
    let search = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = env::split_paths(&search)
        .filter(|d| d.is_absolute())
        .collect();
    let name = if cfg!(windows) { "grok.exe" } else { "grok" };
    let mut program = None;
    for dir in &dirs {
        let file = dir.join(name);
        match file.metadata() {
            Ok(meta) if meta.is_file() => {
                program = Some(file);
                break;
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    let program = program.ok_or(Error::Missing)?;
    let build = || -> Result<Command> {
        let mut cmd = Command::new(&program);
        cmd.current_dir(program.ancestors().last().ok_or(Error::Identity)?)
            .env_clear()
            .env("PATH", env::join_paths(&dirs).map_err(io::Error::other)?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "HOME",
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "TMPDIR",
        ] {
            if let Some(value) = env::var_os(key) {
                if !Path::new(&value).is_absolute() {
                    return Err(Error::Identity);
                }
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    };
    Ok([build()?, build()?])
}

async fn inspect(
    cmd: Command,
    permit: Permit,
    limit: usize,
) -> Result<(Zeroizing<Vec<u8>>, Result<Permit>)> {
    let child = Owned::launch(cmd, permit).await?;
    let mut bytes = Zeroizing::default();
    child
        .output
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(Error::Identity);
    }
    Ok((bytes, child.guard.wait().await.map_err(Into::into)))
}

// The offline model list can be returned with exit status 0. It is never
// permission to start a turn. Keep the entire login transcript on the host.
pub(super) fn catalog(raw: &[u8], preferred: Option<&str>) -> Result<Vec<Model>> {
    let text = std::str::from_utf8(raw).map_err(|_| Error::Identity)?;
    if text
        .lines()
        .any(|line| line.trim() == "You are not authenticated.")
    {
        return Err(Error::SignedOut);
    }
    let mut found = Vec::new();
    let mut selected = None;
    let mut default = None;
    let mut ids = std::collections::HashSet::new();
    let mut lines = text.lines().map(str::trim).peekable();
    lines.next_if(|line| {
        matches!(
            *line,
            "You are logged in with grok.com." | "You are logged in with cursor.com."
        )
    });
    for line in lines {
        if line.is_empty() || line == "Available models:" {
            continue;
        }
        if let Some(name) = line.strip_prefix("Default model: ") {
            if default.replace(name).is_some() {
                return Err(Error::Identity);
            }
            continue;
        }
        let (active, row) = if let Some(row) = line.strip_prefix("* ") {
            (true, row)
        } else {
            (false, line.strip_prefix("- ").unwrap_or(line))
        };
        let id = row.strip_suffix(" (default)").unwrap_or(row);
        if !yiwocode_protocol::native::model_id(id) || !ids.insert(id) || found.len() >= 512 {
            return Err(Error::Identity);
        }
        if active && selected.replace(id).is_some() {
            return Err(Error::Identity);
        }
        found.push(Model {
            service_revision: None,
            id: id.into(),
            inputs: vec!["text"],
            efforts: vec!["default".into()],
            default_effort: "default".into(),
        });
    }
    if matches!((selected,default),(Some(a),Some(b)) if a!=b) {
        return Err(Error::Identity);
    }
    if let Some(name) = preferred.or(selected).or(default) {
        let index = found
            .iter()
            .position(|m| m.id == name)
            .ok_or(Error::Model)?;
        found[..=index].rotate_right(1);
    }
    if found.is_empty() {
        return Err(Error::Model);
    }
    Ok(found)
}

async fn discover() -> Result<(Command, Permit, String, Vec<Model>)> {
    static SLOTS: Semaphore = Semaphore::const_new(16);
    let permit = SLOTS.try_acquire().map_err(|_| Error::Busy)?;
    let [mut auth, cmd] = tokio::task::spawn_blocking(commands).await??;

    let owner = tokio::task::spawn_blocking(super::history::epoch).await??;
    auth.arg("models");
    let (raw, permit) = inspect(auth, permit, 16384).await?;
    let permit = permit?;
    let preferred = std::env::var_os(crate::infrastructure::models::GROK_ENV);
    let preferred = preferred
        .as_deref()
        .map(|v| v.to_str().ok_or(Error::Model))
        .transpose()?;
    let mut models = catalog(&raw, preferred)?;
    let models = tokio::task::spawn_blocking(move || {
        super::efforts::enrich(&mut models);
        models
    })
    .await?;
    if tokio::task::spawn_blocking(super::history::epoch).await?? != owner {
        return Err(Error::Identity);
    }
    Ok((cmd, permit, owner, models))
}

pub(super) async fn verify(model: &str, effort: &str) -> Result<(Command, Permit, String)> {
    let (cmd, permit, owner, models) = discover().await?;
    if !models
        .iter()
        .any(|m| m.id == model && m.efforts.iter().any(|e| e == effort))
    {
        return Err(Error::Model);
    }
    Ok((cmd, permit, owner))
}

pub(crate) async fn probe() -> Probe {
    probe_binding(None).await
}

pub(crate) async fn probe_binding(binding: Option<&str>) -> Probe {
    static PROBES: Semaphore = Semaphore::const_new(2);
    let (result, version) = tokio::join!(
        async {
            let _permit = PROBES.try_acquire().map_err(|_| Error::Busy)?;
            let (_, _, owner, models) = timeout(Duration::from_secs(6), discover()).await??;
            if binding.is_some_and(|b| {
                b.split_once('/')
                    .is_none_or(|(account, id)| account != owner || !super::super::uuid(id))
            }) {
                return Err(Error::Identity);
            }
            Ok(models)
        },
        crate::infrastructure::agent_version::observe(|| {
            let [cmd, _] = commands().ok()?;
            Some(cmd)
        })
    );
    let (status, models) = match result {
        Ok(rows) => (Status::Ready, rows),
        Err(Error::Model) => (Status::MissingModel, vec![]),
        Err(Error::Missing) => (Status::Missing, vec![]),
        Err(Error::SignedOut) => (Status::SignedOut, vec![]),
        Err(_) => (Status::Unavailable, vec![]),
    };
    Probe {
        profile_revision: None,
        status,
        version,
        models,
    }
}

#[test]
fn grok_signed_out_inventory_is_not_a_dispatch_target() {
    let raw=b"You are not authenticated.\n\nDefault model: grok-4.6\n\nAvailable models:\n  * grok-4.6 (default)\n  - grok-4.5\n";
    assert!(matches!(
        catalog(raw, Some("grok-4.6")),
        Err(Error::SignedOut)
    ));
}

#[test]
fn grok_login_banner_is_not_a_model_or_a_grant() {
    let raw = b"You are logged in with grok.com.\n\nDefault model: grok-4.7\n\nAvailable models:\n  * grok-4.7 (default)\n";
    let models = catalog(raw, None).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "grok-4.7");
    let cursor = b"You are logged in with cursor.com.\n\nDefault model: grok-4.7\n\nAvailable models:\n  - default\n  * grok-4.7 (default)\n  - grok-4.6\n";
    let models = catalog(cursor, None).unwrap();
    assert_eq!(models.len(), 3);
    assert_eq!(models[0].id, "grok-4.7");
    assert_eq!(catalog(cursor, Some("grok-4.6")).unwrap()[0].id, "grok-4.6");
    assert!(
        catalog(
            b"You are logged in with cursor.com.other.\n  * grok-4.7",
            None
        )
        .is_err()
    );
    assert!(catalog(raw, Some("grok-4.6")).is_err());
    assert!(catalog(b"You are logged in with grok.com.\n", None).is_err());
    assert!(matches!(
        catalog(
            b"You are logged in with grok.com.\nYou are not authenticated.\n* host/v2",
            None
        ),
        Err(Error::SignedOut)
    ));
}

#[test]
fn grok_discovers_exact_models_and_does_not_substitute_a_missing_selection() {
    let raw = b"Default model: host/v2\n\n  * host/v2 (default)\n  - second\n";
    let found = catalog(raw, None).unwrap();
    assert_eq!(
        found.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["host/v2", "second"]
    );
    assert_eq!(catalog(raw, Some("second")).unwrap()[0].id, "second");
    assert!(catalog(raw, Some("missing")).is_err());
    for raw in [
        b"* first\n- first".as_slice(),
        b"* --option",
        b"* one\n* two",
        b"unexpected format",
    ] {
        assert!(catalog(raw, None).is_err());
    }
}

fn summary(raw: &[u8], path: &Path) -> Option<yiwocode_protocol::native::GrokHost> {
    use serde::de::IgnoredAny;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Local {
        cwd: std::path::PathBuf,
        project_trusted: bool,
        project_instructions: Vec<IgnoredAny>,
        agents: Vec<IgnoredAny>,
        plugins: Vec<IgnoredAny>,
        mcp_servers: Vec<IgnoredAny>,
        hooks: Vec<IgnoredAny>,
        skills: Vec<IgnoredAny>,
    }
    let local: Local = serde_json::from_slice(raw).ok()?;
    if path != local.cwd {
        return None;
    }
    Some(yiwocode_protocol::native::GrokHost {
        project_trusted: local.project_trusted,
        instructions: local.project_instructions.len().try_into().ok()?,
        agents: local.agents.len().try_into().ok()?,
        plugins: local.plugins.len().try_into().ok()?,
        mcp: local.mcp_servers.len().try_into().ok()?,
        hooks: local.hooks.len().try_into().ok()?,
        skills: local.skills.len().try_into().ok()?,
    })
}

pub(crate) async fn configuration(
    path: std::path::PathBuf,
) -> Option<yiwocode_protocol::native::GrokHost> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let permit = SLOTS.try_acquire().ok()?;
    timeout(Duration::from_secs(2), async move {
        let [mut command, _] = tokio::task::spawn_blocking(commands).await.ok()?.ok()?;
        command.current_dir(&path).args(["inspect", "--json"]);
        let (raw, exit) = inspect(command, permit, 256 * 1024).await.ok()?;
        let _permit = exit.ok()?;
        summary(&raw, &path)
    })
    .await
    .ok()
    .flatten()
}

#[test]
fn grok_configuration_is_scoped_and_never_includes_native_details() {
    let raw = serde_json::json!({
        "cwd":"project","projectTrusted":false,"projectInstructions":[],
        "agents":[{"name":"private"}],"mcpServers":[{"url":"private"}],
        "plugins":[],"hooks":[],"skills":[],"loginPolicy":"private"
    })
    .to_string();
    let summary_view = summary(raw.as_bytes(), Path::new("project")).unwrap();
    assert_eq!(summary_view.agents, 1);
    assert_eq!(summary_view.mcp, 1);
    assert!(
        !serde_json::to_string(&summary_view)
            .unwrap()
            .contains("private")
    );
    assert!(summary(raw.as_bytes(), Path::new("different")).is_none());
    assert!(summary(b"{}", Path::new("project")).is_none());
}

use crate::application::login::onboarding::GrokOptions;
fn supports(help: &[u8], flags: &[&str]) -> bool {
    let Ok(text) = std::str::from_utf8(help) else {
        return false;
    };
    flags.iter().all(|name| {
        text.lines().any(|line| {
            let mut words = line.split_ascii_whitespace();
            let first = words.next();
            first == Some(*name)
                || (first.is_some_and(|s| s.starts_with('-') && s.ends_with(','))
                    && words.next() == Some(*name))
        })
    })
}

fn branch_options(help: &[u8]) -> bool {
    supports(help, &["--resume", "--fork-session", "--session-id"])
}
pub(crate) async fn options() -> GrokOptions {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let check = async {
        let permit = SLOTS.try_acquire().map_err(|_| Error::Busy)?;
        let [mut cmd, _] = tokio::task::spawn_blocking(commands).await??;
        cmd.arg("--help");
        let (raw, status) = inspect(cmd, permit, 65536).await?;
        drop(status?);
        Ok::<_, Error>(GrokOptions {
            selection: cfg!(any(target_os = "linux", windows))
                && supports(
                    &raw,
                    &[
                        "--permission-mode",
                        "--tools",
                        "--disallowed-tools",
                        "--disable-web-search",
                        "--no-subagents",
                    ],
                ),
            // The agent-host tool group expands list_dir to include glob
            // even with an explicit exclusion. Do not dispatch that group
            // as a single operation without an isolated native selector.
            bundled_directory: supports(&raw, &["agent-host"]),
            fork: branch_options(&raw),
            rules: supports(&raw, &["--rules"]),
            schema: supports(&raw, &["--json-schema"]),
            plan: cfg!(any(target_os = "linux", windows))
                && supports(&raw, &["--permission-mode", "--tools"])
                && raw
                    .split(|c| !c.is_ascii_alphanumeric() && *c != b'-')
                    .any(|s| s == b"plan"),
        })
    };
    match timeout(Duration::from_secs(3), check).await {
        Ok(Ok(flags)) => flags,
        _ => GrokOptions::default(),
    }
}

#[test]
fn grok_branch_requires_the_exact_native_flags() {
    let help = b"  --fork-session
 -r, --resume [id]
 -s, --session-id <id>
";
    assert!(branch_options(help));
    assert!(!branch_options(
        b"--fork-session-id
--session-id
--resume"
    ));
    assert!(!branch_options(
        b"See --fork-session
--session-id
--resume"
    ));
}
