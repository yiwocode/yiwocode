//! The native process never receives a shell or a host file handle.
//! A launch consumes the exact action displayed by the server.
use crate::{
    domain::native::safe_label,
    infrastructure::supervisor::{Owned, Permit},
};
use serde::Deserialize;
use std::{
    fs::File,
    io,
    os::fd::AsRawFd,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::Semaphore,
    time::timeout,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "args",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub(super) enum Action {
    Search(super::search::Search),
    Host {
        tool: String,
        input: serde_json::Value,
    },
    Load {
        path: String,
    },
    Save {
        path: String,
        before: Option<String>,
        content: String,
    },
    Bash {
        command: String,
        timeout: Option<u64>,
    },
    Read {
        path: String,
    },
    Edit {
        path: String,
        #[serde(rename = "oldText")]
        old: String,
        #[serde(rename = "newText")]
        new: String,
    },
    Write {
        path: String,
        content: String,
    },
    Run {
        command: String,
    },
}

fn visible(value: &str) -> bool {
    value.split('\n').all(safe_label)
}

static SLOTS: Semaphore = Semaphore::const_new(16);

fn command() -> Command {
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/tmp")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
        ]);
    cmd
}

// A local preflight with no project mount, login or model call.
pub(crate) async fn available() -> bool {
    let Ok(slot) = SLOTS.try_acquire() else {
        return false;
    };
    let mut cmd = command();
    cmd.args(["--","/usr/bin/python3","-I","-B","-c","import difflib, json, os; os.execv('/usr/bin/bash',['bash','--noprofile','--norc','-c','exit 0'])"]).stdin(Stdio::null()).stderr(Stdio::null());
    timeout(Duration::from_secs(2), async {
        let child = Owned::launch(cmd, slot).await?;
        child.guard.wait().await
    })
    .await
    .is_ok_and(|r| r.is_ok())
}

impl Action {
    pub(super) fn preview(&self) -> Option<(&'static str, String)> {
        let (kind, path, preview) = match self {
            Self::Search(search) => return search.preview(),
            Self::Host { tool, input } => {
                if !(1..=128).contains(&tool.len())
                    || !tool
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    || !input.is_object()
                {
                    return None;
                }
                let args = serde_json::to_string(input).ok()?;
                if !safe_label(&args) || args.contains(['\u{2028}', '\u{2029}']) {
                    return None;
                }
                return Some(("Host tool", format!("Host access · {tool}\n{args}")));
            }
            Self::Load { path } => ("File read", path, format!("Read {path} for Pi")),
            Self::Save {
                path,
                before,
                content,
            } => {
                let valid = |text: &str| {
                    text.len() <= 524288
                        && text.split('\n').all(|line| {
                            safe_label(&line.strip_suffix('\r').unwrap_or(line).replace('\t', " "))
                        })
                };
                if !valid(content)
                    || before
                        .as_ref()
                        .is_some_and(|old| !valid(old) || old == content)
                {
                    return None;
                }
                let patch = super::super::changes::diff(path, before.as_deref(), content, false)?;
                let verb = if before.is_some() {
                    "Replace"
                } else {
                    "Create"
                };
                // Do not make a line-ending or indentation change look identical.
                let preview = if patch.contains(['\r', '\t']) {
                    format!(
                        "{verb} {path} ({} bytes, JSON-escaped lines)\n{}",
                        content.len(),
                        patch
                            .split_terminator('\n')
                            .map(serde_json::to_string)
                            .collect::<Result<Vec<_>, _>>()
                            .ok()?
                            .join("\n")
                    )
                } else {
                    format!("{verb} {path} ({} bytes)\n{patch}", content.len())
                };
                ("File change", path, preview)
            }
            Self::Bash { command, timeout }
                if !command.trim().is_empty()
                    && visible(command)
                    && (1..=120).contains(&timeout.unwrap_or(120)) =>
            {
                return Some((
                    "Command",
                    format!(
                        "Run with workspace write access ({} s)\n$ {command}",
                        timeout.unwrap_or(120)
                    ),
                ));
            }
            Self::Read { path } => ("File read", path, format!("Read {path}")),
            Self::Write { path, content } => {
                ("File change", path, format!("Create {path}\n{content}"))
            }
            Self::Edit { path, old, new } if !old.is_empty() => (
                "File change",
                path,
                format!(
                    "Edit {path}\nReplace {}\nWith {}",
                    serde_json::to_string(old).ok()?,
                    serde_json::to_string(new).ok()?
                ),
            ),
            Self::Run { command } if !command.trim().is_empty() && visible(command) => {
                return Some((
                    "Command",
                    format!("Run with workspace write access\n$ {command}"),
                ));
            }
            _ => return None,
        };
        if !safe_label(path)
            || path.len() > 512
            || path
                .split('/')
                .any(|p| matches!(p, "" | "." | ".." | ".git") || p.trim() != p)
            || !visible(&preview)
        {
            return None;
        }
        Some((kind, preview))
    }

    pub(super) async fn launch(&self, cwd: &Path) -> io::Result<Owned> {
        self.start(cwd, SLOTS.try_acquire().map_err(io::Error::other)?)
            .await
    }

    async fn start(&self, cwd: &Path, permit: Permit) -> io::Result<Owned> {
        if self.preview().is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let dir = File::open(cwd)?;
        let cwd = std::path::PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
        let mut cmd = command();
        cmd.current_dir(&cwd).args([
            if matches!(
                self,
                Self::Read { .. } | Self::Load { .. } | Self::Search(_)
            ) {
                "--ro-bind"
            } else {
                "--bind"
            },
            ".",
            "/work",
            "--chdir",
            "/work",
        ]);
        // Hide Git administration for both a checkout and a linked worktree.
        match std::fs::symlink_metadata(cwd.join(".git")) {
            Ok(m) if m.is_dir() => {
                cmd.args(["--tmpfs", "/work/.git", "--remount-ro", "/work/.git"]);
            }
            Ok(m) if m.is_file() => {
                cmd.args(["--ro-bind", "/dev/null", "/work/.git"]);
            }
            Ok(_) => return Err(io::ErrorKind::InvalidInput.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let body = Zeroizing::new(match self {
            Self::Search(search) => search.configure(&mut cmd)?,
            Self::Run { command } | Self::Bash { command, .. } => {
                cmd.args([
                    "--",
                    "/usr/bin/python3",
                    "-I",
                    "-B",
                    "-c",
                    include_str!("run.py"),
                ]);
                command.as_bytes().to_vec()
            }
            _ => {
                cmd.args([
                    "--",
                    "/usr/bin/python3",
                    "-I",
                    "-B",
                    "-c",
                    include_str!("files.py"),
                ]);
                serde_json::to_vec(&match self {
                    Self::Save {
                        path,
                        before,
                        content,
                    } => serde_json::json!({"path":path,"before":before,"content":content}),
                    Self::Load { path } | Self::Read { path } => serde_json::json!({"path":path}),
                    Self::Edit { path, old, new } => {
                        serde_json::json!({"path":path,"oldText":old,"newText":new})
                    }
                    Self::Write { path, content } => {
                        serde_json::json!({"path":path,"content":content})
                    }
                    Self::Run { .. } | Self::Bash { .. } | Self::Search(_) | Self::Host { .. } => {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                })?
            }
        });
        let mut child = Owned::launch_with_writer(cmd, permit, Some(dir))
            .await
            .map_err(io::Error::other)?;
        let mut input = child.input.take().ok_or(io::ErrorKind::BrokenPipe)?;
        timeout(Duration::from_secs(2), input.write_all(&body)).await??;
        Ok(child)
    }
}

async fn read(mut stream: impl AsyncRead + Unpin) -> io::Result<String> {
    let mut buf = Zeroizing::new(Vec::new());
    (&mut stream).take(8192).read_to_end(&mut buf).await?;
    let mut truncated =
        buf.len() == 8192 && tokio::io::copy(&mut stream, &mut tokio::io::sink()).await? > 0;
    let mut value = String::new();
    for c in String::from_utf8_lossy(&buf).chars() {
        let mut bytes = [0; 4];
        let escaped;
        let piece: &str = if c == '\n' || safe_label(c.encode_utf8(&mut bytes)) {
            c.encode_utf8(&mut bytes)
        } else {
            escaped = c.escape_unicode().to_string();
            &escaped
        };
        if value.len() + piece.len() > 8192 {
            truncated = true;
            break;
        }
        value.push_str(piece);
    }
    if truncated {
        value.push_str("\n[output truncated]");
    }
    Ok(value)
}

pub(super) fn search_failure() -> (Option<i32>, String) {
    (
        None,
        "Search failed. Check the relative path, pattern and host tools.".into(),
    )
}

// Sandbox and SDK diagnostics may name host paths. Drain them privately,
// including on success. A partial result cannot stand in for a failed search.
pub(super) async fn search(child: Owned) -> (Option<i32>, String) {
    let Some(mut err) = child.diagnostic else {
        return search_failure();
    };
    let result = timeout(Duration::from_secs(120), async {
        let status = async { child.guard.tool_status().await.map_err(io::Error::other) };
        let mut sink = tokio::io::sink();
        tokio::try_join!(
            status,
            read(child.output),
            tokio::io::copy(&mut err, &mut sink)
        )
    })
    .await;
    let Ok(Ok((Some(0), mut text, _))) = result else {
        return search_failure();
    };
    if text.len() > 8192 {
        let suffix = "\n[output truncated]";
        text.truncate(text.floor_char_boundary(8192 - suffix.len()));
        text.push_str(suffix);
    }
    (Some(0), text)
}

pub(super) async fn finish(child: Owned) -> io::Result<(Option<i32>, String)> {
    collect_output(child, Duration::from_secs(120), false).await
}

pub(super) async fn load(child: Owned) -> io::Result<(Option<i32>, String)> {
    let err = child.diagnostic.ok_or(io::ErrorKind::BrokenPipe)?;
    timeout(Duration::from_secs(10), async {
        let mut bytes = Zeroizing::new(Vec::new());
        let status = async { child.guard.tool_status().await.map_err(io::Error::other) };
        let mut output = child.output.take(524289);
        let (code, _, stderr) =
            tokio::try_join!(status, output.read_to_end(&mut bytes), read(err))?;
        if code != Some(0) || !stderr.is_empty() || bytes.len() > 524288 {
            return Ok((None, "Could not read a regular workspace text file.".into()));
        }
        Ok((
            code,
            std::str::from_utf8(&bytes)
                .map_err(io::Error::other)?
                .to_owned(),
        ))
    })
    .await?
}

pub(super) async fn complete(child: Owned, limit: Duration) -> io::Result<(Option<i32>, String)> {
    collect_output(child, limit, true).await
}

// Pi 1.11 spools output above 2,000 lines to a host file even for tiny
// inputs. Leave room for the stderr separator and both omission notices.
fn limit_sdk_stream(text: &mut String) {
    if let (Some((start, _)), Some((end, _))) = (
        text.match_indices('\n').nth(495),
        text.rmatch_indices('\n').nth(495),
    ) && start < end
    {
        text.replace_range(start + 1..end, "[output truncated]");
    }
}

async fn collect_output(
    child: Owned,
    limit: Duration,
    sdk: bool,
) -> io::Result<(Option<i32>, String)> {
    let err = child.diagnostic.ok_or(io::ErrorKind::BrokenPipe)?;
    let (status, mut stdout, mut stderr) = timeout(limit, async {
        let status = async { child.guard.tool_status().await.map_err(io::Error::other) };
        tokio::try_join!(status, read(child.output), read(err))
    })
    .await??;
    if sdk && stdout.matches('\n').count() + stderr.matches('\n').count() >= 1997 {
        limit_sdk_stream(&mut stdout);
        limit_sdk_stream(&mut stderr);
    }
    if !stderr.is_empty() {
        stdout.push_str("\n[stderr]\n");
        stdout.push_str(&stderr);
    }
    Ok((status, stdout))
}

#[tokio::test]
async fn cancellation_and_deadline_hold_capacity_until_reaped() {
    use rustix::{
        io::Errno,
        process::{Pid, WaitId, WaitIdOptions as Flags, waitid},
    };
    static SLOT: Semaphore = Semaphore::const_new(1);
    if !available().await {
        return;
    }
    let dir = std::env::temp_dir().join(format!("cleanup-{}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let dir = super::Directory(dir);
    for deadline in [false, true] {
        let action = Action::Run {
            command: "sleep 30".into(),
        };
        let child = action
            .start(&dir.0, SLOT.try_acquire().unwrap())
            .await
            .unwrap();
        let id = Pid::from_raw(child.group as i32).unwrap();
        assert!(SLOT.try_acquire().is_err());
        if deadline {
            assert_eq!(
                complete(child, Duration::from_millis(40))
                    .await
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::TimedOut
            );
        } else {
            drop(child);
        }
        let _slot = timeout(Duration::from_secs(5), SLOT.acquire())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            waitid(
                WaitId::Pid(id),
                Flags::EXITED | Flags::NOHANG | Flags::NOWAIT
            ),
            Err(Errno::CHILD)
        ));
    }
}

#[tokio::test]
async fn search_never_forwards_worker_diagnostics_or_oversized_text() {
    static SLOT: Semaphore = Semaphore::const_new(1);
    for code in [0, 1] {
        let mut cmd = Command::new("/usr/bin/python3");
        cmd.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .args(["-I","-B","-c",&format!("import sys;print('host-marker'*65536,file=sys.stderr);print('界'*10000);sys.exit({code})")]);
        let child = Owned::launch(cmd, SLOT.acquire().await.unwrap())
            .await
            .unwrap();
        let (status, text) = search(child).await;
        assert!(!text.contains("host-marker") && text.len() <= 8192);
        if code == 0 {
            assert_eq!(status, Some(0));
            assert!(text.starts_with('界') && text.ends_with("[output truncated]"));
        } else {
            assert_ne!(status, Some(0));
            assert!(text.starts_with("Search failed") && !text.contains('界'));
        }
    }
}
