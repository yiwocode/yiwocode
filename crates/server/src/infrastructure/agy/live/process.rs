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
    let name = if cfg!(windows) { "agy.exe" } else { "agy" };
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
        // AGY uses SSH presence to select native credential storage.
        // Never forward the endpoint, remote address or terminal path.
        if ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
            .iter()
            .any(|k| env::var_os(k).is_some_and(|s| !s.is_empty()))
        {
            cmd.env("SSH_TTY", "1");
        }
        Ok(cmd)
    };
    Ok([build()?, build()?])
}

pub(super) async fn inspect(
    cmd: Command,
    permit: Permit,
) -> Result<(Zeroizing<Vec<u8>>, Result<Permit>)> {
    let child = Owned::launch(cmd, permit).await?;
    let mut bytes = Zeroizing::default();
    child.output.take(16385).read_to_end(&mut bytes).await?;
    if bytes.len() > 16384 {
        return Err(Error::Identity);
    }
    Ok((bytes, child.guard.wait().await.map_err(Into::into)))
}

/// Bind the public signed-in identity to the service and native home. AGY tokens
/// remain in native storage and are never opened or hashed here.
fn account(status: &[u8], server: &str) -> Result<String> {
    use sha2::{Digest, Sha256};

    let raw = std::str::from_utf8(status).map_err(|_| Error::Identity)?;
    let address = raw
        .trim_end()
        .strip_prefix("Signed in as ")
        .and_then(|s| s.strip_suffix(" (Google OAuth)."))
        .filter(|s| s.contains('@') && !s.chars().any(|c| c.is_control() || c.is_whitespace()))
        .ok_or(Error::Identity)?;
    let mut digest = Sha256::new();
    digest.update(b"yiwocode/agy/google/v2");
    for value in [
        server.as_bytes(),
        env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .ok_or(Error::Identity)?
            .as_encoded_bytes(),
        address.as_bytes(),
    ] {
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value);
    }
    Ok(data_encoding::HEXLOWER.encode(&digest.finalize()))
}

pub(super) fn slot() -> Result<Permit> {
    static SLOTS: Semaphore = Semaphore::const_new(16);
    SLOTS.try_acquire().map_err(|_| Error::Busy)
}

pub(super) async fn verify(server: &str) -> Result<(Command, Permit, String)> {
    let permit = slot()?;
    let [mut auth, cmd] = tokio::task::spawn_blocking(commands).await??;
    auth.args(["login", "--status"]);
    let (raw, permit) = inspect(auth, permit).await?;
    let permit = match permit {
        Err(Error::Process(crate::infrastructure::supervisor::Error::Rejected))
            if raw.is_empty() =>
        {
            return Err(Error::SignedOut);
        }
        other => other?,
    };
    Ok((cmd, permit, account(&raw, server)?))
}

// The native list names individual effort variants. Keep the exact ID on
// the wire. Do not invent combinations for models without an effort label.
fn catalog(raw: &[u8], preferred: &str) -> Result<Vec<Model>> {
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for line in std::str::from_utf8(raw)
        .map_err(|_| Error::Identity)?
        .lines()
    {
        let (id, label) = line.split_once('\t').ok_or(Error::Identity)?;
        if !yiwocode_protocol::native::model_id(id)
            || !seen.insert(id)
            || models.len() >= 512
            || label.trim().is_empty()
        {
            return Err(Error::Identity);
        }
        let level = label
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" ("))
            .map(|(_, e)| e.to_ascii_lowercase())
            .filter(|e| {
                e != "default"
                    && yiwocode_protocol::native::agy_effort(e)
                    && id.rsplit_once('-').is_some_and(|(_, suffix)| suffix == e)
            });
        let mut efforts = vec!["default".to_owned()];
        if let Some(e) = &level {
            efforts.push(e.clone());
        }
        models.push(Model {
            service_revision: None,
            id: id.to_owned(),
            inputs: vec!["text"],
            efforts,
            default_effort: level.unwrap_or_else(|| "default".into()),
        });
    }
    if let Some(index) = models.iter().position(|m| m.id == preferred) {
        models[..=index].rotate_right(1);
    } else if env::var_os(super::models::AGY_ENV).is_some() && models.len() < 512 {
        models.insert(
            0,
            Model {
                service_revision: None,
                id: preferred.to_owned(),
                inputs: vec!["text"],
                efforts: vec!["default".into()],
                default_effort: "default".into(),
            },
        );
    }
    if models.is_empty() {
        return Err(Error::Identity);
    }
    Ok(models)
}

use yiwocode_protocol::native::host::AgyHost;
async fn discover(
    scope: Option<(&str, &str, i64)>,
    details: bool,
) -> Result<(Vec<Model>, Option<AgyHost>, Flags)> {
    let preferred = super::models::agy().ok_or(Error::Identity)?;
    let server = scope.map_or("", |(id, _, _)| id);
    let (mut cmd, permit, owner) = verify(server).await?;
    let conversation = scope
        .map(|(_, stored, _)| super::selector(stored, &owner))
        .transpose()?;
    let revision = scope.map_or(1, |(_, _, r)| r);
    let (mut flags, permit) = flags(permit).await?;
    cmd.arg("models");
    let (models, roles, mut host) = tokio::join!(
        inspect(cmd, permit),
        async {
            if revision != 1 || details {
                super::host::catalog().await
            } else {
                None
            }
        },
        async {
            match conversation {
                Some(id) if details => Some(super::host::inspect(id).await),
                _ => None,
            }
        }
    );
    flags.role = super::host::role(revision, roles.as_deref());
    if let Some(view) = &mut host {
        view.has_agents = roles.as_ref().map(|items| !items.is_empty());
        if let Some(yiwocode_protocol::native::host::AgyRole::Selected { name }) = &flags.role {
            view.selected_agent = Some(name.clone());
        }
    }
    let (raw, permit) = models?;
    drop(permit?);
    if verify(server).await?.2 != owner {
        return Err(Error::Identity);
    }
    Ok((catalog(&raw, preferred)?, host, flags))
}

pub(crate) async fn probe() -> Probe {
    probe_for(None, false).await.0
}

pub(crate) async fn probe_for(
    scope: Option<(&str, &str, i64)>,
    details: bool,
) -> (Probe, Option<AgyHost>, Flags) {
    static PROBES: Semaphore = Semaphore::const_new(2);
    let (result, version) = tokio::join!(
        async {
            let _permit = PROBES.try_acquire().map_err(|_| Error::Busy)?;
            timeout(Duration::from_secs(16), discover(scope, details)).await?
        },
        crate::infrastructure::agent_version::observe(|| {
            let [cmd, _] = commands().ok()?;
            Some(cmd)
        })
    );
    let (status, (models, host, flags)) = match result {
        Ok(reading) => {
            use yiwocode_protocol::native::host::AgyRole;
            let status = match &reading.2.role {
                Some(AgyRole::Missing) => Status::Unsupported,
                Some(AgyRole::Unavailable) => Status::Unavailable,
                _ => Status::Ready,
            };
            (status, reading)
        }
        Err(Error::Missing) => (Status::Missing, (vec![], None, Flags::default())),
        Err(Error::SignedOut) => (Status::SignedOut, (vec![], None, Flags::default())),
        Err(Error::Identity) => (Status::Unsupported, (vec![], None, Flags::default())),
        Err(_) => (Status::Unavailable, (vec![], None, Flags::default())),
    };
    (
        Probe {
            profile_revision: None,
            status,
            version,
            models,
        },
        host,
        flags,
    )
}

// A shared CLI daemon is outside the launcher's process custody. Select
// embedded execution when advertised. Older standalone hosts lack both flags.
#[derive(Default)]
pub(crate) struct Flags {
    pub role: Option<yiwocode_protocol::native::host::AgyRole>,
    pub plan: bool,
    pub embedded: bool,
    pub schema: bool,
}

pub(super) async fn flags(permit: Permit) -> Result<(Flags, Permit)> {
    let [mut help, _] = tokio::task::spawn_blocking(commands).await??;
    help.arg("--help").stderr(Stdio::piped());
    let child = Owned::launch(help, permit).await?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut a = child.output.take(32769);
    let mut b = child.diagnostic.ok_or(Error::Identity)?.take(32769);
    tokio::try_join!(a.read_to_end(&mut out), b.read_to_end(&mut err))?;
    if out.len() > 32768 || err.len() > 32768 {
        return Err(Error::Identity);
    }
    let permit = child.guard.wait().await?;
    let has = |name: &str| {
        [&out, &err].iter().any(|raw| {
            std::str::from_utf8(raw).is_ok_and(|s| {
                s.lines()
                    .any(|line| line.split_whitespace().next() == Some(name))
            })
        })
    };
    let local = has("--no-server");
    if !has("--input-format") || (!local && has("--server")) {
        return Err(Error::Identity);
    }
    Ok((
        Flags {
            role: None,
            plan: cfg!(any(target_os = "linux", windows))
                && [&out, &err].iter().any(|raw| {
                    std::str::from_utf8(raw).is_ok_and(|s| {
                        s.lines().any(|line| {
                            line.split_whitespace().next() == Some("--mode")
                                && line
                                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                                    .any(|word| word == "plan")
                        })
                    })
                }),
            embedded: local,
            schema: cfg!(any(target_os = "linux", windows)) && has("--json-schema"),
        },
        permit,
    ))
}

#[test]
fn only_bind_a_single_native_account() {
    let account = |s: &[u8]| self::account(s, "server");
    let a = b"Signed in as tester@example.invalid (Google OAuth).\n";
    let b = b"Signed in as other@example.invalid (Google OAuth).\n";
    assert_eq!(account(a).unwrap(), account(a).unwrap());
    assert_ne!(account(a).unwrap(), account(b).unwrap());
    assert_ne!(
        account(a).unwrap(),
        self::account(a, "other server").unwrap()
    );
    assert!(account(&[&a[..], &b[..]].concat()).is_err());
    assert!(account(b"not signed in").is_err());
}

#[test]
fn agy_model_catalog_preserves_selection_and_rejects_ambiguous_rows() {
    let models = catalog(b"alt/v2\tAlternate\nprimary\tMain\n", "primary").unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["primary", "alt/v2"]
    );
    assert!(catalog(b"m\tA\nm\tB\n", "m").is_err());
    assert!(catalog(b"--flag\tBad\n", "m").is_err());
    assert!(catalog(b"bad row", "m").is_err());
    let rows = catalog(
        b"alt-medium\tOther (High)\nmodel-low\tBasic (Low)\n",
        "model-low",
    )
    .unwrap();
    assert_eq!(rows[0].efforts, ["default", "low"]);
    assert_eq!(rows[0].default_effort, "low");
    assert_eq!(rows[1].efforts, ["default"]);
}
