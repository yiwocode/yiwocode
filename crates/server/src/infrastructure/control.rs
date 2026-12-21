//! Host-only rendezvous in a trusted private root. A stop request names
//! one listener lifetime. No PID, network control path or reusable token.
use super::data::{self, DirectoryError};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{0}")]
    Directory(#[from] DirectoryError),
    #[error("service: cannot inspect local control state")]
    Control(#[from] io::Error),
    #[error("service: no ready listener")]
    NotReady,
}

fn request(root: &Path, id: &[u8]) -> PathBuf {
    root.join(format!("stop-{}", data_encoding::HEXLOWER.encode(id)))
}

fn private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !data::redirected(&meta) => Ok(true),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

const MAGIC: &[u8; 8] = b"YIWOSVC1";

fn read(file: &mut File) -> io::Result<[u8; 18]> {
    let mut state = [0; 18];
    let mut tag = [0; 8];
    file.read_exact(&mut state)?;
    file.read_exact(&mut tag)?;
    if &tag != MAGIC || file.metadata()?.len() != 26 || state[16] > 1 || state[17] > 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(state)
}

pub(crate) struct Ready {
    _guard: File,
    marker: PathBuf,
    stop: PathBuf,
}

impl Ready {
    /// The caller holds server.lock until after listener and database shutdown.
    pub(crate) fn publish(root: &Path, initialized: bool, tls: bool) -> io::Result<Self> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(io::Error::other)?;
        let marker = root.join("server.ready");
        if regular(&marker)? {
            // Replace a crash remnant. Never truncate an existing inode.
            read(&mut File::open(&marker)?)?;
            fs::remove_file(&marker)?;
        }
        let temporary = root.join(format!("ready-{}", data_encoding::HEXLOWER.encode(&id)));
        let mut file = private(&temporary)?;
        file.write_all(&id)?;
        file.write_all(&[initialized.into(), tls.into()])?;
        file.write_all(MAGIC)?;
        file.try_lock_shared().map_err(io::Error::from)?;
        fs::rename(temporary, &marker)?;
        Ok(Self {
            _guard: file,
            marker,
            stop: request(root, &id),
        })
    }

    pub(crate) async fn stopping(self) {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if matches!(regular(&self.stop), Ok(true)) {
                return;
            }
        }
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        // Cleanup is best effort. Neither file alone proves a live service.
        let _ = fs::remove_file(&self.marker);
        let _ = fs::remove_file(&self.stop);
    }
}

fn current(root: &Path) -> Result<Option<[u8; 18]>, Error> {
    let path = root.join("server.ready");
    if !regular(&path)? {
        return Ok(None);
    }
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    match file.try_lock() {
        Ok(()) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e.into()),
        Err(TryLockError::WouldBlock) => {}
    }
    Ok(Some(read(&mut file)?))
}

pub(crate) enum State {
    Stopped,
    Busy,
    Ready { initialized: bool, tls: bool },
    StopRequested,
}

pub(crate) fn inspect(root: &Path, stop: bool) -> Result<State, Error> {
    data::verify_owner(root)?;
    let state = if !regular(&root.join("server.lock"))? {
        State::Stopped
    } else {
        match data::lock(root) {
            Ok(_) => State::Stopped,
            Err(DirectoryError::Locked) => match current(root)? {
                Some(info) if stop => {
                    private(&request(root, &info[..16]))?;
                    State::StopRequested
                }
                Some(info) => State::Ready {
                    initialized: info[16] == 1,
                    tls: info[17] == 1,
                },
                None => State::Busy,
            },
            Err(e) => return Err(e.into()),
        }
    };
    if stop && !matches!(state, State::StopRequested) {
        return Err(Error::NotReady);
    }
    Ok(state)
}
