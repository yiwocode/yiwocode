//! Offline recovery point for a validated main file with no pending journal.
//! The caller holds the root lock and has closed the immutable probe.

use super::inspect;
use super::{DatabaseError, DatabaseResult};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

const HEADROOM: u64 = 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct Storage {
    pub(super) available: fn(&Path) -> io::Result<u64>,
    pub(super) copy: fn(&mut File, &mut File) -> io::Result<u64>,
}

pub(super) const LOCAL: Storage = Storage {
    available: |path| fs4::available_space(path),
    copy: io::copy,
};

fn verify(source: &Path, point: &Path) -> io::Result<()> {
    let mut original = File::open(source)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Keep the source open. Denying read sharing makes the second open fail
        // if the recovery name is a hard link to the same Windows file.
        options.share_mode(0);
    }
    let mut saved = options.open(point)?;
    let mut left = [0; 16384];
    let mut right = [0; 16384];
    loop {
        let n = original.read(&mut left)?;
        if n == 0 {
            if saved.read(&mut right[..1])? == 0 {
                return Ok(());
            }
            return Err(io::ErrorKind::InvalidData.into());
        }
        saved.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

fn save(source: &Path, point: &Path, storage: Storage) -> DatabaseResult<()> {
    let staging = point.with_extension("partial");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(&staging).map_err(DatabaseError::Copy)?;
    let result = (|| {
        (storage.copy)(&mut File::open(source)?, &mut output)?;
        output.sync_all()?;
        drop(output);
        verify(source, &staging)?;
        fs::rename(&staging, point)
    })();
    // Only the file created by this invocation is eligible for cleanup.
    match result {
        Ok(()) => Ok(()),
        Err(error) => super::finish(
            Err(DatabaseError::Copy(error)),
            fs::remove_file(staging).map_err(DatabaseError::Copy),
        ),
    }
}

fn check_space(root: &Path, storage: Storage, size: u64, needs_copy: bool) -> DatabaseResult<()> {
    // Allow one full journal plus metadata growth, and the copy if needed.
    // This is an estimate. SQLite must still handle a later write failure.
    let required = size
        .checked_mul(if needs_copy { 2 } else { 1 })
        .and_then(|n| n.checked_add(HEADROOM))
        .ok_or(DatabaseError::SpaceOverflow)?;
    let available = (storage.available)(root).map_err(DatabaseError::SpaceCheck)?;
    if available < required {
        return Err(DatabaseError::InsufficientSpace);
    }
    Ok(())
}

pub(super) fn protect(source: &Path, version: i32, storage: Storage) -> DatabaseResult<()> {
    let root = source.parent().ok_or(DatabaseError::MissingSource)?;
    let point = source.with_file_name(format!("yiwocode.v{version}.recovery"));
    let size = inspect(source)?.ok_or(DatabaseError::MissingSource)?;
    let exists = inspect(&point)?.is_some();
    check_space(root, storage, size, !exists)?;
    if exists {
        verify(source, &point).map_err(DatabaseError::Conflict)?;
    } else {
        save(source, &point, storage)?;
    }
    #[cfg(unix)]
    File::open(root)
        .and_then(|file| file.sync_all())
        .map_err(DatabaseError::Copy)?;
    // Copying or comparing a large file can take long enough for free space to change.
    check_space(root, storage, size, false)
}
