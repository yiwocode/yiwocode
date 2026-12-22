//! Git locks coordinate cooperating writers only. Preserve displaced files
//! privately and never undo a partial write over an independent writer.
mod files;
use super::{Budget, Snapshot, Workspace, invalid, io, managed::manifest, valid_path};
use crate::{application::login::git::Observation, infrastructure::roots::Parent};
use files::{Move, transfer};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    time::Instant,
};

pub(super) struct FileData {
    pub bytes: Vec<u8>,
    pub executable: bool,
}

type Fingerprint = ([u8; 32], bool);

impl FileData {
    pub fn plain(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            executable: false,
        }
    }
    pub fn digest(&self) -> Fingerprint {
        (
            Sha256::digest(&self.bytes).into(),
            cfg!(unix) && self.executable,
        )
    }
    fn save(&self, path: &Path) -> io::Result<()> {
        let mut f = fs::File::create_new(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(if self.executable {
                0o700
            } else {
                0o600
            }))?;
        }
        f.write_all(&self.bytes)?;
        f.sync_all()
    }
}

pub(super) fn fingerprint(file: &fs::File) -> io::Result<Fingerprint> {
    let mut hash = Sha256::new();
    let mut input = file.take(64 * 1024 * 1024 + 1);
    let mut buf = vec![0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if input.limit() == 0 {
        return Err(invalid());
    }
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        file.metadata()?.permissions().mode() & 0o100 != 0
    };
    #[cfg(windows)]
    let executable = false;
    Ok((hash.finalize().into(), executable))
}

pub(super) struct Edit {
    path: String,
    pub before: Option<Fingerprint>,
    pub after: Option<FileData>,
}

impl Edit {
    pub fn create(path: String, after: FileData) -> io::Result<Self> {
        if !valid_path(&path) {
            return Err(invalid());
        }
        Ok(Self {
            path,
            before: None,
            after: Some(after),
        })
    }
    pub fn check(&self, ws: &Workspace, budget: Budget<'_>) -> io::Result<()> {
        verify(ws, &self.path, self.before, budget)
    }
    pub fn new(copy: &Snapshot, path: &str, after: Option<FileData>) -> io::Result<Self> {
        if !valid_path(path) {
            return Err(invalid());
        }
        let before = match fs::File::open(copy.root.join(path)) {
            Ok(file) => Some(fingerprint(&file)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            path: path.to_owned(),
            before,
            after,
        })
    }
}

fn verify(
    ws: &Workspace,
    path: &str,
    expected: Option<Fingerprint>,
    budget: Budget<'_>,
) -> io::Result<()> {
    let actual = match ws.checked(path, false, budget, |node, _| fingerprint(&node.file)) {
        Ok(value) => Some(value),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if actual != expected {
        return Err(invalid());
    }
    Ok(())
}

type Check<'a> = dyn Fn(&Workspace, Budget<'_>, bool) -> io::Result<()> + 'a;

pub(super) struct Transaction {
    ws: Workspace,
    inventory: [u8; 32],
    edits: Vec<Edit>,
    locks: Vec<String>,
}

impl Transaction {
    pub fn new(ws: &Workspace, obs: &Observation, edits: Vec<Edit>) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if ws.parent.directory.metadata()?.dev() != fs::metadata(&ws.parent.scratch)?.dev() {
                return Err(invalid());
            }
        }
        #[cfg(windows)]
        if ws.parent.location.components().next() != ws.parent.scratch.components().next() {
            return Err(invalid());
        }
        let ws = Workspace {
            parent: ws.parent.clone(),
            root: ws.root.clone(),
            identity: ws.identity.clone(),
        };
        let mut tx = Self {
            ws,
            inventory: obs.inventory,
            edits,
            locks: Vec::new(),
        };
        for name in [".git/HEAD", ".git/index", ".git/packed-refs"] {
            tx.lock(name)?;
        }
        if let Some(active) = &obs.branch {
            if !crate::domain::workspace::branch_name(active) {
                return Err(invalid());
            }
            tx.lock(&format!(".git/refs/heads/{active}"))?;
        }
        Ok(tx)
    }

    pub fn lock(&mut self, name: &str) -> io::Result<()> {
        let mut base = name;
        // For a missing namespace guard its first absent component.
        loop {
            let (parent, _) = files::split(base);
            if parent.is_empty() {
                break;
            }
            match self.ws.open_node(parent, true) {
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => base = parent,
                Err(e) => return Err(e),
            }
        }
        let path = format!("{base}.lock");
        if !valid_path(&path) {
            return Err(invalid());
        }
        match self.ws.open_node(&path, false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(invalid()),
        }
        if !self.locks.contains(&path) {
            self.locks.push(path);
        }
        Ok(())
    }

    pub fn publish(
        self,
        attempt: &[u8],
        allowed: &dyn Fn() -> bool,
        check: &Check<'_>,
    ) -> io::Result<bool> {
        let ws = &self.ws;
        let budget = Budget {
            start: Instant::now(),
            cancelled: &|| false,
        };
        let area = ws.parent.scratch.join(format!(
            "git-write-{}",
            data_encoding::HEXLOWER.encode(attempt)
        ));
        if crate::infrastructure::data::create_directory(&area).is_err() {
            return Ok(false);
        }
        let parent = Parent::pin(ws.parent.scratch.clone(), ws.parent.scratch.clone())?;
        let root = area
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(invalid)?
            .to_owned();
        let private = Workspace {
            identity: parent.identify(&root)?,
            root,
            parent,
        };
        let mut held = 0;
        let token = FileData::plain(attempt.to_vec());
        let ready = (|| -> io::Result<()> {
            if fs4::available_space(&area)? < 160 * 1024 * 1024 {
                return Err(invalid());
            }
            for (i, edit) in self.edits.iter().enumerate() {
                budget.check()?;
                if let Some(data) = &edit.after {
                    data.save(&area.join(i.to_string()))?;
                }
            }
            for (i, path) in self.locks.iter().enumerate() {
                let item = format!("lock-{i}");
                token.save(&area.join(&item))?;
                // Count at the native install, before a fallible private
                // unlink or parent identity check. Always attempt cleanup.
                transfer(ws, path, &area, &item, Move::Install(&mut || held += 1))?;
            }
            if Parent::pin(ws.parent.location.clone(), ws.parent.scratch.clone())?.identity
                != ws.parent.identity
                || manifest::locked(ws, budget, &self.locks)? != self.inventory
            {
                return Err(invalid());
            }
            for path in &self.locks {
                verify(ws, path, Some(token.digest()), budget)?;
            }
            for edit in &self.edits {
                verify(ws, &edit.path, edit.before, budget)?;
            }
            Ok(())
        })();
        #[cfg(test)]
        if let Err(error) = &ready {
            eprintln!(
                "Git fixture preparation failed with {:?} and OS code {:?} after {held} locks",
                error.kind(),
                error.raw_os_error()
            );
        }
        let result = if ready.is_ok() && allowed() && check(ws, budget, false).is_ok() {
            self.apply(&area, &private, budget, check)
                .and_then(|()| check(ws, budget, true))
                .map(|()| true)
        } else {
            Ok(false)
        };
        let mut cleanup = Ok(());
        for (i, path) in self.locks[..held].iter().enumerate().rev() {
            let item = format!("released-{i}");
            let release = (|| {
                let budget = Budget {
                    start: Instant::now(),
                    cancelled: &|| false,
                };
                verify(ws, path, Some(token.digest()), budget)?;
                transfer(ws, path, &area, &item, Move::Withdraw)?;
                verify(&private, &item, Some(token.digest()), budget)?;
                fs::remove_file(area.join(item))
            })();
            if release.is_err() {
                cleanup = release;
            }
        }
        if cleanup.is_err() {
            // Never record a definite failure with an unaccounted lock.
            // Prefer the original installation error when both failed.
            ready?;
            cleanup?;
        }
        if matches!(result, Ok(false)) {
            for i in 0..self.edits.len() {
                let _ = fs::remove_file(area.join(i.to_string()));
            }
        }
        let _ = fs::remove_dir(area);
        result
    }

    fn apply(
        &self,
        area: &Path,
        private: &Workspace,
        budget: Budget<'_>,
        check: &Check<'_>,
    ) -> io::Result<()> {
        for (i, edit) in self.edits.iter().enumerate() {
            let item = i.to_string();
            let path = &edit.path;
            let op = match (edit.before.is_some(), edit.after.is_some()) {
                (true, true) => Move::Replace,
                (true, false) => Move::Withdraw,
                (false, true) => Move::Install(&mut || {}),
                _ => return Err(invalid()),
            };
            if i != 0
                && (matches!(path.as_str(), ".git/HEAD" | ".git/index")
                    || path.starts_with(".git/refs/heads/"))
            {
                // Recheck installed objects before advancing the reference
                // or index. A foreign edit leaves an uncertain result.
                for object in self.edits[..i]
                    .iter()
                    .filter(|edit| edit.path.starts_with(".git/objects/"))
                {
                    verify(
                        &self.ws,
                        &object.path,
                        object.after.as_ref().map(FileData::digest),
                        budget,
                    )?;
                }
                check(&self.ws, budget, false)?;
            }
            edit.check(&self.ws, budget)?;
            files::ensure(&self.ws, files::split(path).0)?;
            transfer(&self.ws, path, area, &item, op)?;
            if edit.before.is_some() {
                verify(private, &item, edit.before, budget)?;
            }
        }
        for edit in &self.edits {
            verify(
                &self.ws,
                &edit.path,
                edit.after.as_ref().map(FileData::digest),
                budget,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn unverified_lock_cleanup_preserves_foreign_lock_and_unknown_outcome() {
    let (fixture, ws) = crate::infrastructure::roots::inputs::tests::setup("git-cleanup");
    let budget = Budget {
        start: Instant::now(),
        cancelled: &|| false,
    };
    let tx = Transaction {
        inventory: manifest::witness(&ws, budget).unwrap(),
        ws,
        edits: Vec::new(),
        locks: vec!["sub/HEAD.lock".to_owned()],
    };
    let lock = fixture.0.join("allowed/project/sub/HEAD.lock");
    #[cfg(windows)]
    {
        // Confirm native hard links and free-space checks on this same test volume
        // before exercising the transaction with its directory guards.
        let scratch = &tx.ws.parent.scratch;
        assert!(fs4::available_space(scratch).unwrap() >= 160 * 1024 * 1024);
        let source = scratch.join("probe");
        fs::write(&source, b"probe").unwrap();
        fs::hard_link(&source, &lock).unwrap();
        fs::remove_file(&lock).unwrap();
        fs::remove_file(&source).unwrap();
    }
    let changed = std::cell::Cell::new(false);
    let result = tx.publish(
        &[1; 16],
        &|| {
            changed.set(true);
            fs::write(&lock, b"external").unwrap();
            false
        },
        &|_, _, _| Ok(()),
    );
    assert!(
        changed.get(),
        "Expected the lock to be installed and verified"
    );
    assert!(result.is_err());
    assert_eq!(fs::read(lock).unwrap(), b"external");
}
