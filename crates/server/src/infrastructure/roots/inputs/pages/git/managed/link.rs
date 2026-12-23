//! Compare the service's exact registration. Never resolve a path from Git data.
use super::{Budget, Instant, Workspace, invalid, io, refs, valid_path};
use crate::domain::{
    authorization::WorkspaceId,
    workspace::{branch_name, valid_branch},
};

pub(super) fn pointers(
    location: &std::path::Path,
    root: &str,
    name: &str,
) -> io::Result<(String, String)> {
    let admin = location
        .join(root)
        .join(".git")
        .join(format!("worktrees/{name}"));
    let back = location.join(name).join(".git");
    let admin = admin.to_str().ok_or_else(invalid)?;
    let back = back.to_str().ok_or_else(invalid)?;
    if admin.chars().chain(back.chars()).any(char::is_control) {
        return Err(invalid());
    }
    Ok((format!("gitdir: {admin}\n"), format!("{back}\n")))
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Link {
    pub root: String,
    pub identity: String,
    pub repository: String,
    pub admin: String,
    pub branch: String,
}

impl Link {
    pub(in crate::infrastructure::roots::inputs::pages::git) fn directories(
        &self,
        tree: &Workspace,
    ) -> io::Result<(Workspace, Workspace)> {
        let parent = &tree.parent;
        let repo = format!("{}/.git", self.root);
        let admin = format!("{repo}/worktrees/{}", tree.root);
        if tree
            .root
            .strip_prefix("yiwo-")
            .and_then(WorkspaceId::decode)
            .is_none()
            || !valid_path(&admin)
            || !branch_name(&self.branch)
            || parent.identify(&self.root)? != self.identity
            || parent.identify(&repo)? != self.repository
            || parent.identify(&admin)? != self.admin
        {
            return Err(invalid());
        }
        let pinned = |root, id: &str| Workspace {
            parent: parent.clone(),
            root,
            identity: id.to_owned(),
            managed: None,
        };
        Ok((pinned(repo, &self.repository), pinned(admin, &self.admin)))
    }

    fn checkout(&self, tree: &Workspace, budget: Budget<'_>) -> io::Result<Workspace> {
        let (repo, admin) = self.directories(tree)?;
        let (forward, back) = pointers(&tree.parent.location, &self.root, &tree.root)?;
        for (ws, file, value) in [
            (tree, ".git", forward),
            (&admin, "gitdir", back),
            (&admin, "commondir", "../..\n".to_owned()),
            (&admin, "HEAD", format!("ref: refs/heads/{}\n", self.branch)),
        ] {
            if refs::small(ws, file, value.len() as u64, budget)? != value {
                return Err(invalid());
            }
        }
        admin.open_node("index", false)?;
        Ok(repo)
    }
}

impl Workspace {
    /// Verify just the registered layout for native launches. Never scan refs here.
    pub(crate) fn verify_checkout(&self) -> io::Result<()> {
        if let Some(link) = &self.managed {
            link.checkout(
                self,
                Budget {
                    start: Instant::now(),
                    cancelled: &|| false,
                },
            )?;
        }
        Ok(())
    }

    /// Recheck the registered layout and branch tip around file delivery.
    /// The caller still checks ordinary workspaces at its existing I/O boundary.
    pub(crate) fn verify_managed(&self) -> io::Result<()> {
        self.verify_registration(Budget {
            start: Instant::now(),
            cancelled: &|| false,
        })
    }

    pub(in crate::infrastructure::roots::inputs::pages) fn verify_registration(
        &self,
        budget: Budget<'_>,
    ) -> io::Result<()> {
        let Some(link) = &self.managed else {
            return Ok(());
        };
        let repo = link.checkout(self, budget)?;
        let oid = refs::read_tip(&repo, "", &link.branch, budget)?;
        if !valid_branch(&link.branch, &oid) {
            return Err(invalid());
        }
        Ok(())
    }
}
