//! Optional host SDK for scoped observations and explicit metadata writes.
use super::{
    Error, Result,
    supervisor::{Owned, Permit},
};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use yiwocode_protocol::native::listing::Listing;
use yiwocode_protocol::native::local::Local;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Inspect,
    Records,
    Edit,
}

pub(super) struct Runtime {
    pub(super) node: PathBuf,
    pub(super) sdk: PathBuf,
    pub(super) config: PathBuf,
}

pub(super) fn config() -> Option<PathBuf> {
    let config = match env::var_os("CLAUDE_CONFIG_DIR") {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(env::var_os(if cfg!(windows) {
            "USERPROFILE"
        } else {
            "HOME"
        })?)
        .join(".claude"),
    };
    Some(config)
}

impl Runtime {
    pub(super) fn configured() -> Option<Self> {
        let node = PathBuf::from(env::var_os("YIWOCODE_CLAUDE_NODE")?);
        let sdk = PathBuf::from(env::var_os("YIWOCODE_CLAUDE_SDK")?);
        let config = config()?;
        if [&node, &sdk, &config]
            .iter()
            .any(|path| !path.is_absolute() || path.to_str().is_none_or(|s| s.contains('*')))
        {
            return None;
        }
        Some(Self { node, sdk, config })
    }

    pub(super) async fn inspect(
        &self,
        dir: &Path,
        id: &str,
        permit: Permit,
        records: bool,
        writer: Option<std::fs::File>,
    ) -> Listing {
        let (mode, unavailable) = if records {
            (Mode::Records, Listing::RecordsUnavailable {})
        } else {
            (Mode::Inspect, Listing::HistoryUnavailable {})
        };
        self.read(dir, id, permit, mode, writer)
            .await
            .unwrap_or(unavailable)
    }

    fn command(&self, dir: &Path, id: &str, mode: Mode) -> Result<Command> {
        let edit = mode == Mode::Edit;
        if !super::super::uuid(id) {
            return Err(Error::Identity);
        }
        let enabled = env::var("YIWOCODE_CLAUDE_HISTORY_WRITES").as_deref() == Ok("1");
        if edit && !enabled {
            return Err(Error::Identity);
        }
        let name: String = dir
            .to_str()
            .ok_or(Error::Identity)?
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let prefix = self.config.join("projects").join(name).join(id);
        let mut cmd = Command::new(&self.node);
        cmd.env_clear()
            .current_dir(&self.sdk)
            .env("CLAUDE_CONFIG_DIR", &self.config)
            .stdin(if edit { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .args(["--permission", "--max-old-space-size=96", "--allow-fs-read"])
            .arg(&self.sdk)
            .arg("--allow-fs-read")
            .arg(self.config.join("projects"));
        if edit {
            let mut allowed = prefix.as_os_str().to_owned();
            allowed.push("*");
            cmd.arg("--allow-fs-write").arg(allowed);
        }
        cmd.args([
            "--input-type=module",
            "--eval",
            if mode == Mode::Records {
                include_str!("records.mjs")
            } else {
                include_str!("history.mjs")
            },
            "--",
        ])
        .arg(&self.sdk)
        .arg(dir)
        .arg(id);
        if enabled || mode == Mode::Records {
            cmd.arg(prefix);
        }
        if edit {
            cmd.arg("edit");
        }
        if cfg!(windows)
            && let Some(root) = env::var_os("SystemRoot")
        {
            cmd.env("SystemRoot", root);
        }
        Ok(cmd)
    }

    // The SDK waits on stdin. No operation or user data is supplied until
    // the durable attempt and authorization checks in the dispatch path.
    pub(super) async fn prepare(
        &self,
        dir: &Path,
        id: &str,
        permit: Permit,
        op: &Local,
        writer: Option<std::fs::File>,
    ) -> Result<Owned> {
        let mut child =
            Owned::launch_with_writer(self.command(dir, id, Mode::Edit)?, permit, writer).await?;
        let mut output = Zeroizing::new(Vec::new());
        let mut reader = BufReader::new(&mut child.output);
        (&mut reader)
            .take(513)
            .read_until(b'\n', &mut output)
            .await?;
        if output.len() > 512
            || !output.ends_with(b"\n")
            || !reader.buffer().is_empty()
            || !op.applicable(&parse(&output)?)
        {
            return Err(Error::Identity);
        }
        Ok(child)
    }

    async fn read(
        &self,
        dir: &Path,
        id: &str,
        permit: Permit,
        mode: Mode,
        writer: Option<std::fs::File>,
    ) -> Result<Listing> {
        let child = Owned::launch_with_writer(self.command(dir, id, mode)?, permit, writer).await?;
        let mut output = Zeroizing::new(Vec::new());
        child.output.take(513).read_to_end(&mut output).await?;
        if output.len() > 512 {
            return Err(Error::Identity);
        }
        drop(child.guard.wait().await?);
        if mode == Mode::Records {
            let value: Listing = serde_json::from_slice(&output).map_err(|_| Error::Identity)?;
            return match value {
                Listing::Records { .. } if value.valid() => Ok(value),
                _ => Err(Error::Identity),
            };
        }
        parse(&output)
    }
}

impl super::Live {
    pub(super) async fn history_result(&mut self) -> Result<super::Event> {
        use super::{Choice, Event};
        let Some(Choice::Local(op)) = &self.choice else {
            return Err(Error::Identity);
        };
        let message = match op {
            Local::Archive => "Native history archived. A new message will reopen it.",
            Local::Unarchive => "Native history unarchived.",
            Local::Title(_) => "Native history title verified.",
            Local::Tag(_) => "Native history tagged.",
            Local::Untag => "Native history tag removed.",
            _ => return Err(Error::Identity),
        };
        (&mut self.output)
            .take(64 - self.partial.len() as u64)
            .read_to_end(&mut self.partial)
            .await?;
        if self.partial.as_slice() != op.name().as_bytes() {
            return Err(Error::Identity);
        }
        drop(self.owner.join().await?);
        self.pending.push_back(Event::Completed(None));
        Ok(Event::Text(message.into()))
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
