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

/// Create one directory without reusing an existing entry. On Windows the
/// parent supplies the initial ACL. Callers storing keys further restrict it.
pub(crate) fn create_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(windows)]
    fs::create_dir(path)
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
    verify_owner(path)?;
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

pub(crate) fn redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Windows reparse points include junctions as well as symbolic links.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(unix)]
    meta.is_symlink()
}

#[cfg(unix)]
fn private_owner(mode: u32, owner: u32, effective: u32) -> bool {
    mode & 0o077 == 0 && owner == effective
}

pub(crate) fn verify_owner(path: &Path) -> DirectoryResult<()> {
    let path = path.components().as_path();
    let meta = fs::symlink_metadata(path).map_err(DirectoryError::Inspect)?;
    if !meta.is_dir() || redirected(&meta) {
        return Err(DirectoryError::NotDirectory);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !private_owner(meta.mode(), meta.uid(), rustix::process::geteuid().as_raw()) {
            return Err(DirectoryError::Ownership);
        }
    }
    #[cfg(windows)]
    {
        use windows_permissions::{
            constants::{SeObjectType, SecurityInformation},
            utilities, wrappers,
        };
        let descriptor = wrappers::GetNamedSecurityInfo(
            path,
            SeObjectType::SE_FILE_OBJECT,
            SecurityInformation::Owner,
        )
        .map_err(DirectoryError::Inspect)?;
        let sid = utilities::current_process_sid().map_err(DirectoryError::Inspect)?;
        let owner =
            wrappers::GetSecurityDescriptorOwner(&descriptor).map_err(DirectoryError::Inspect)?;
        if !owner.is_some_and(|owner| wrappers::EqualSid(owner, &sid)) {
            return Err(DirectoryError::Ownership);
        }
    }
    Ok(())
}

/// Open operator-provisioned key material outside data and managed projects.
/// The host must keep all ancestors and (on Windows) inherited ACLs trusted.
pub(crate) fn private_file(
    path: &Path,
    root: &Path,
    projects: Option<&Path>,
) -> std::io::Result<fs::File> {
    use std::io::{Error, ErrorKind};
    let invalid = || Error::from(ErrorKind::PermissionDenied);
    let parent = path.parent().ok_or_else(invalid)?;
    if !path.is_absolute() || verify_owner(parent).is_err() {
        return Err(invalid());
    }
    let real = path.canonicalize()?;
    if real.starts_with(root.canonicalize()?)
        || projects
            .map(Path::canonicalize)
            .transpose()?
            .is_some_and(|p| real.starts_with(p))
    {
        return Err(invalid());
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || redirected(&meta) {
        return Err(invalid());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || redirected(&meta) {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !private_owner(meta.mode(), meta.uid(), rustix::process::geteuid().as_raw())
            || meta.nlink() != 1
        {
            return Err(invalid());
        }
    }
    Ok(file)
}

pub(crate) fn factor_key(
    path: &Path,
    root: &Path,
    projects: Option<&Path>,
) -> std::io::Result<zeroize::Zeroizing<[u8; 32]>> {
    use std::io::Read;
    let mut file = private_file(path, root, projects)?;
    if file.metadata()?.len() != 32 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut key = zeroize::Zeroizing::new([0; 32]);
    file.read_exact(key.as_mut())?;
    Ok(key)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn admin_requires_private_directory_and_matching_effective_user() {
        assert!(private_owner(0o700, 123, 123));
        assert!(!private_owner(0o700, 123, 124));
        assert!(!private_owner(0o750, 123, 123));
    }
}
