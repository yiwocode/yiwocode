//! Explicit handoff metadata and private file access shared by native adapters.
use super::data;
use crate::domain::{authorization::ProjectId, history::Metadata};
use serde::Deserialize;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Grant {
    pub(crate) version: u8,
    pub(crate) account: String,
    pub(crate) owner_id: String,
    pub(crate) workspace_id: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) note: String,
    pub(crate) access: String,
    pub(crate) bytes: usize,
    pub(crate) sha256: String,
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

pub(crate) fn file(path: &Path, write: bool) -> std::io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || data::redirected(&meta) {
        return Err(std::io::ErrorKind::InvalidData.into());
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
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    options.open(path)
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
