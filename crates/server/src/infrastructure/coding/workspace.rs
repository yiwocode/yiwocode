//! A private single-run channel for native Pi SDK tools and the RPi
//! built-in MCP client. Neither the model nor a client supplies a program.
mod sandbox;

use super::{
    Event, ToolStage,
    changes::{Image, Report},
};
use crate::infrastructure::data;
use sandbox::Action;
use std::{
    collections::VecDeque,
    env, fs,
    future::Future,
    io,
    os::{fd::AsRawFd, unix::fs::symlink},
    path::{Path, PathBuf},
    pin::Pin,
    process::Command,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};
use zeroize::Zeroizing;

pub(crate) fn node() -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("node"))
        .find(|p| p.is_file())
}

pub(crate) async fn sandbox_available() -> bool {
    sandbox::available().await
}

pub(crate) async fn available() -> bool {
    node().is_some() && sandbox::available().await
}

struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        // This is a newly created private child. Never follow its native links.
        let _ = fs::remove_dir_all(&self.0);
    }
}

enum Effect {
    Patch(String),
    Saved(Image),
}
type Outcome = (Event, Option<Effect>);
type Operation = Pin<Box<dyn Future<Output = io::Result<Outcome>> + Send + Sync>>;
pub(crate) struct Workspace {
    directory: Directory,
    listener: UnixListener,
    cwd: PathBuf,
    root: fs::File,
    provider: &'static str,
    reading: Option<BufReader<UnixStream>>,
    buffer: Zeroizing<Vec<u8>>,
    waiting: Option<(UnixStream, Option<Action>)>,
    events: VecDeque<Event>,
    running: Option<Operation>,
    ordinal: u16,
    changes: Report,
    patches: Option<String>,
}

impl Workspace {
    pub(crate) fn open(
        parent: &Path,
        cwd: &Path,
        provider: &'static str,
    ) -> io::Result<Option<Self>> {
        if !Path::new("/usr/bin/bwrap").is_file() || !Path::new("/usr/bin/python3").is_file() {
            return Ok(None);
        }
        data::verify_owner(parent).map_err(io::Error::other)?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let dir = parent.join(format!("tools-{:032x}", u128::from_ne_bytes(random)));
        data::create_directory(&dir)?;
        let directory = Directory(dir);
        let fd = fs::File::open(&directory.0)?;
        let listener = UnixListener::bind(format!("/proc/self/fd/{}/call", fd.as_raw_fd()))?;
        Ok(Some(Self {
            directory,
            listener,
            cwd: cwd.to_owned(),
            root: fs::File::open(cwd)?,
            provider,
            reading: None,
            buffer: Zeroizing::default(),
            waiting: None,
            events: VecDeque::new(),
            running: None,
            ordinal: 0,
            changes: Report::default(),
            patches: Some(String::new()),
        }))
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory.0
    }

    pub(crate) fn configure_rpi(&self, cmd: &mut Command, node: &Path) -> io::Result<()> {
        let agent = env::var_os("RPI_CODING_AGENT_DIR")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".rpi/agent")))
            .filter(|p| p.is_absolute())
            .ok_or(io::ErrorKind::NotFound)?;
        let dir = self.directory();
        for name in ["auth.json", "models.json"] {
            let file = agent.join(name);
            if file.try_exists()? {
                symlink(file, dir.join(name))?;
            }
        }
        fs::write(
            dir.join("settings.json"),
            r#"{"compaction":{"enabled":false},"retry":{"enabled":false}}"#,
        )?;
        let script = dir.join("tools.mjs");
        fs::write(
            &script,
            concat!(
                "const catalog = ",
                include_str!("workspace/catalog.json"),
                ";\n",
                include_str!("workspace/tools.mjs"),
                "\n",
                include_str!("workspace/mcp.mjs")
            ),
        )?;
        let config = serde_json::json!({"mcpServers":{"yiwo":{"command":node,"args":[script],"exposure":"direct","timeout":600}}});
        fs::write(dir.join("mcp.json"), serde_json::to_vec(&config)?)?;
        cmd.arg("--agent-dir").arg(dir).args([
            "--no-builtin-tools",
            "-e",
            "builtin:mcp",
            "--tools",
            "mcp__yiwo__read,mcp__yiwo__write,mcp__yiwo__edit,mcp__yiwo__run",
        ]);
        Ok(())
    }

    pub(crate) fn idle(&self) -> bool {
        self.waiting.is_none()
            && self.running.is_none()
            && self.events.is_empty()
            && self.reading.is_none()
    }

    pub(crate) async fn next(&mut self) -> io::Result<Event> {
        if let Some(event) = self.events.pop_front() {
            return Ok(event);
        }
        if let Some(operation) = &mut self.running {
            let (event, patch) = operation.await?;
            if let Some(Effect::Saved(image)) = patch {
                if let Some(text) = self.changes.record(image) {
                    self.events.push_back(Event::Diff {
                        revision: self.ordinal.into(),
                        text,
                    });
                }
            } else if let Some(Effect::Patch(patch)) = patch {
                // Only successful file operations produce reports. An incomplete
                // report clears the snapshot. Command output is never a diff.
                self.patches = self
                    .patches
                    .take()
                    .filter(|prior| !patch.is_empty() && prior.len() + patch.len() <= 32768)
                    .map(|mut prior| {
                        prior.push_str(&patch);
                        prior
                    });
                self.events.push_back(Event::Diff {
                    revision: self.ordinal.into(),
                    text: self.patches.clone().unwrap_or_default(),
                });
            }
            self.running = None;
            return Ok(event);
        }
        if let Some((peer, _)) = &self.waiting {
            peer.readable().await?;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if self.reading.is_none() {
            self.reading = Some(BufReader::new(self.listener.accept().await?.0));
        }
        let reader = self.reading.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let limit = if self.provider == "Pi" {
            2 * 1024 * 1024
        } else {
            16384
        };
        reader
            .take((limit - self.buffer.len()) as u64)
            .read_until(b'\n', &mut self.buffer)
            .await?;
        let bytes = std::mem::take(&mut self.buffer);
        let line = bytes
            .strip_suffix(b"\n")
            .ok_or(io::ErrorKind::InvalidData)?;
        let reader = self.reading.take().ok_or(io::ErrorKind::BrokenPipe)?;
        if !reader.buffer().is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let peer = reader.into_inner();
        let action: Option<Action> = serde_json::from_slice(line).ok().filter(|op| match op {
            Action::Save { .. } | Action::Load { .. } | Action::Bash { .. } => {
                self.provider == "Pi"
            }
            _ => line.len() < 16384,
        });
        let preview = action
            .as_ref()
            .and_then(Action::preview)
            .filter(|(_, s)| s.len() <= 15000);
        let allow = preview.is_some();
        let (name, summary) = preview.unwrap_or((
            "Workspace",
            "Unsupported operation. Deny this request.".to_owned(),
        ));
        self.ordinal = self
            .ordinal
            .checked_add(1)
            .filter(|n| *n <= 64)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.waiting = Some((peer, action.filter(|_| allow)));
        let detail = format!(
            "{} · {}\n{}\nTool results are sent to this model.",
            self.provider,
            self.cwd
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Workspace"),
            summary
        );
        self.events.push_back(Event::Approval {
            key: u64::from(self.ordinal),
            detail,
            allow,
        });
        Ok(Event::Tool {
            ordinal: self.ordinal,
            stage: ToolStage::Started(name),
            text: format!("{summary}\n"),
        })
    }

    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> io::Result<()> {
        let ordinal = self.ordinal;
        if key != u64::from(ordinal) || !self.events.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (mut peer, action) = self.waiting.take().ok_or(io::ErrorKind::BrokenPipe)?;
        // Tokio can return WouldBlock from cached readiness even after EOF.
        // Sample the nonblocking socket itself at the launch boundary.
        if !matches!(
            rustix::io::read(&peer, &mut [0u8]),
            Err(rustix::io::Errno::AGAIN)
        ) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let load = matches!(action, Some(Action::Load { .. }));
        let bash = match &action {
            Some(Action::Bash { timeout, .. }) => {
                Some(std::time::Duration::from_secs(timeout.unwrap_or(120)))
            }
            _ => None,
        };
        let child = if allow {
            Some(
                action
                    .as_ref()
                    .ok_or(io::ErrorKind::InvalidInput)?
                    .launch(Path::new(&format!(
                        "/proc/self/fd/{}",
                        self.root.as_raw_fd()
                    )))
                    .await?,
            )
        } else {
            None
        };
        self.events.push_back(Event::Resolved(key));
        self.running = Some(Box::pin(async move {
            let (status, mut output) = match child {
                Some(child) => tokio::select! {
                    biased;
                    closed=peer.readable()=>{closed?;return Err(io::ErrorKind::BrokenPipe.into())},
                    result=async {
                        if load {sandbox::load(child).await}
                        else if let Some(limit) = bash {sandbox::complete(child,limit).await}
                        else {sandbox::finish(child).await}
                    }=>result?,
                },
                None => (None, "Request denied. Do not retry.".to_owned()),
            };
            let ok = status == Some(0);
            let file_io = matches!(action, Some(Action::Load { .. } | Action::Save { .. }));
            let mut native = None;
            let patch = match action {
                Some(Action::Save {
                    path,
                    before,
                    content,
                }) if ok => {
                    output = format!("Updated {path}");
                    Some(Effect::Saved(Image {
                        path,
                        before: before.map(Zeroizing::new),
                        after: Some(Zeroizing::new(content)),
                    }))
                }
                Some(Action::Load { path }) if ok => {
                    let label = format!("Read {path} ({} bytes)", output.len());
                    native = Some(std::mem::replace(&mut output, label));
                    None
                }
                Some(Action::Bash { .. }) if status.is_some() => {
                    native = Some(output.clone());
                    None
                }
                Some(Action::Edit { .. } | Action::Write { .. }) if ok => Some(Effect::Patch(
                    std::mem::replace(&mut output, "File updated".into()),
                )),
                _ => None,
            };
            let stage = if ok {
                ToolStage::Completed(if file_io { None } else { status })
            } else {
                ToolStage::Failed
            };
            let text = match status.filter(|_| !file_io) {
                Some(code) => format!("{output}\nExit {code}"),
                None => output,
            };
            let reply = if let Some(data) = native {
                serde_json::json!({"data":data,"exitCode":status})
            } else {
                serde_json::json!({"isError":!ok,"content":[{"type":"text","text":text}]})
            };
            peer.write_all(format!("{reply}\n").as_bytes()).await?;
            Ok((
                Event::Tool {
                    ordinal,
                    stage,
                    text,
                },
                patch,
            ))
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
