//! Launch the embedded driver from outside the checkout. Pi alone reads the
//! host's model and credentials. No workspace module or Node preload is used.
use super::{Error, Result};
use crate::infrastructure::{
    data,
    supervisor::{self, Owned},
};
use serde_json::Value;
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::Semaphore,
    time::timeout,
};
use zeroize::Zeroizing;

static SLOTS: Semaphore = Semaphore::const_new(8);
const SOURCE: &str = concat!(
    include_str!("../../coding/workspace/tools.mjs"),
    "\n",
    include_str!("tools.mjs"),
    "\n",
    include_str!("host.mjs"),
    "\n",
    include_str!("extensions.mjs"),
    "\n",
    include_str!("export.mjs"),
    include_str!("shell.mjs"),
    "\n",
    include_str!("resources.mjs"),
    "\n",
    include_str!("bridge.mjs")
);

pub(crate) fn agent_dir() -> Option<PathBuf> {
    env::var_os("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| PathBuf::from(p).join(".pi/agent"))
        })
        .filter(|p| p.is_absolute())
}

fn command(directory: Option<&Path>) -> Result<Command> {
    let root = agent_dir().ok_or(Error::Missing)?;
    if !root.join("install/current-version").try_exists()? {
        return Err(Error::Missing);
    }
    let paths = env::var_os("PATH").unwrap_or_default();
    let node = env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(if cfg!(windows) { "node.exe" } else { "node" }))
        .find(|p| p.is_file())
        .ok_or(Error::Missing)?;
    if let Some(dir) = directory {
        data::verify_owner(dir.parent().ok_or(Error::Protocol)?)?;
        if !dir.try_exists()? {
            data::create_directory(dir)?
        }
        data::verify_owner(dir)?;
    }
    let mut command = Command::new(node);
    command
        .current_dir(&root)
        .env_clear()
        .env("PI_CODING_AGENT_DIR", &root)
        .env("PI_OFFLINE", "1")
        .env("PI_SKIP_VERSION_CHECK", "1")
        .env("PI_SKIP_SETUP", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args(["--input-type=module", "--eval", SOURCE]);
    for key in [
        "HOME",
        "USERPROFILE",
        "SystemRoot",
        "TEMP",
        "TMP",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if let Some(path) = env::var_os(key) {
            if !Path::new(&path).is_absolute() {
                return Err(Error::Protocol);
            }
            command.env(key, path);
        }
    }
    Ok(command)
}

pub(super) struct Pipe {
    owner: supervisor::Guard,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    partial: Zeroizing<Vec<u8>>,
    remaining: usize,
}

impl Pipe {
    pub(super) async fn launch(directory: Option<PathBuf>) -> Result<Self> {
        let permit = SLOTS.try_acquire().map_err(|_| Error::Protocol)?;
        let (permit, cmd) =
            tokio::task::spawn_blocking(move || (permit, command(directory.as_deref()))).await?;
        let child = Owned::launch(cmd?, permit).await?;
        Ok(Self {
            owner: child.guard,
            stdin: child.input.ok_or(Error::Protocol)?,
            out: BufReader::new(child.output),
            partial: Zeroizing::default(),
            remaining: 2 * 1024 * 1024,
        })
    }

    pub(super) async fn send(&mut self, value: Value) -> Result<()> {
        let mut bytes = Zeroizing::new(serde_json::to_vec(&value)?);
        bytes.push(b'\n');
        timeout(Duration::from_secs(2), self.stdin.write_all(&bytes)).await??;
        Ok(())
    }

    // The scheduler can cancel any read between ticks.
    pub(super) async fn read(&mut self) -> Result<super::Frame> {
        let limit = 512 * 1024 - self.partial.len();
        (&mut self.out)
            .take(limit as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        let line = std::mem::take(&mut self.partial);
        self.remaining = self
            .remaining
            .checked_sub(line.len())
            .ok_or(Error::Protocol)?;
        Ok(serde_json::from_slice(
            line.strip_suffix(b"\n").ok_or(Error::Protocol)?,
        )?)
    }

    pub(super) async fn finish(&mut self) -> Result<()> {
        if !self.out.fill_buf().await?.is_empty() {
            return Err(Error::Protocol);
        }
        drop(self.owner.join().await?);
        Ok(())
    }
}
