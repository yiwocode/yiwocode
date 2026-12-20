//! The registered identity must still be the directory we open.
//! Only read through the validated handle. Never deliver by reopening a path.
use super::Parent;
use crate::application::login::preflight::{ProjectFile, WorkspaceReader};
use crate::domain::attachments::{MAX_BYTES, Object};
use std::{
    fs::File,
    io::{self, Read},
    sync::Arc,
};
use zeroize::Zeroizing;

pub(crate) struct Workspace {
    pub parent: Arc<Parent>,
    pub root: String,
    pub identity: String,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

impl WorkspaceReader for Workspace {
    fn read(&self, path: &str) -> io::Result<ProjectFile> {
        let (file, identity) = self.open(path)?;
        let before = file.metadata()?;
        if !before.is_file() || before.len() > MAX_BYTES as u64 {
            return Err(invalid());
        }
        let mut data = Zeroizing::new(Vec::with_capacity(before.len() as usize));
        (&file).take(MAX_BYTES as u64 + 1).read_to_end(&mut data)?;
        let (current, new_identity) = self.open(path)?;
        let after = current.metadata()?;
        if data.len() as u64 != before.len()
            || after.len() != before.len()
            || after.modified()? != before.modified()?
            || identity != new_identity
        {
            return Err(invalid());
        }
        let name = path.rsplit('/').next().ok_or_else(invalid)?;
        let object = Object::project(name.into(), data).ok_or_else(invalid)?;
        Ok(ProjectFile { object, identity })
    }
}

#[cfg(unix)]
impl Workspace {
    fn open(&self, path: &str) -> io::Result<(File, String)> {
        use rustix::fs::{Mode, OFlags};
        use std::os::unix::fs::MetadataExt;
        fn child(dir: &File, path: &str, flags: OFlags) -> io::Result<File> {
            let flags = flags | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            #[cfg(target_os = "linux")]
            {
                use rustix::fs::{ResolveFlags, openat2};
                Ok(File::from(openat2(
                    dir,
                    path,
                    flags,
                    Mode::empty(),
                    ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
                )?))
            }
            #[cfg(not(target_os = "linux"))]
            {
                use rustix::fs::openat;
                let volume = dir.metadata()?.dev();
                let mut parent = dir.try_clone()?;
                let mut parts = path.split('/').peekable();
                while let Some(part) = parts.next() {
                    let mode = if parts.peek().is_some() {
                        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW
                    } else {
                        flags
                    };
                    parent = File::from(openat(&parent, part, mode, Mode::empty())?);
                    if parent.metadata()?.dev() != volume {
                        return Err(invalid());
                    }
                }
                Ok(parent)
            }
        }
        let root = child(
            &self.parent.directory,
            &self.root,
            OFlags::RDONLY | OFlags::DIRECTORY,
        )?;
        if super::identity(&root)? != self.identity {
            return Err(invalid());
        }
        let file = child(
            &root,
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
        )?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(invalid());
        }
        Ok((
            file,
            format!(
                "{}:{}:{}:{}",
                meta.dev(),
                meta.ino(),
                meta.ctime(),
                meta.ctime_nsec()
            ),
        ))
    }
}

#[cfg(windows)]
impl Workspace {
    fn open(&self, path: &str) -> io::Result<(File, String)> {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
        let mut guards = Vec::new();
        let mut absolute = self.parent.directory.clone();
        let mut add = |part: &str, dir: bool| -> io::Result<(File, String)> {
            if !part.is_empty() {
                absolute.push(part);
            }
            let file = OpenOptions::new()
                .read(true)
                .share_mode(1)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(&absolute)?;
            let meta = file.metadata()?;
            if super::super::data::redirected(&meta)
                || (if dir { !meta.is_dir() } else { !meta.is_file() })
            {
                return Err(invalid());
            }
            let id = super::windows_info(&absolute, !dir)?;
            Ok((file, id))
        };
        let (parent, base) = add("", true)?;
        if base != self.parent.identity {
            return Err(invalid());
        }
        guards.push(parent);
        let mut root = String::new();
        for part in self.root.split('/') {
            let (file, id) = add(part, true)?;
            guards.push(file);
            root = id;
        }
        if root != self.identity {
            return Err(invalid());
        }
        let mut components = path.split('/').peekable();
        while let Some(part) = components.next() {
            if components.peek().is_none() {
                return add(part, false);
            }
            guards.push(add(part, true)?.0);
        }
        Err(invalid())
    }
}
