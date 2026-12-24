//! Host handoffs only. RPi does not lock its own JSONL. An administrator
//! must first retire the external writer and transfer exclusive custody.
//! Every subsequent writer must hold writer.lock, including host maintenance.
use super::{Error, MAX_FRAME, Result, RpiError, Value, data, process, session};
use crate::domain::{
    authorization::ProjectId,
    history::{Metadata, Preview, State},
    native::safe_label,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, TryLockError},
    io::Read,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Grant {
    version: u8,
    account: String,
    owner_id: String,
    workspace_id: String,
    title: String,
    #[serde(default)]
    note: String,
    access: String,
    bytes: usize,
    sha256: String,
}

pub(crate) struct Scope {
    pub root: PathBuf,
    pub project: ProjectId,
    pub owner: String,
    pub workspace: String,
    pub cwd: PathBuf,
}

pub(crate) struct Offer {
    pub metadata: Metadata,
    pub native: String,
    pub history: Option<History>,
}

pub(crate) struct History {
    pub writer: File,
    pub directory: PathBuf,
    pub digest: [u8; 32],
    pub appended: bool,
    pub effort: String,
    pub messages: Vec<Message>,
}

pub(crate) struct Message {
    pub id: String,
    pub role: &'static str,
    pub text: Zeroizing<String>,
}

fn file(path: &Path, write: bool) -> Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || data::redirected(&meta) {
        return Err(RpiError::State.into());
    }
    let mut options = File::options();
    options.read(true).write(write);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(RpiError::State.into());
        }
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    Ok(options.open(path)?)
}

pub(crate) fn account() -> Option<String> {
    std::env::var("YIWOCODE_RPI_HISTORY_ACCOUNT")
        .ok()
        .filter(|v| !v.trim().is_empty() && v.len() <= 128 && safe_label(v))
}

impl Scope {
    fn project_dir(&self) -> Result<PathBuf> {
        data::verify_owner(&self.root)?;
        let dir = self.root.join(self.project.encode());
        data::verify_owner(&dir)?;
        Ok(dir)
    }

    pub(crate) fn scan(&self, selected: Option<&str>) -> Result<Vec<Offer>> {
        let mut offers = Vec::new();
        let Some(alias) = account() else {
            return Ok(offers);
        };
        let dir = self.root.join(self.project.encode());
        if !self.root.try_exists()? {
            return Ok(offers);
        }
        data::verify_owner(&self.root)?;
        if !dir.try_exists()? {
            return Ok(offers);
        }
        for (index, entry) in fs::read_dir(self.project_dir()?)?.enumerate() {
            if index >= 16 {
                return Err(RpiError::State.into());
            }
            let name = entry?.file_name();
            let Some(id) = name.to_str() else { continue };
            match self.read(id, &alias, selected) {
                Ok(Some(item)) => offers.push(item),
                // An absent or malformed grant never establishes visibility.
                Ok(None) => (),
                Err(e) if invalid_source(&e) => (),
                Err(e) => return Err(e),
            }
        }
        offers.sort_by(|a, b| a.metadata.id.cmp(&b.metadata.id));
        Ok(offers)
    }

    pub(crate) fn resume(&self, native: &str, selector: &str, digest: &[u8]) -> Result<History> {
        let item = self
            .read(native, &account().ok_or(RpiError::State)?, Some(selector))?
            .ok_or(RpiError::State)?;
        item.history
            .filter(|h| h.digest == digest && item.metadata.id == selector)
            .ok_or(RpiError::State.into())
    }

    fn read(&self, native: &str, alias: &str, selected: Option<&str>) -> Result<Option<Offer>> {
        if !session::valid_id(native) || native.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(RpiError::State.into());
        }
        let dir = self.project_dir()?.join(native);
        data::verify_owner(&dir)?;
        let writer = file(&dir.join("writer.lock"), true)?;
        let available = match writer.try_lock() {
            Ok(()) => true,
            Err(TryLockError::WouldBlock) => false,
            Err(TryLockError::Error(e)) => return Err(e.into()),
        };
        let mut manifest = Vec::new();
        file(&dir.join("handoff.json"), false)?
            .take(4097)
            .read_to_end(&mut manifest)?;
        if manifest.len() > 4096 {
            return Err(RpiError::Protocol.into());
        }
        let grant: Grant = serde_json::from_slice(&manifest).map_err(|_| RpiError::Protocol)?;
        if grant.version != 1
            || grant.access != "exclusive"
            || grant.account != alias
            || grant.workspace_id != self.workspace
            || grant.owner_id != self.owner
            || grant.title.trim().is_empty()
            || grant.title.len() > 128
            || grant.note.len() > 256
            || !safe_label(&grant.note)
            || !safe_label(&grant.title)
            || !(1..=MAX_FRAME).contains(&grant.bytes)
        {
            return Err(RpiError::State.into());
        }
        let id = hex(&Sha256::new()
            .chain_update(b"yiwo/rpi/handoff/v1")
            .chain_update(self.project.encode())
            .chain_update(native)
            .chain_update(manifest)
            .finalize());
        if selected.is_some_and(|key| key != id) {
            return Ok(None);
        }
        let mut preview = Preview {
            root: String::new(),
            note: grant.note,
            title: grant.title,
            updated: 0,
            model: String::new(),
            session: None,
        };
        let (state, history) = if available {
            match self.contents(
                native,
                &dir,
                writer,
                &grant.sha256,
                grant.bytes,
                &mut preview,
            ) {
                Ok(history) => (State::Available, Some(history)),
                // The selected grant was valid. A changed original must
                // yield a conflict, never a missing grant or a new binding.
                Err(e) if invalid_source(&e) && selected.is_some() => (State::Unverified, None),
                Err(e) => return Err(e),
            }
        } else {
            (State::External, None)
        };
        let metadata = Metadata {
            id,
            source: "rpi",
            state,
            preview: Some(preview),
        };
        Ok(Some(Offer {
            metadata,
            native: native.to_owned(),
            history,
        }))
    }

    fn contents(
        &self,
        native: &str,
        dir: &Path,
        writer: File,
        sha256: &str,
        bytes: usize,
        preview: &mut Preview,
    ) -> Result<History> {
        let directory = dir.join("history");
        let path = session::prepare(&self.cwd, &directory, Some((native, true)))?
            .ok_or(RpiError::State)?;
        let mut source = Zeroizing::new(Vec::new());
        file(&path, false)?
            .take(bytes as u64 + 1)
            .read_to_end(&mut source)?;
        let prefix = source.get(..bytes).ok_or(RpiError::State)?;
        let digest = Sha256::digest(prefix);
        if hex(&digest) != sha256 || !prefix.ends_with(b"\n") {
            return Err(RpiError::State.into());
        }
        let (effort, messages) = parse(prefix, preview)?;
        Ok(History {
            writer,
            directory,
            digest: digest.into(),
            appended: source.len() > bytes,
            effort,
            messages,
        })
    }
}

fn invalid_source(error: &Error) -> bool {
    match error {
        Error::Protocol(_)
        | Error::Directory(data::DirectoryError::Ownership | data::DirectoryError::NotDirectory) => {
            true
        }
        Error::Io(e) | Error::Directory(data::DirectoryError::Inspect(e)) => {
            e.kind() == std::io::ErrorKind::NotFound
        }
        _ => false,
    }
}

// Only accept a linear, complete text history with the service's tool-free
// system preamble. Thinking, diagnostics and arbitrary native events stay local.
fn parse(bytes: &[u8], preview: &mut Preview) -> Result<(String, Vec<Message>)> {
    let mut records = Vec::new();
    let mut parent = Value::Null;
    let mut ids = std::collections::HashSet::new();
    for line in bytes.split_inclusive(|b| *b == b'\n').skip(1) {
        if records.len() >= 23 {
            return Err(RpiError::Protocol.into());
        }
        let row =
            yiwocode_protocol::checked_json(line.strip_suffix(b"\n").ok_or(RpiError::Protocol)?)
                .map_err(RpiError::from)?;
        let id = row["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
            .ok_or(RpiError::Protocol)?;
        if row["parentId"] != parent || !ids.insert(id.to_owned()) {
            return Err(RpiError::Protocol.into());
        }
        parent = row["id"].clone();
        records.push(row);
    }
    let [model, thinking, system, rest @ ..] = records.as_slice() else {
        return Err(RpiError::Protocol.into());
    };
    if model["type"] != "model_change"
        || thinking["type"] != "thinking_level_change"
        || system["type"] != "message"
        || system["message"]["role"] != "system"
        || system["message"]["content"] != ""
        || system["message"]["sections"]["preamble"] != process::PREAMBLE
        || rest.is_empty()
        || !rest.len().is_multiple_of(2)
    {
        return Err(RpiError::Protocol.into());
    }
    preview.model = format!(
        "{}/{}",
        model["provider"].as_str().ok_or(RpiError::Model)?,
        model["modelId"].as_str().ok_or(RpiError::Model)?
    );
    let effort = thinking["thinkingLevel"].as_str().ok_or(RpiError::Model)?;
    process::target(&preview.model, effort)?;
    let mut messages = Vec::new();
    for (index, row) in rest.iter().enumerate() {
        let msg = &row["message"];
        let assistant = index % 2 == 1;
        let role = if assistant { "assistant" } else { "user" };
        if row["type"] != "message"
            || msg["role"] != role
            || (assistant
                && (msg["stopReason"] != "stop"
                    || msg["provider"] != model["provider"]
                    || msg["model"] != model["modelId"]
                    || msg["thinkingLevel"] != effort))
        {
            return Err(RpiError::Protocol.into());
        }
        let mut text = Zeroizing::new(String::new());
        for part in msg["content"].as_array().ok_or(RpiError::Protocol)? {
            match part["type"].as_str() {
                Some("text") => text.push_str(part["text"].as_str().ok_or(RpiError::Protocol)?),
                Some("thinking" | "redacted_thinking") if assistant => {}
                _ => return Err(RpiError::Protocol.into()),
            }
        }
        if text.is_empty() || text.len() > 65536 {
            return Err(RpiError::Protocol.into());
        }
        preview.updated = msg["timestamp"]
            .as_i64()
            .filter(|t| (1..=253402300799999).contains(t))
            .ok_or(RpiError::Protocol)?;
        messages.push(Message {
            id: row["id"].as_str().ok_or(RpiError::Protocol)?.to_owned(),
            role,
            text,
        });
    }
    Ok((effort.to_owned(), messages))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const CHARS: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        value.push(CHARS[usize::from(b >> 4)] as char);
        value.push(CHARS[usize::from(b & 15)] as char);
    }
    value
}
