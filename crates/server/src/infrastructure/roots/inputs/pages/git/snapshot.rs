//! Bounded copy from pinned handles. Never give Git access to the original
//! index, repository configuration, hooks, alternates or linked worktrees.
use super::{Budget, Workspace, invalid, io, valid_path};
use std::{fs, io::Read, path::PathBuf};

pub(super) struct Snapshot {
    pub root: PathBuf,
    entries: usize,
    remaining: u64,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn include(path: &str) -> bool {
    if path == ".git" {
        return true;
    }
    let Some(name) = path.strip_prefix(".git/") else {
        return true;
    };
    matches!(
        name,
        "index"
            | "HEAD"
            | "packed-refs"
            | "refs"
            | "refs/heads"
            | "info"
            | "info/exclude"
            | "info/attributes"
            | "objects"
            | "objects/pack"
    ) || name.starts_with("refs/heads/")
        || name.strip_prefix("objects/").is_some_and(|rest| {
            let first = rest.split('/').next().unwrap_or_default();
            first == "pack" || first.len() == 2 && first.bytes().all(|c| c.is_ascii_hexdigit())
        })
}

impl Snapshot {
    pub(super) fn new(workspace: &Workspace, budget: Budget<'_>) -> io::Result<Self> {
        budget.check()?;
        if !valid_path(&workspace.root) {
            return Err(invalid());
        }
        if let Err(error) = workspace.open_node(".git", true) {
            return match error.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
                    Err(io::ErrorKind::Unsupported.into())
                }
                _ => Err(error),
            };
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let nonce = u128::from_le_bytes(bytes);
        let root = workspace
            .parent
            .scratch
            .join(format!("git-read-{nonce:032x}"));
        let mut dir = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&root)?;
        let mut copy = Self {
            root,
            entries: 0,
            remaining: 64 * 1024 * 1024,
        };
        copy.directory(workspace, "", budget)?;
        if !copy.root.join(".git/HEAD").is_file()
            || !copy.root.join(".git/objects").is_dir()
            || !copy.root.join(".git/refs").is_dir()
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(copy)
    }

    fn directory(&mut self, ws: &Workspace, relative: &str, budget: Budget<'_>) -> io::Result<()> {
        ws.checked(relative, true, budget, |node, _| {
            let mut visit = |name: &str, dir: Option<bool>| -> io::Result<()> {
                budget.check()?;
                self.entries += 1;
                if self.entries > 16384 {
                    return Err(invalid());
                }
                let path = if relative.is_empty() {
                    name.to_owned()
                } else {
                    format!("{relative}/{name}")
                };
                if !include(&path) {
                    return Ok(());
                }
                if !valid_path(&path) || name.eq_ignore_ascii_case(".git") && path != ".git" {
                    return Err(invalid());
                }
                let destination = self.root.join(&path);
                if dir.ok_or_else(invalid)? {
                    fs::create_dir(destination)?;
                    self.directory(ws, &path, budget)
                } else {
                    ws.checked(&path, false, budget, |file, len| {
                        if len > self.remaining {
                            return Err(invalid());
                        }
                        self.remaining -= len;
                        let mut output = fs::File::create_new(&destination)?;
                        let mut source = (&file.file).take(len + 1);
                        if io::copy(&mut source, &mut output)? != len {
                            return Err(invalid());
                        }
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            if file.file.metadata()?.permissions().mode() & 0o100 != 0 {
                                output.set_permissions(fs::Permissions::from_mode(0o700))?;
                            }
                        }
                        Ok(())
                    })
                }
            };
            #[cfg(unix)]
            {
                use rustix::fs::{Dir, FileType};
                for item in Dir::read_from(&node.file)? {
                    let item = item?;
                    let name = item.file_name().to_str().map_err(|_| invalid())?;
                    match super::super::entry_type(node, name, item.file_type())? {
                        None => continue,
                        Some(FileType::Directory) => visit(name, Some(true))?,
                        Some(FileType::RegularFile) => visit(name, Some(false))?,
                        _ => visit(name, None)?,
                    }
                }
            }
            #[cfg(windows)]
            {
                let _held = node;
                for item in fs::read_dir(ws.parent.directory.join(&ws.root).join(relative))? {
                    let item = item?;
                    let ty = item.file_type()?;
                    visit(
                        item.file_name().to_str().ok_or_else(invalid)?,
                        (ty.is_dir() || ty.is_file()).then_some(ty.is_dir()),
                    )?;
                }
            }
            Ok(())
        })
    }
}
