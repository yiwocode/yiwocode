//! Explicit per-workspace inspection. Only the four named snapshots enter
//! the SDK namespace. Never merge its suggestions into the running CLI.
use super::{
    Error, Result,
    history::Runtime,
    supervisor::{Owned, Permit},
};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use std::{
    env,
    fs::File,
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use yiwocode_protocol::native::listing::{FileLayers, SettingsGroup};
use zeroize::Zeroizing;

const MAX: usize = 65536;

pub(super) async fn inspect(dir: &Path, model: &str, permit: Permit) -> Option<Box<FileLayers>> {
    if env::var_os("YIWOCODE_CLAUDE_SETTINGS_WORKSPACE")?.as_os_str() != dir.as_os_str()
        || !dir.is_absolute()
    {
        return None;
    }
    Some(Box::new(
        read(dir, model, permit)
            .await
            .unwrap_or(FileLayers::Unavailable {}),
    ))
}

#[derive(PartialEq)]
pub(super) struct Snapshot {
    input: Zeroizing<Vec<u8>>,
    identity: Vec<(u64, u64, i64, i64)>,
}

fn open(path: &Path, flags: OFlags) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(File::from(openat2(
        CWD,
        path,
        flags | OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?))
}

impl Snapshot {
    fn capture(dir: &Path, config: &Path, policy: &Path) -> Result<Self> {
        if !config.is_absolute() || !policy.is_absolute() {
            return Err(Error::Identity);
        }
        Self::files(
            dir,
            [
                config.join("settings.json"),
                PathBuf::from(".claude/settings.json"),
                PathBuf::from(".claude/settings.local.json"),
                policy.to_owned(),
            ],
        )
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.input
    }

    pub(super) fn files<const N: usize>(dir: &Path, paths: [PathBuf; N]) -> Result<Self> {
        let root = open(dir, OFlags::DIRECTORY)?;
        let workspace = root.metadata()?;
        let mut value = Self {
            input: Zeroizing::new(Vec::with_capacity((MAX + 4) * N)),
            identity: vec![(workspace.dev(), workspace.ino(), 0, 0)],
        };
        for path in paths {
            let handle = if path.is_absolute() {
                open(&path, OFlags::empty())
            } else {
                openat2(
                    &root,
                    &path,
                    OFlags::PATH | OFlags::CLOEXEC,
                    Mode::empty(),
                    ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH | ResolveFlags::NO_XDEV,
                )
                .map(File::from)
                .map_err(io::Error::from)
            };
            let pin = match handle {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    value.input.extend_from_slice(&0u32.to_be_bytes());
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let meta = pin.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 || !(1..=MAX as u64).contains(&meta.len()) {
                return Err(Error::Identity);
            }
            // Reopen only a pinned regular file, never a device or FIFO.
            let file = File::open(format!("/proc/self/fd/{}", pin.as_raw_fd()))?;
            let actual = file.metadata()?;
            if (actual.dev(), actual.ino(), actual.nlink()) != (meta.dev(), meta.ino(), 1) {
                return Err(Error::Identity);
            }
            value
                .identity
                .push((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()));
            let len = meta.len() as usize;
            value.input.extend_from_slice(&(len as u32).to_be_bytes());
            let pos = value.input.len();
            value.input.resize(pos + len, 0);
            file.take(len as u64).read_exact(&mut value.input[pos..])?;
            if !yiwocode_protocol::checked_json(&value.input[pos..])
                .map_err(super::ClaudeError::from)?
                .is_object()
            {
                return Err(Error::Identity);
            }
        }
        Ok(value)
    }
}

// Keep the global discovery permit in the blocking task if the caller times out.
async fn capture(dir: &Path, runtime: &Runtime, permit: Permit) -> Result<(Snapshot, Permit)> {
    let dir = dir.to_owned();
    let config = runtime.config.clone();
    let policy = env::var_os("YIWOCODE_CLAUDE_MANAGED_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/claude-code/managed-settings.json"));
    tokio::task::spawn_blocking(move || Ok((Snapshot::capture(&dir, &config, &policy)?, permit)))
        .await?
}

pub(super) fn sandbox(runtime: &Runtime) -> Command {
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear()
        .env("HOME", "/home/reader")
        .env("CLAUDE_CONFIG_DIR", "/home/reader/.claude")
        .args([
            "--unshare-all",
            "--die-with-parent",
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
            "--ro-bind-try",
            "/usr/lib64",
            "/usr/lib64",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
        ])
        .arg("--ro-bind")
        .arg(&runtime.node)
        .arg("/node")
        .arg("--ro-bind")
        .arg(&runtime.sdk)
        .arg("/sdk")
        .args([
            "--dir",
            "/workspace/.git",
            "--dir",
            "/workspace/.claude",
            "--dir",
            "/home/reader/.claude",
            "--dir",
            "/etc/claude-code",
        ]);
    cmd
}
fn command(runtime: &Runtime, model: &str) -> Command {
    let mut cmd = sandbox(runtime);
    cmd.args([
        "--chdir",
        "/sdk",
        "--",
        "/node",
        "--max-old-space-size=96",
        "--input-type=module",
        "--eval",
        include_str!("layers.mjs"),
        "--",
        model,
        SettingsGroup::FIELDS,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    cmd
}

async fn read(dir: &Path, model: &str, permit: Permit) -> Result<FileLayers> {
    let runtime = Runtime::configured().ok_or(Error::Identity)?;
    let (before, permit) = capture(dir, &runtime, permit).await?;
    let mut child = Owned::launch(command(&runtime, model), permit).await?;
    let mut input = child.input.take().ok_or(Error::Identity)?;
    input.write_all(&before.input).await?;
    drop(input);
    let mut bytes = Zeroizing::new(Vec::new());
    child.output.take(65537).read_to_end(&mut bytes).await?;
    if bytes.len() > 65536 {
        return Err(Error::Identity);
    }
    let permit = child.guard.wait().await?;
    let (after, _permit) = capture(dir, &runtime, permit).await?;
    if before != after {
        return Err(Error::Identity);
    }
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Result<FileLayers> {
    let result: FileLayers = serde_json::from_slice(bytes).map_err(Error::SettingsReply)?;
    if !result.valid() {
        return Err(Error::Identity);
    }
    Ok(result)
}

#[test]
fn claude_settings_snapshot_rejects_links_and_detects_replacement() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("claude-layers-{}", getrandom::u64().unwrap()));
    let local = dir.join(".claude");
    std::fs::create_dir_all(&local).unwrap();
    let file = local.join("settings.json");
    let read = || Snapshot::capture(&dir, &dir, &dir.join("managed.json"));
    let absent = read().unwrap();
    std::fs::write(&file, b"{}").unwrap();
    let empty = read().unwrap();
    assert!(absent != empty && empty == read().unwrap());
    std::fs::write(&file, br#"{"private-marker":}"#).unwrap();
    let err = read().err().unwrap();
    assert!(matches!(err, Error::Protocol(super::ClaudeError::Json(_))));
    assert!(!format!("{err} {err:?}").contains("private-marker"));
    let err = decode(br#"{"state":"private-marker"}"#).err().unwrap();
    assert!(matches!(err, Error::SettingsReply(_)));
    assert!(!format!("{err} {err:?}").contains("private-marker"));
    std::fs::write(&file, b"{}").unwrap();
    let empty = read().unwrap();
    let moved = dir.join("saved");
    std::fs::rename(&file, &moved).unwrap();
    std::fs::write(&file, b"{}").unwrap();
    assert!(empty != read().unwrap());
    for invalid in [b"{".as_slice(), br#"{"key":1,"key":2}"#, &vec![0; MAX + 1]] {
        std::fs::write(&file, invalid).unwrap();
        assert!(read().is_err());
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::hard_link(&moved, &file).unwrap();
    assert!(read().is_err());
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&moved, &file).unwrap();
    assert!(read().is_err());
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(read().is_err());
    assert!(Snapshot::capture(&dir, &dir, Path::new("relative")).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}
