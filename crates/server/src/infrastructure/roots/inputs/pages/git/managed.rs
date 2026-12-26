//! Materialize only a bounded regular-file tree in an isolated repository.
//! The source worktree, index, config and hooks never participate in checkout.
mod link;
pub(crate) use link::Link;
pub(super) mod manifest;
mod publish;
pub(super) mod refs;
mod rename;

use super::{Budget, Snapshot, Workspace, invalid, io, process, valid_path};
use crate::infrastructure::roots::Parent;
use std::{fs, path::Path, time::Instant};

#[derive(PartialEq, Eq)]
pub(crate) struct Proof {
    pub repository: String,
    pub tree: String,
    pub admin: String,
    pub digest: [u8; 32],
}

impl Proof {
    fn verify(&self, tree: &Workspace, admin: &Workspace, budget: Budget<'_>) -> io::Result<()> {
        if tree.identity != self.tree
            || admin.identity != self.admin
            || manifest::measure(tree, admin, budget)? != self.digest
        {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(crate) struct Prepared {
    source: Workspace,
    name: String,
    branch: String,
    oid: String,
    start: Instant,
    stage: Option<Snapshot>,
    rename: Option<rename::Rename>,
    pub proof: Proof,
}

fn private(base: &Path, path: &str) -> io::Result<Workspace> {
    let parent = Parent::pin(base.to_owned(), base.to_owned())?;
    Ok(Workspace {
        managed: None,
        identity: parent.identify(path)?,
        root: path.to_owned(),
        parent,
    })
}

fn live_tree(ws: &Workspace, name: &str) -> io::Result<Workspace> {
    Ok(Workspace {
        managed: None,
        identity: ws.parent.identify(name)?,
        root: name.to_owned(),
        parent: ws.parent.clone(),
    })
}

fn live(ws: &Workspace, name: &str) -> io::Result<(Workspace, Workspace)> {
    let tree = live_tree(ws, name)?;
    let admin = live_tree(ws, &format!("{}/.git/worktrees/{name}", ws.root))?;
    Ok((tree, admin))
}

fn checkout(
    ws: &Workspace,
    name: &str,
    branch: &str,
    oid: &str,
    budget: Budget<'_>,
) -> io::Result<(Snapshot, Workspace, Workspace)> {
    if fs4::available_space(&ws.parent.scratch)? < 160 * 1024 * 1024 {
        return Err(invalid());
    }
    match ws.parent.identify(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        _ => return Err(invalid()),
    }
    let copy = Snapshot::new(ws, budget)?;
    let run = |args: &[&str]| process::run(&copy.root, args, false, budget);
    let tip = run(&[
        "rev-parse",
        "--verify",
        &format!("refs/heads/{branch}^{{commit}}"),
    ])?;
    if tip != format!("{oid}\n").as_bytes() {
        return Err(invalid());
    }
    let raw = run(&["ls-tree", "-rlz", oid])?;
    let mut remaining = 60 * 1024 * 1024u64;
    for (i, record) in std::str::from_utf8(&raw)
        .map_err(|_| invalid())?
        .split_terminator('\0')
        .enumerate()
    {
        let (fields, path) = record.split_once('\t').ok_or_else(invalid)?;
        super::name(path)?;
        let mut parts = fields.split_ascii_whitespace();
        if i >= 8192
            || !matches!(parts.next(), Some("100644" | "100755"))
            || parts.next() != Some("blob")
        {
            return Err(invalid());
        }
        let size = parts
            .nth(1)
            .ok_or_else(invalid)?
            .parse::<u64>()
            .map_err(|_| invalid())?;
        remaining = remaining.checked_sub(size).ok_or_else(invalid)?;
    }
    // Use single-process plumbing in the disposable repository. High-level
    // worktree add can start a reset child that outlives cancellation.
    let base = copy.root.join(".git");
    let entry = format!("worktrees/{name}");
    let work = format!("--work-tree=.git/{name}");
    fs::create_dir(base.join(name))?;
    fs::create_dir_all(base.join(&entry))?;
    let index = base.join("index");
    if index.try_exists()? {
        fs::remove_file(&index)?;
    }
    run(&[&work, "read-tree", oid])?;
    run(&[
        &work,
        "-c",
        "checkout.workers=1",
        "checkout-index",
        "--all",
        "--index",
    ])?;
    fs::rename(index, base.join(&entry).join("index"))?;
    fs::write(
        base.join(&entry).join("HEAD"),
        format!("ref: refs/heads/{branch}\n"),
    )?;
    fs::write(base.join(&entry).join("commondir"), b"../..\n")?;
    let (forward, back) = link::pointers(&ws.parent.location, &ws.root, name)?;
    fs::write(base.join(name).join(".git"), forward)?;
    fs::write(base.join(&entry).join("gitdir"), back)?;
    let tree = private(&base, name)?;
    let admin = private(&base, &entry)?;
    Ok((copy, tree, admin))
}

pub(crate) fn prepare(
    source: Workspace,
    name: String,
    branch: String,
    oid: String,
    expected: Option<Proof>,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Prepared> {
    let start = Instant::now();
    let budget = Budget { start, cancelled };
    if source.managed.is_some()
        || !valid_path(&source.root)
        || !valid_path(&name)
        || !valid_path(&format!("{}/.git/worktrees/{name}", source.root))
        || !crate::domain::workspace::valid_branch(&branch, &oid)
    {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if source.parent.directory.metadata()?.dev() != fs::metadata(&source.parent.scratch)?.dev()
        {
            return Err(invalid());
        }
    }
    #[cfg(windows)]
    if source.parent.location.components().next() != source.parent.scratch.components().next() {
        return Err(invalid());
    }
    let repository = source.open_node(".git", true)?.identity;
    refs::check(
        &source,
        &branch,
        &oid,
        expected.as_ref().map(|_| name.as_str()),
        budget,
    )?;
    let (stage, proof) = if let Some(proof) = expected {
        let (tree, admin) = live(&source, &name)?;
        if proof.repository != repository {
            return Err(invalid());
        }
        proof.verify(&tree, &admin, budget)?;
        (None, proof)
    } else {
        let (copy, tree, admin) = checkout(&source, &name, &branch, &oid, budget)?;
        let digest = manifest::measure(&tree, &admin, budget)?;
        (
            Some(copy),
            Proof {
                repository,
                tree: tree.identity,
                admin: admin.identity,
                digest,
            },
        )
    };
    Ok(Prepared {
        source,
        name,
        branch,
        oid,
        start,
        stage,
        rename: None,
        proof,
    })
}

/// Occupancy is advisory. Publication independently verifies all live references.
pub(in crate::infrastructure::roots::inputs::pages) fn branches(
    ws: &Workspace,
    budget: Budget<'_>,
) -> io::Result<super::Page> {
    let copy = Snapshot::new(ws, budget)?;
    let repo = match &ws.managed {
        Some(link) => link.directories(ws)?.0,
        None => Workspace {
            parent: ws.parent.clone(),
            identity: ws.open_node(".git", true)?.identity,
            root: format!("{}/.git", ws.root),
            managed: None,
        },
    };
    let busy = refs::occupied(&repo, budget)?;
    let raw = process::run(
        &copy.root,
        &[
            "for-each-ref",
            "--format=%(objecttype)%09%(objectname)%09%(refname)%09%(symref)",
            "refs/heads",
        ],
        false,
        budget,
    )?;
    let mut result = Vec::new();
    for line in std::str::from_utf8(&raw).map_err(|_| invalid())?.lines() {
        budget.check()?;
        let mut fields = line.split('\t');
        let (Some("commit"), Some(oid), Some(reference), Some("")) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(name) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if crate::domain::workspace::valid_branch(name, oid) {
            if result.len() >= 256 {
                return Err(invalid());
            }
            result.push((
                name.to_owned(),
                oid.to_owned(),
                busy.contains(&name.to_ascii_lowercase()),
            ));
        }
    }
    Ok(super::Page::Branches(result))
}

#[cfg(test)]
mod tests;
