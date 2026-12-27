//! Pin the configured parent and identify a directory without reading its contents.
//! Registration never authorizes subsequent file I/O. Reopen and compare both
//! identities before use. Only the trusted host chooses the parent.

pub(crate) mod inputs;
use std::{fs, io, path::Path, sync::Arc};

pub(crate) struct Parent {
    scratch: std::path::PathBuf,
    location: std::path::PathBuf,
    #[cfg(unix)]
    directory: fs::File,
    #[cfg(windows)]
    directory: std::path::PathBuf,
    pub(crate) identity: String,
}

pub(super) fn identity_at(path: &Path) -> io::Result<String> {
    #[cfg(unix)]
    {
        identity(&fs::File::open(path)?)
    }
    #[cfg(windows)]
    {
        windows_identity(path)
    }
}

impl Parent {
    pub(crate) fn timer_directory(&self, id: &str) -> std::path::PathBuf {
        self.scratch.join(format!("claude-timer-{id}"))
    }
    pub(crate) fn claude_history_root(&self) -> std::path::PathBuf {
        self.scratch.join("claude-history")
    }
    pub(crate) fn history_root(&self) -> std::path::PathBuf {
        self.scratch.join("rpi-history")
    }
    pub(crate) fn coding_path(&self, root: &str, expected: &str) -> io::Result<std::path::PathBuf> {
        if !crate::domain::workspace::valid_path(root) || self.identify(root)? != expected {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = self.location.join(root);
        if fs::canonicalize(&path)? != path || identity_at(&path)? != expected {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(path)
    }

    pub(crate) fn pi_sessions(
        &self,
        session: crate::domain::authorization::SessionId,
    ) -> std::path::PathBuf {
        self.scratch.join(format!("pi-{}", session.encode()))
    }

    pub(crate) fn rpi_sessions(
        &self,
        session: crate::domain::authorization::SessionId,
    ) -> std::path::PathBuf {
        self.scratch.join(format!("rpi-{}", session.encode()))
    }

    pub(crate) fn open(path: &Path, data: &Path) -> io::Result<Arc<Self>> {
        let path = fs::canonicalize(path)?;
        let data = fs::canonicalize(data)?;
        if !path.is_dir() || path.starts_with(&data) || data.starts_with(&path) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::pin(path, data)
    }

    fn pin(path: std::path::PathBuf, data: std::path::PathBuf) -> io::Result<Arc<Self>> {
        let location = path.clone();
        #[cfg(unix)]
        let directory = fs::File::open(path)?;
        #[cfg(unix)]
        let identity = identity(&directory)?;
        #[cfg(windows)]
        let directory = path;
        #[cfg(windows)]
        let identity = windows_identity(&directory)?;
        Ok(Arc::new(Self {
            scratch: data,
            location,
            directory,
            identity,
        }))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn identify(&self, relative: &str) -> io::Result<String> {
        use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
        let dir = openat2(
            &self.directory,
            relative,
            OFlags::DIRECTORY | OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        )?;
        identity(&fs::File::from(dir))
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    pub(crate) fn identify(&self, relative: &str) -> io::Result<String> {
        use rustix::fs::{Mode, OFlags, openat};
        use std::os::unix::fs::MetadataExt;
        let mut dir = self.directory.try_clone()?;
        let volume = dir.metadata()?.dev();
        for component in relative.split('/') {
            dir = fs::File::from(openat(
                &dir,
                component,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
                Mode::empty(),
            )?);
            if dir.metadata()?.dev() != volume {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        identity(&dir)
    }

    #[cfg(windows)]
    pub(crate) fn identify(&self, relative: &str) -> io::Result<String> {
        use std::os::windows::fs::OpenOptionsExt;
        // Retain a deny-delete and deny-write handle on each component while
        // inspecting descendants. Never follow a reparse point.
        let mut guards = Vec::new();
        let mut path = self.directory.clone();
        for part in std::iter::once("").chain(relative.split('/')) {
            if !part.is_empty() {
                path.push(part);
            }
            let file = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(&path)?;
            let meta = file.metadata()?;
            if !meta.is_dir()
                || super::data::redirected(&meta)
                || (part.is_empty() && windows_identity(&path)? != self.identity)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            guards.push(file);
        }
        windows_identity(&path)
    }
}

#[cfg(unix)]
fn identity(file: &fs::File) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn windows_identity(path: &Path) -> io::Result<String> {
    windows_info(path, false)
}

#[cfg(windows)]
fn windows_info(path: &Path, single: bool) -> io::Result<String> {
    use winsafe::{HFILE, co};
    let error = |e: co::ERROR| io::Error::from_raw_os_error(e.raw() as i32);
    let (dir, _) = HFILE::CreateFile(
        path.to_str().ok_or(io::ErrorKind::InvalidInput)?,
        co::GENERIC::READ,
        Some(co::FILE_SHARE::READ | co::FILE_SHARE::WRITE),
        None,
        co::DISPOSITION::OPEN_EXISTING,
        co::FILE_ATTRIBUTE::NORMAL,
        Some(co::FILE_FLAG::BACKUP_SEMANTICS | co::FILE_FLAG::OPEN_REPARSE_POINT),
        None,
        None,
    )
    .map_err(error)?;
    let info = dir.GetFileInformationByHandle().map_err(error)?;
    if info.nFileIndex() == 0 || (single && info.nNumberOfLinks != 1) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!(
        "{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndex()
    ))
}
