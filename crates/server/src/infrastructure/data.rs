//! An open, exclusively locked file is the instance guard. Never unlink it at shutdown.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::path::Path;

type DirectoryResult<T> = Result<T, DirectoryError>;

#[derive(thiserror::Error)]
pub(crate) enum DirectoryError {
    #[error("data_dir: cannot create directory")]
    Create(#[source] std::io::Error),
    #[error("data_dir: cannot inspect directory")]
    Inspect(#[source] std::io::Error),
    #[error("data_dir: cannot open lock")]
    OpenLock(#[source] std::io::Error),
    #[error("data_dir: cannot inspect lock")]
    InspectLock(#[source] std::io::Error),
    #[error("data_dir: cannot acquire lock")]
    Acquire(#[source] std::io::Error),
    #[error("data_dir: expected a real directory")]
    NotDirectory,
    #[cfg(unix)]
    #[error("data_dir: directory must be private and owned by the service user")]
    Ownership,
    #[error("data_dir: invalid lock file")]
    InvalidLock,
    #[error("data_dir: already locked")]
    Locked,
}

impl std::fmt::Debug for DirectoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

pub(crate) fn lock(path: &Path) -> DirectoryResult<File> {
    // A trailing slash or "/." makes Unix follow the final symlink even for lstat.
    // Trim these components without resolving links or collapsing "..".
    let path = path.components().as_path();
    let mut directory = DirBuilder::new();
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        directory.mode(0o700);
        options
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Permit read/write sharing for lock contenders, deny delete sharing.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options
            .share_mode(3)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    directory
        .recursive(true)
        .create(path)
        .map_err(DirectoryError::Create)?;
    let meta = fs::symlink_metadata(path).map_err(DirectoryError::Inspect)?;
    if !meta.is_dir() || redirected(&meta) {
        return Err(DirectoryError::NotDirectory);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(DirectoryError::Ownership);
        }
    }
    let file = options
        .open(path.join("server.lock"))
        .map_err(DirectoryError::OpenLock)?;
    let meta = file.metadata().map_err(DirectoryError::InspectLock)?;
    if !meta.is_file() || redirected(&meta) {
        return Err(DirectoryError::InvalidLock);
    }
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => DirectoryError::Locked,
        TryLockError::Error(source) => DirectoryError::Acquire(source),
    })?;
    Ok(file)
}

pub(super) fn redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Windows reparse points include junctions as well as symbolic links.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(unix)]
    meta.is_symlink()
}
