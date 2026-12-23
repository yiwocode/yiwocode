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

#[derive(Clone, Copy)]
enum Source {
    Workspace,
    Common,
}

impl Snapshot {
    pub(super) fn new(workspace: &Workspace, budget: Budget<'_>) -> io::Result<Self> {
        budget.check()?;
        if !valid_path(&workspace.root) {
            return Err(invalid());
        }
        if workspace.managed.is_none()
            && let Err(error) = workspace.open_node(".git", true)
        {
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
        crate::infrastructure::data::create_directory(&root)?;
        let mut copy = Self {
            root,
            entries: 0,
            remaining: 64 * 1024 * 1024,
        };
        copy.directory(workspace, "", Source::Workspace, budget)?;
        if let Some(link) = &workspace.managed {
            let (repository, admin) = link.directories(workspace)?;
            fs::create_dir(copy.root.join(".git"))?;
            copy.directory(&repository, "", Source::Common, budget)?;
            for name in ["HEAD", "index"] {
                copy.entry()?;
                copy.file(&admin, name, &format!(".git/{name}"), budget)?;
            }
            let head = copy.root.join(".git/HEAD");
            let expected = format!("ref: refs/heads/{}\n", link.branch);
            if fs::metadata(&head)?.len() != expected.len() as u64
                || fs::read(head)? != expected.as_bytes()
            {
                return Err(invalid());
            }
        }
        if !copy.root.join(".git/HEAD").is_file()
            || !copy.root.join(".git/objects").is_dir()
            || !copy.root.join(".git/refs").is_dir()
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(copy)
    }

    fn entry(&mut self) -> io::Result<()> {
        self.entries += 1;
        if self.entries > 16384 {
            return Err(invalid());
        }
        Ok(())
    }

    fn file(
        &mut self,
        ws: &Workspace,
        path: &str,
        target: &str,
        budget: Budget<'_>,
    ) -> io::Result<()> {
        ws.checked(path, false, budget, |file, len| {
            if len > self.remaining {
                return Err(invalid());
            }
            self.remaining -= len;
            let mut output = fs::File::create_new(self.root.join(target))?;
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

    fn directory(
        &mut self,
        ws: &Workspace,
        relative: &str,
        source: Source,
        budget: Budget<'_>,
    ) -> io::Result<()> {
        ws.checked(relative, true, budget, |node, _| {
            let mut visit = |name: &str, dir: Option<bool>| -> io::Result<()> {
                budget.check()?;
                self.entry()?;
                let path = if relative.is_empty() {
                    name.to_owned()
                } else {
                    format!("{relative}/{name}")
                };
                // Never copy the .git pointer or the main checkout's HEAD or index.
                let target = match source {
                    Source::Workspace if ws.managed.is_some() && path == ".git" => {
                        return if dir == Some(false) {
                            Ok(())
                        } else {
                            Err(invalid())
                        };
                    }
                    Source::Workspace => path.as_str(),
                    Source::Common if matches!(path.as_str(), "HEAD" | "index") => return Ok(()),
                    Source::Common => &format!(".git/{path}"),
                };
                if !include(target) {
                    return Ok(());
                }
                if !valid_path(target) || name.eq_ignore_ascii_case(".git") && target != ".git" {
                    return Err(invalid());
                }
                if dir.ok_or_else(invalid)? {
                    fs::create_dir(self.root.join(target))?;
                    self.directory(ws, &path, source, budget)
                } else {
                    self.file(ws, &path, target, budget)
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
