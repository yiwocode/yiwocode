//! Unlike browsing, inventory must reject every unrepresentable entry.
//! Include empty directories, ignored files, modes and private Git metadata.
use super::{Budget, Workspace, invalid, io, valid_path};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read};

pub(super) fn entries(
    ws: &Workspace,
    path: &str,
    limit: usize,
    budget: Budget<'_>,
) -> io::Result<BTreeMap<String, bool>> {
    ws.checked(path, true, budget, |node, _| {
        let mut entries = BTreeMap::new();
        let mut add = |name: &str, directory: bool| -> io::Result<()> {
            budget.check()?;
            if !valid_path(name)
                || entries.len() >= limit
                || entries.insert(name.to_owned(), directory).is_some()
            {
                return Err(invalid());
            }
            Ok(())
        };
        #[cfg(unix)]
        {
            use rustix::fs::{Dir, FileType};
            for item in Dir::read_from(&node.file)? {
                let item = item?;
                let name = item.file_name().to_str().map_err(|_| invalid())?;
                match super::super::super::entry_type(node, name, item.file_type())? {
                    None => continue,
                    Some(FileType::Directory) => add(name, true)?,
                    Some(FileType::RegularFile) => add(name, false)?,
                    _ => return Err(invalid()),
                }
            }
        }
        #[cfg(windows)]
        {
            let _held = node;
            for item in std::fs::read_dir(ws.parent.location.join(&ws.root).join(path))? {
                let item = item?;
                let ty = item.file_type()?;
                if !ty.is_file() && !ty.is_dir() {
                    return Err(invalid());
                }
                add(item.file_name().to_str().ok_or_else(invalid)?, ty.is_dir())?;
            }
        }
        Ok(entries)
    })
}

struct Inventory<'a> {
    excluded: &'a [String],
    new_head: Option<&'a [u8]>,
    hash: Sha256,
    bytes: u64,
    remaining: usize,
    identities: bool,
}

impl Inventory<'_> {
    fn scan(&mut self, ws: &Workspace, path: &str, budget: Budget<'_>) -> io::Result<()> {
        ws.checked(path, true, budget, |node, _| {
            if self.identities {
                self.hash.update(node.identity.as_bytes());
                self.hash.update([0]);
            }
            let list = entries(ws, path, self.remaining, budget)?;
            self.remaining -= list.len();
            for (name, dir) in list {
                let child = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                if !dir && self.excluded.contains(&child) {
                    continue;
                }
                self.hash.update([u8::from(dir)]);
                self.hash.update(child.as_bytes());
                self.hash.update([0]);
                if dir {
                    self.scan(ws, &child, budget)?;
                } else {
                    ws.checked(&child, false, budget, |node, len| {
                        if self.identities {
                            self.hash.update(node.identity.as_bytes());
                            self.hash.update([0]);
                        }
                        // Predict only the HEAD installed by FileData::plain.
                        // Publication checks the original and resulting inventory.
                        if child == "HEAD"
                            && let Some(bytes) = self.new_head
                        {
                            let len = bytes.len() as u64;
                            self.bytes = self.bytes.checked_sub(len).ok_or_else(invalid)?;
                            #[cfg(unix)]
                            self.hash.update(0o100600u32.to_le_bytes());
                            self.hash.update(len.to_be_bytes());
                            self.hash.update(bytes);
                            return Ok(());
                        }
                        self.bytes = self.bytes.checked_sub(len).ok_or_else(invalid)?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            self.hash
                                .update(node.file.metadata()?.permissions().mode().to_le_bytes());
                        }
                        self.hash.update(len.to_be_bytes());
                        let mut file = (&node.file).take(len + 1);
                        let mut buf = vec![0; 65536];
                        let mut count = 0;
                        loop {
                            budget.check()?;
                            let n = file.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            self.hash.update(&buf[..n]);
                            count += n as u64;
                        }
                        if count != len {
                            return Err(invalid());
                        }
                        Ok(())
                    })?;
                }
            }
            Ok(())
        })
    }
}

pub(super) fn measure(
    tree: &Workspace,
    admin: &Workspace,
    budget: Budget<'_>,
) -> io::Result<[u8; 32]> {
    registration(tree, admin, budget, &[], None)
}

pub(super) fn registration(
    tree: &Workspace,
    admin: &Workspace,
    budget: Budget<'_>,
    locks: &[String],
    new_head: Option<&[u8]>,
) -> io::Result<[u8; 32]> {
    let mut inv = Inventory {
        new_head: None,
        hash: Sha256::new(),
        bytes: 64 * 1024 * 1024,
        remaining: 16384,
        identities: false,
        excluded: &[],
    };
    inv.scan(tree, "", budget)?;
    inv.hash.update([2]);
    inv.excluded = locks;
    inv.remaining += locks.len();
    inv.new_head = new_head;
    inv.scan(admin, "", budget)?;
    Ok(inv.hash.finalize().into())
}

pub(in crate::infrastructure::roots::inputs::pages::git) fn witness(
    ws: &Workspace,
    budget: Budget<'_>,
) -> io::Result<[u8; 32]> {
    locked(ws, budget, &[])
}

pub(in crate::infrastructure::roots::inputs::pages::git) fn locked(
    ws: &Workspace,
    budget: Budget<'_>,
    excluded: &[String],
) -> io::Result<[u8; 32]> {
    let locks;
    let mut inv = Inventory {
        hash: Sha256::new(),
        remaining: 16384 + excluded.len(),
        excluded,
        bytes: 64 * 1024 * 1024,
        identities: true,
        new_head: None,
    };
    if let Some(link) = &ws.managed {
        ws.verify_registration(budget)?;
        inv.excluded = &[];
        inv.scan(ws, "", budget)?;
        inv.hash.update([2]);
        let (common, _) = link.directories(ws)?;
        locks = excluded
            .iter()
            .map(|path| super::super::layout::common_lock(ws, path))
            .collect::<io::Result<Vec<_>>>()?;
        inv.excluded = &locks;
        inv.scan(&common, "", budget)?;
        ws.verify_registration(budget)?;
    } else {
        inv.scan(ws, "", budget)?;
    }
    Ok(inv.hash.finalize().into())
}
