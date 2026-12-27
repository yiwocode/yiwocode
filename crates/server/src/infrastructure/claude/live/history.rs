//! Optional host SDK for a read-only observation of one verified binding.
use super::{
    Error, Result,
    supervisor::{Owned, Permit},
};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tokio::io::AsyncReadExt;
use yiwocode_protocol::native::listing::Listing;
use zeroize::Zeroizing;

pub(super) struct Runtime {
    node: PathBuf,
    sdk: PathBuf,
    config: PathBuf,
}

impl Runtime {
    pub(super) fn configured() -> Option<Self> {
        let node = PathBuf::from(env::var_os("YIWOCODE_CLAUDE_NODE")?);
        let sdk = PathBuf::from(env::var_os("YIWOCODE_CLAUDE_SDK")?);
        let config = match env::var_os("CLAUDE_CONFIG_DIR") {
            Some(value) => PathBuf::from(value),
            None => PathBuf::from(env::var_os(if cfg!(windows) {
                "USERPROFILE"
            } else {
                "HOME"
            })?)
            .join(".claude"),
        };
        if [&node, &sdk, &config]
            .iter()
            .any(|path| !path.is_absolute() || path.to_str().is_none_or(|s| s.contains('*')))
        {
            return None;
        }
        Some(Self { node, sdk, config })
    }

    pub(super) async fn inspect(&self, dir: &Path, id: &str, permit: Permit) -> Listing {
        self.read(dir, id, permit)
            .await
            .unwrap_or(Listing::HistoryUnavailable {})
    }

    async fn read(&self, dir: &Path, id: &str, permit: Permit) -> Result<Listing> {
        let mut cmd = Command::new(&self.node);
        cmd.env_clear()
            .current_dir(&self.sdk)
            .env("CLAUDE_CONFIG_DIR", &self.config)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .args(["--permission", "--max-old-space-size=96", "--allow-fs-read"])
            .arg(&self.sdk)
            .arg("--allow-fs-read")
            .arg(self.config.join("projects"))
            .args([
                "--input-type=module",
                "--eval",
                include_str!("history.mjs"),
                "--",
            ])
            .arg(&self.sdk)
            .arg(dir)
            .arg(id);
        if cfg!(windows)
            && let Some(root) = env::var_os("SystemRoot")
        {
            cmd.env("SystemRoot", root);
        }
        let child = Owned::launch(cmd, permit).await?;
        let mut output = Zeroizing::new(Vec::new());
        child.output.take(513).read_to_end(&mut output).await?;
        if output.len() > 512 {
            return Err(Error::Identity);
        }
        drop(child.guard.wait().await?);
        parse(&output)
    }
}

fn parse(bytes: &[u8]) -> Result<Listing> {
    let value = serde_json::from_slice::<Listing>(bytes).map_err(|_| Error::Identity)?;
    if !matches!(value, Listing::History { .. }) || !value.valid() {
        return Err(Error::Identity);
    }
    Ok(value)
}

#[test]
fn claude_history_rejects_unrelated_inspections_and_extra_data() {
    assert!(parse(br#"{"kind":"version","version":"2.1.353"}"#).is_err());
    assert!(parse(br#"{"kind":"history","users":1,"assistants":1,"agents":0,"archived":false,"message":"private"}"#).is_err());
    assert!(
        parse(br#"{"kind":"history","users":1,"assistants":1,"agents":0,"archived":false}"#)
            .is_ok()
    );
}
