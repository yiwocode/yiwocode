//! Rename a clean new branch only. Install the destination before retiring
//! the old ref. Preserve displaced files on any partial publication.
use super::super::{
    preview,
    publish::{Edit, FileData, Transaction},
};
use super::{Budget, Prepared, Snapshot, Workspace, invalid, io, live, manifest, refs};

pub(super) struct Rename {
    tx: Transaction,
    destination: String,
    digest: [u8; 32],
}

fn head(branch: &str) -> FileData {
    FileData::plain(format!("ref: refs/heads/{branch}\n").into_bytes())
}

fn absent(ws: &Workspace, path: &str) -> io::Result<()> {
    match ws.open_node(path, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(invalid()),
    }
}

// An existing reflog, packed source or branch-specific configuration would
// require another migration. Never leave it behind under a reusable name.
fn plain_refs(ws: &Workspace, old: &str, new: &str, budget: Budget<'_>) -> io::Result<()> {
    for branch in [old, new] {
        absent(ws, &format!(".git/logs/refs/heads/{branch}"))?;
    }
    match refs::small(ws, ".git/packed-refs", 1 << 20, budget) {
        Ok(text) => {
            let reference = format!("refs/heads/{old}");
            if text
                .lines()
                .filter_map(|line| line.split_once(' '))
                .any(|(_, name)| name.eq_ignore_ascii_case(&reference))
            {
                return Err(invalid());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let config = refs::small(ws, ".git/config", 1 << 20, budget)?;
    for header in config
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix('['))
    {
        let section = header.trim_start().to_ascii_lowercase();
        if section.starts_with("include")
            || section.starts_with("branch")
                && (section.contains('\\')
                    || [old, new].iter().any(|branch| {
                        let name = branch.to_ascii_lowercase();
                        section.contains(&format!("\"{name}\""))
                            || section.starts_with(&format!("branch.{name}]"))
                    }))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

impl Prepared {
    pub(crate) fn with_destination(
        mut self,
        destination: Option<String>,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Self> {
        let Some(new) = destination else {
            return Ok(self);
        };
        if self.stage.is_some() || !crate::domain::workspace::branch_name(&new) {
            return Err(invalid());
        }
        let budget = Budget {
            start: self.start,
            cancelled,
        };
        let ws = &self.source;
        let old = &self.branch;
        let witness = manifest::witness(ws, budget)?;
        let copy = Snapshot::new(ws, budget)?;
        preview::vacant_branch(&copy, &new, budget)?;
        refs::vacant(ws, &new, None, budget)?;
        plain_refs(ws, old, &new, budget)?;
        let from = format!(".git/refs/heads/{old}");
        let to = format!(".git/refs/heads/{new}");
        let admin_path = format!(".git/worktrees/{}", self.name);
        let pointer = format!("{admin_path}/HEAD");
        let contents = FileData::plain(format!("{}\n", self.oid).into_bytes());
        let remove = Edit {
            path: from.clone(),
            before: Some(contents.digest()),
            after: None,
        };
        let install = Edit::create(to.clone(), contents)?;
        let update = Edit {
            path: pointer.clone(),
            before: Some(head(old).digest()),
            after: Some(head(&new)),
        };
        let edits = vec![install, remove, update];
        for edit in &edits {
            edit.check(ws, budget)?;
        }
        let mut tx = Transaction::guarded(ws, witness, edits)?;
        for path in [
            &from,
            &to,
            &pointer,
            &format!("{admin_path}/index"),
            ".git/config",
        ] {
            tx.lock(path)?;
        }
        let (tree, admin) = live(ws, &self.name)?;
        self.proof.verify(&tree, &admin, budget)?;
        let digest = manifest::registration(&tree, &admin, budget, &[], Some(&head(&new).bytes))?;
        self.proof.verify(&tree, &admin, budget)?;
        if manifest::witness(ws, budget)? != witness {
            return Err(invalid());
        }
        self.rename = Some(Rename {
            tx,
            destination: new,
            digest,
        });
        Ok(self)
    }

    pub(crate) fn final_digest(&self) -> &[u8; 32] {
        self.rename
            .as_ref()
            .map_or(&self.proof.digest, |rename| &rename.digest)
    }

    pub(crate) fn apply(
        mut self,
        attempt: &[u8],
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<bool> {
        let Some(rename) = self.rename.take() else {
            return self.publish(cancelled).map(|()| true);
        };
        let locks = ["HEAD.lock".to_owned(), "index.lock".to_owned()];
        let ok = rename.tx.publish_since(
            self.start,
            attempt,
            &|| !cancelled(),
            &|ws, budget, done| {
                let (active, free, digest) = if done {
                    (&rename.destination, &self.branch, rename.digest)
                } else {
                    (&self.branch, &rename.destination, self.proof.digest)
                };
                let (tree, admin) = live(ws, &self.name)?;
                if ws.open_node(".git", true)?.identity != self.proof.repository
                    || tree.identity != self.proof.tree
                    || admin.identity != self.proof.admin
                    || manifest::registration(&tree, &admin, budget, &locks, None)? != digest
                {
                    return Err(invalid());
                }
                refs::renaming(ws, active, free, &self.name, budget)?;
                if done {
                    refs::tip(ws, active, &self.oid, budget)?;
                }
                Ok(())
            },
        )?;
        if !ok {
            return Ok(false);
        }
        let budget = Budget {
            start: self.start,
            cancelled,
        };
        refs::check(
            &self.source,
            &rename.destination,
            &self.oid,
            Some(&self.name),
            budget,
        )?;
        let (tree, admin) = live(&self.source, &self.name)?;
        self.proof.digest = rename.digest;
        self.proof.verify(&tree, &admin, budget)?;
        Ok(true)
    }
}
