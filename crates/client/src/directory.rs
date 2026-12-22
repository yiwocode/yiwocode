//! Lock one device directory across read, validation and atomic replacement.

use crate::{Connections, Error};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const MAX_DIRECTORY: usize = 64 * 1024;

pub(crate) struct Directory {
    root: PathBuf,
    _lock: File,
}

pub(super) fn check(path: &Path, dir: bool) -> Result<(), Error> {
    let meta = fs::symlink_metadata(path)?;
    if !(if dir { meta.is_dir() } else { meta.is_file() }) {
        return Err(Error::Invalid);
    }
    #[cfg(unix)]
    if meta.mode() & 0o077 != 0
        || meta.uid() != rustix::process::geteuid().as_raw()
        || (!dir && meta.nlink() != 1)
    {
        return Err(Error::Invalid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_permissions::{
            constants::{SeObjectType, SecurityInformation},
            utilities, wrappers,
        };
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::Invalid);
        }
        let descriptor = wrappers::GetNamedSecurityInfo(
            path,
            SeObjectType::SE_FILE_OBJECT,
            SecurityInformation::Owner,
        )?;
        let sid = utilities::current_process_sid()?;
        let owner = wrappers::GetSecurityDescriptorOwner(&descriptor)?;
        if !owner.is_some_and(|owner| wrappers::EqualSid(owner, &sid)) {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

pub(super) fn create(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

impl Directory {
    pub(super) fn private_root() -> Result<PathBuf, Error> {
        let root = std::env::var_os("YIWO_CLIENT_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|p| p.join(".yiwo-client")))
            .ok_or(Error::Invalid)?;
        let root = root.components().as_path().to_owned();
        if !root.is_absolute() {
            return Err(Error::Invalid);
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        match builder.create(&root) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => (),
        }
        check(&root, true)?;
        Ok(root)
    }

    pub fn open() -> Result<Self, Error> {
        let root = Self::private_root()?;
        let path = root.join("connections.lock");
        let lock = match create(&path) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                check(&path, false)?;
                File::options().write(true).open(path)?
            }
            result => result?,
        };
        for _ in 0..20 {
            match lock.try_lock() {
                Ok(()) => return Ok(Self { root, _lock: lock }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        lock.try_lock().map_err(std::io::Error::from)?;
        Ok(Self { root, _lock: lock })
    }

    pub fn read(&self) -> Result<Connections, Error> {
        let path = self.root.join("connections.json");
        match check(&path, false) {
            Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound => {
                return Ok(Connections::default());
            }
            other => other?,
        }
        let mut data = Vec::new();
        File::open(path)?
            .take(MAX_DIRECTORY as u64 + 1)
            .read_to_end(&mut data)?;
        if data.len() > MAX_DIRECTORY {
            return Err(Error::Invalid);
        }
        Connections::parse(&data)
    }

    pub fn write(&self, records: &Connections) -> Result<(), Error> {
        let data = serde_json::to_vec(records)?;
        if data.len() > MAX_DIRECTORY {
            return Err(Error::Invalid);
        }
        let tmp = self
            .root
            .join(format!("connections.{}.tmp", std::process::id()));
        let mut file = create(&tmp)?;
        let result = (|| {
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, self.root.join("connections.json"))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result.map_err(Into::into)
    }
}
