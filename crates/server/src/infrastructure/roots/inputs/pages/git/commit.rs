//! Create immutable Git objects in the isolated copy. The only mutable
//! publication is the final branch tip or detached HEAD.
use super::{
    Budget, Snapshot, Workspace, branch, index, invalid, io,
    managed::refs,
    process,
    publish::{Edit, FileData, Transaction},
};
use crate::application::login::git::{Commit, Observation, Publish};
use std::{collections::BTreeSet, fs, time::SystemTime};

fn write(
    ws: &Workspace,
    copy: &Snapshot,
    parent: Option<&str>,
    message: &str,
    budget: Budget<'_>,
) -> io::Result<Commit> {
    let (author, email) = super::preview::author(ws, copy, budget)?;
    let tree = super::preview::text(process::run(&copy.root, &["write-tree"], false, budget)?)?;
    if !super::preview::readable_oid(&tree) {
        return Err(invalid());
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let identity = format!("{author} <{email}> {now} +0000");
    let parent = parent.map_or_else(String::new, |id| format!("parent {id}\n"));
    // Write exact UTF-8, including any trailing whitespace. No message,
    // email or name in process arguments, environment or diagnostics.
    let raw = format!("tree {tree}\n{parent}author {identity}\ncommitter {identity}\n\n{message}");
    let file = ".git/preview-commit";
    fs::write(copy.root.join(file), raw.as_bytes())?;
    let id = super::preview::text(process::run(
        &copy.root,
        &["hash-object", "-t", "commit", "-w", "--", file],
        false,
        budget,
    )?)?;
    if !super::preview::readable_oid(&id)
        || process::run(&copy.root, &["cat-file", "commit", &id], false, budget)? != raw.as_bytes()
    {
        return Err(invalid());
    }
    // write-tree may reuse cache-tree entries without checking that
    // the staged blobs still exist. Verify the private object graph too.
    process::run(
        &copy.root,
        &[
            "fsck",
            "--no-reflogs",
            "--no-dangling",
            "--no-progress",
            &id,
        ],
        false,
        budget,
    )?;
    Ok(Commit {
        author,
        email,
        tree,
        id,
    })
}

fn verify_tree(
    copy: &Snapshot,
    obs: &Observation,
    tree: &str,
    budget: Budget<'_>,
) -> io::Result<()> {
    let entries = index::entries(copy, budget)?;
    if branch::tree(copy, tree, budget)? != entries {
        return Err(invalid());
    }
    let previous = if let Some(id) = &obs.head {
        branch::tree(copy, id, budget)?
    } else {
        Default::default()
    };
    let changed = entries
        .keys()
        .chain(previous.keys())
        .filter(|path| entries.get(*path) != previous.get(*path))
        .collect::<BTreeSet<_>>();
    let selected = obs
        .staged
        .iter()
        .flat_map(|entry| std::iter::once(&entry.path).chain(entry.original.as_ref()))
        .collect::<BTreeSet<_>>();
    if changed.is_empty() || changed != selected {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn prepare(
    ws: &Workspace,
    copy: &Snapshot,
    obs: &Observation,
    message: &str,
    budget: Budget<'_>,
) -> io::Result<(Commit, Publish)> {
    // Capture the original before write-tree refreshes the private index.
    let index = Edit::new(copy, ".git/index", None)?;
    let commit = write(ws, copy, obs.head.as_deref(), message, budget)?;
    verify_tree(copy, obs, &commit.tree, budget)?;
    let branch = obs.branch.clone();
    let parent = obs.head.clone();
    let id = commit.id.clone();
    let mut checks = vec![index, Edit::new(copy, ".git/packed-refs", None)?];
    let reference = if let Some(name) = &branch {
        if !crate::domain::workspace::branch_name(name) {
            return Err(invalid());
        }
        let reference = format!("refs/heads/{name}");
        if fs::read_to_string(copy.root.join(".git/HEAD"))?.trim_end()
            != format!("ref: {reference}")
        {
            return Err(invalid());
        }
        refs::committing(ws, name, budget, false)?;
        if let Some(old) = &parent {
            refs::tip(ws, name, old, budget)?;
        } else {
            super::preview::vacant_branch(copy, name, budget)?;
        }
        checks.push(Edit::new(copy, ".git/HEAD", None)?);
        format!(".git/{reference}")
    } else {
        if fs::read_to_string(copy.root.join(".git/HEAD"))?.trim_end()
            != parent.as_deref().ok_or_else(invalid)?
        {
            return Err(invalid());
        }
        ".git/HEAD".to_owned()
    };
    let tip = Edit::new(
        copy,
        &reference,
        Some(FileData::plain(format!("{id}\n").into_bytes())),
    )?;
    if parent.is_none() && tip.before.is_some() {
        return Err(invalid());
    }
    let config = FileData::plain(fs::read(copy.root.join(".git/preview-author"))?)
        .digest()
        .0;
    let mut edits = Vec::new();
    let directories = process::run(
        &copy.root,
        &["ls-tree", "-rd", "--format=%(objectname)", &commit.tree],
        false,
        budget,
    )?;
    let directories = std::str::from_utf8(&directories).map_err(|_| invalid())?;
    let mut objects = directories.lines().collect::<BTreeSet<_>>();
    objects.insert(&commit.tree);
    if objects.len() > 2048 {
        return Err(invalid());
    }
    for oid in objects.into_iter().chain([id.as_str()]) {
        budget.check()?;
        if !super::preview::readable_oid(oid) {
            return Err(invalid());
        }
        index::object(ws, copy, oid, &mut edits, &mut checks)?;
    }
    edits.push(tip);
    let tx = Transaction::new(ws, obs, edits)?;
    let publish: Publish = Box::new(move |attempt, allowed| {
        tx.publish(attempt, allowed, &|ws, budget, done| {
            for edit in &checks {
                edit.check(ws, budget)?;
            }
            let (common, config_path) = super::layout::target(ws, ".git/config")?;
            common.checked(config_path, false, budget, |file, size| {
                if size > 65536 || super::publish::fingerprint(&file.file)?.0 != config {
                    return Err(invalid());
                }
                Ok(())
            })?;
            if let Some(name) = &branch {
                refs::committing(ws, name, budget, true)?;
                if done {
                    refs::tip(ws, name, &id, budget)?;
                } else if let Some(old) = &parent {
                    refs::tip(ws, name, old, budget)?;
                }
            }
            Ok(())
        })
    });
    Ok((commit, publish))
}
