//! Publish through open directories without replacing an existing entry.
//! Retirement detaches both directories into private recovery storage. Never
//! recursively delete a directory which an independent writer may have opened.
use super::{Budget, Parent, Workspace, invalid, io};
use crate::infrastructure::roots::inputs::Node;
use std::{fs, path::Path};

fn ensure_registry(ws: &Workspace, repo: &Node) -> io::Result<()> {
    #[cfg(unix)]
    let result = {
        use rustix::fs::{Mode, mkdirat};
        let _ = ws;
        mkdirat(&repo.file, "worktrees", Mode::RWXU).map_err(io::Error::from)
    };
    #[cfg(windows)]
    let result = {
        let _held = repo;
        fs::create_dir(ws.parent.location.join(&ws.root).join(".git/worktrees"))
    };
    match result {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn relocate(
    private: &Path,
    #[cfg(unix)] public: &fs::File,
    #[cfg(windows)] public: &Path,
    name: &str,
    remove: bool,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use rustix::fs::{RenameFlags, renameat_with};
        let dir = fs::File::open(private)?;
        let (src, dst) = if remove {
            (public, &dir)
        } else {
            (&dir, public)
        };
        renameat_with(src, name, dst, name, RenameFlags::NOREPLACE)?;
    }
    #[cfg(windows)]
    {
        let (src, dst) = if remove {
            (public, private)
        } else {
            (private, public)
        };
        // On Windows renaming a directory onto an existing directory fails.
        fs::rename(src.join(name), dst.join(name))?;
    }
    Ok(())
}

fn quarantine(data: &Path, name: &str) -> io::Result<std::path::PathBuf> {
    let path = data.join(format!("retired-{name}"));
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(&path)?;
    fs::create_dir(path.join("worktrees"))?;
    Ok(path)
}

impl super::Prepared {
    pub(crate) fn publish(&self, cancelled: &dyn Fn() -> bool) -> io::Result<()> {
        let budget = Budget {
            start: self.start,
            cancelled,
        };
        let ws = &self.source;
        let name = &self.name;
        let remove = self.stage.is_none();
        let repo = ws.open_node(".git", true)?;
        if repo.identity != self.proof.repository {
            return Err(invalid());
        }
        let private = match &self.stage {
            Some(copy) => copy.root.join(".git"),
            None => ws.parent.scratch.join(format!("retired-{name}")),
        };
        // Recheck the complete inventory after committing the audit intent.
        if remove {
            let (tree, admin) = super::live(ws, name)?;
            self.proof.verify(&tree, &admin, budget)?;
        }
        super::refs::check(
            ws,
            &self.branch,
            &self.oid,
            remove.then_some(name.as_str()),
            budget,
        )?;
        let parent = Parent::pin(ws.parent.location.clone(), ws.parent.scratch.clone())?;
        if parent.identity != ws.parent.identity {
            return Err(invalid());
        }
        budget.check()?;
        if remove {
            quarantine(&ws.parent.scratch, name)?;
        } else {
            ensure_registry(ws, &repo)?;
        }
        let registry = ws.open_node(".git/worktrees", true)?;
        if ws.open_node(".git", true)?.identity != repo.identity {
            return Err(invalid());
        }
        #[cfg(unix)]
        let (root, records) = (&ws.parent.directory, &registry.file);
        #[cfg(windows)]
        let paths = (
            ws.parent.location.clone(),
            ws.parent.location.join(&ws.root).join(".git/worktrees"),
        );
        #[cfg(windows)]
        let (root, records) = {
            let _held = &registry;
            (paths.0.as_path(), paths.1.as_path())
        };
        if remove {
            let (tree, admin) = super::live(ws, name)?;
            if tree.identity != self.proof.tree || admin.identity != self.proof.admin {
                return Err(invalid());
            }
        }
        budget.check()?;
        relocate(&private, root, name, remove)?;
        // A lost race never justifies deleting or overwriting an unknown tree.
        let arrived = if remove {
            super::private(&private, name)?
        } else {
            super::live_tree(ws, name)?
        };
        if arrived.identity != self.proof.tree {
            return Err(invalid());
        }
        relocate(&private.join("worktrees"), records, name, remove)?;
        let (tree, admin) = if remove {
            (
                arrived,
                super::private(&private, &format!("worktrees/{name}"))?,
            )
        } else {
            super::live(ws, name)?
        };
        self.proof.verify(&tree, &admin, budget)?;
        super::refs::check(
            ws,
            &self.branch,
            &self.oid,
            (!remove).then_some(name.as_str()),
            budget,
        )
    }
}
