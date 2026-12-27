//! The administrator supplies one absolute executable and a named peer and
//! model. Project data, client requests and peer responses never select it.
use super::{Error, Live, Result};
use crate::domain::native::{Model, Probe, Status, peer_id, rpi_target};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{sync::Semaphore, time::timeout};

pub(super) struct Host {
    pub revision: i64,
    pub program: PathBuf,
    pub name: String,
    pub model: String,
}

impl Host {
    pub fn read() -> Result<Self> {
        let program = PathBuf::from(env::var_os("YIWOCODE_ACP_PROGRAM").ok_or(Error::Missing)?);
        let peer = env::var("YIWOCODE_ACP_PEER").map_err(|_| Error::Missing)?;
        // Accept the legacy name@release setting without pinning the remote release.
        let name = peer.split_once('@').map_or(peer.as_str(), |(name, _)| name);
        let model = env::var("YIWOCODE_ACP_MODEL").map_err(|_| Error::Missing)?;
        if !program.is_absolute()
            || !peer_id(name)
            || name.len() > 96
            || rpi_target(&model, "default").is_none()
        {
            return Err(Error::Profile);
        }
        let program = program.canonicalize()?;
        if !program.is_file() {
            return Err(Error::Missing);
        }
        let revision = revision(
            &program,
            &peer,
            &model,
            &env::var("YIWOCODE_ACP_REVISION").unwrap_or_default(),
        )?;
        Ok(Self {
            revision,
            program,
            name: name.into(),
            model,
        })
    }

    pub fn command(&self) -> Result<Command> {
        let mut cmd = Command::new(&self.program);
        cmd.current_dir(self.program.parent().ok_or(Error::Profile)?)
            .env_clear()
            .stdin(Stdio::piped())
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
                    return Err(Error::Profile);
                }
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    }
}

pub(crate) async fn probe() -> Probe {
    static PROBES: Semaphore = Semaphore::const_new(2);
    let mut result = Probe {
        profile_revision: None,
        status: Status::Unavailable,
        version: None,
        models: vec![],
    };
    let Ok(_permit) = PROBES.try_acquire() else {
        return result;
    };
    match timeout(Duration::from_secs(6), Live::connect(None)).await {
        Ok(Ok(live)) => {
            result.profile_revision = Some(live.host.revision);
            result.status = Status::Ready;
            result.version = Some(match live.version {
                Some(version) => format!("{}@{version}", live.host.name),
                None => live.host.name,
            });
            result.models.push(Model {
                service_revision: None,
                id: live.host.model,
                efforts: vec!["default".into()],
                default_effort: "default".into(),
                inputs: vec!["text"],
            });
        }
        Ok(Err(Error::Missing)) => result.status = Status::Missing,
        Ok(Err(Error::Profile | Error::Protocol(_))) => result.status = Status::Unsupported,
        _ => (),
    }
    result
}

/// A public change detector for stale selections. The trusted administrator
/// also bumps the configuration epoch for changes outside the launcher file.
fn revision(program: &Path, peer: &str, model: &str, epoch: &str) -> Result<i64> {
    use sha2::{Digest, Sha256};
    let meta = program.metadata()?;
    let stamp = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Profile)?;
    let mut hash = Sha256::new();
    for field in [
        program.as_os_str().as_encoded_bytes(),
        peer.as_bytes(),
        model.as_bytes(),
        epoch.as_bytes(),
    ] {
        hash.update((field.len() as u64).to_le_bytes());
        hash.update(field);
    }
    hash.update(meta.len().to_le_bytes());
    hash.update(stamp.as_nanos().to_le_bytes());
    let mut bytes = [0; 8];
    bytes[..6].copy_from_slice(&hash.finalize()[..6]);
    Ok(1 + i64::from_le_bytes(bytes))
}

#[test]
fn acp_revision_distinguishes_same_model_peers_and_configuration_changes() {
    let exe = std::env::current_exe().unwrap();
    let id = |peer, epoch| revision(&exe, peer, "local/model", epoch).unwrap();
    let first = id("peer@1", "1");
    assert_eq!(id("peer@1", "1"), first);
    assert_ne!(id("other@1", "1"), first);
    assert_ne!(id("peer@1", "2"), first);
    assert!((1..=9_007_199_254_740_991).contains(&first));
}
