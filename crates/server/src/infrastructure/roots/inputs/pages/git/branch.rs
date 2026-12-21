//! Resolve only local branch tips. Build every replacement from immutable
//! blobs on the private copy. Never run checkout against the workspace.
use super::{
    Budget, Snapshot, Workspace, invalid, io,
    managed::refs,
    process,
    publish::{Edit, FileData, Transaction},
};
use crate::application::login::git::{Action, Observation, Plan, Publish};
use std::{collections::BTreeMap, fs};

pub(super) fn tree(
    copy: &Snapshot,
    oid: &str,
    budget: Budget<'_>,
) -> io::Result<BTreeMap<String, (String, bool)>> {
    let data = process::run(&copy.root, &["ls-tree", "-rz", oid], false, budget)?;
    let mut result = BTreeMap::new();
    for line in std::str::from_utf8(&data)
        .map_err(|_| invalid())?
        .split_terminator('\0')
    {
        let (fields, path) = line.split_once('\t').ok_or_else(invalid)?;
        let (mode, id) = fields.split_once(" blob ").ok_or_else(invalid)?;
        if !matches!(mode, "100644" | "100755")
            || result
                .insert(
                    super::name(path)?.to_owned(),
                    (id.to_owned(), mode == "100755"),
                )
                .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(result)
}

pub(super) fn check_attributes(
    copy: &Snapshot,
    path: &str,
    old: &BTreeMap<String, (String, bool)>,
    target: Option<&BTreeMap<String, (String, bool)>>,
) -> io::Result<()> {
    let mut parent = path;
    loop {
        let prefix = parent.rsplit_once('/').map(|(dir, _)| dir);
        let attrs = prefix.map_or_else(
            || ".gitattributes".to_owned(),
            |dir| format!("{dir}/.gitattributes"),
        );
        if target.is_some_and(|tree| tree.contains_key(&attrs))
            || old.contains_key(&attrs)
            || copy.root.join(&attrs).try_exists()?
        {
            return Err(invalid());
        }
        let Some(next) = prefix else {
            break;
        };
        parent = next;
    }
    Ok(())
}

fn checkout(
    copy: &Snapshot,
    obs: &Observation,
    target: &str,
    budget: Budget<'_>,
) -> io::Result<Vec<Edit>> {
    let mut edits = Vec::new();
    if obs.changes.is_empty() {
        return Ok(edits);
    }
    if !obs.staged.is_empty() || obs.changes.len() > 128 {
        return Err(invalid());
    }
    let run = |args: &[&str]| process::run(&copy.root, args, false, budget);
    let head = obs.head.as_deref().ok_or_else(invalid)?;
    let mut index = Edit::new(copy, ".git/index", None)?;
    if run(&["write-tree"])? != run(&["rev-parse", "--verify", "HEAD^{tree}"])? {
        return Err(invalid());
    }
    // write-tree omits intent-to-add. Compare every entry with a clean
    // HEAD index as well, before accepting any whole-index replacement.
    let entries = run(&["ls-files", "--stage", "-z"])?;
    let old = tree(copy, head, budget)?;
    let new = tree(copy, target, budget)?;
    // A fresh index cannot silently discard sparse or assume-unchanged
    // flags. Only support raw checkout without attribute transformations.
    if run(&["ls-files", "-v", "-z"])?
        .split(|b| *b == 0)
        .any(|row| !row.is_empty() && !row.starts_with(b"H "))
        || copy.root.join(".git/info/attributes").try_exists()?
    {
        return Err(invalid());
    }
    fs::remove_file(copy.root.join(".git/index"))?;
    run(&["read-tree", head])?;
    if run(&["ls-files", "--stage", "-z"])? != entries {
        return Err(invalid());
    }
    let mut remaining = 32 * 1024 * 1024usize;
    let mut blob = |entry: Option<&(String, bool)>| -> io::Result<Option<FileData>> {
        let Some((id, executable)) = entry else {
            return Ok(None);
        };
        let bytes = run(&["cat-file", "blob", id])?;
        remaining = remaining.checked_sub(bytes.len()).ok_or_else(invalid)?;
        Ok(Some(FileData {
            bytes,
            executable: *executable,
        }))
    };
    for change in &obs.changes {
        let path = &change.path;
        check_attributes(copy, path, &old, Some(&new))?;
        let before = blob(old.get(path))?;
        let after = blob(new.get(path))?;
        let edit = Edit::new(copy, path, after)?;
        // Includes ignored paths and files hidden by assume-unchanged.
        if edit.before != before.as_ref().map(FileData::digest) {
            return Err(invalid());
        }
        edits.push(edit);
    }
    run(&["read-tree", target])?;
    index.after = Some(FileData::plain(fs::read(copy.root.join(".git/index"))?));
    edits.push(index);
    Ok(edits)
}

pub(super) fn prepare(
    ws: &Workspace,
    copy: &Snapshot,
    plan: &Plan,
    obs: &Observation,
    budget: Budget<'_>,
) -> io::Result<Option<Publish>> {
    let branch = match &plan.action {
        Action::Create { branch, .. } | Action::Switch(branch) => branch,
        _ => return Ok(None),
    };
    let target = obs.target.as_deref().ok_or_else(invalid)?;
    let reference = format!(".git/refs/heads/{branch}");
    let edits = if matches!(plan.action, Action::Create { .. }) {
        refs::vacant(ws, branch, None, budget)?;
        let create = Edit::new(
            copy,
            &reference,
            Some(FileData::plain(format!("{target}\n").into_bytes())),
        )?;
        if create.before.is_some() {
            return Err(invalid());
        }
        vec![create]
    } else {
        let mut edits = checkout(copy, obs, target, budget)?;
        edits.push(Edit::new(
            copy,
            ".git/HEAD",
            Some(FileData::plain(
                format!("ref: refs/heads/{branch}\n").into_bytes(),
            )),
        )?);
        edits
    };
    let mut tx = Transaction::new(ws, obs, edits)?;
    tx.lock(&reference)?;
    let branch = branch.clone();
    let target = target.to_owned();
    let switching = matches!(plan.action, Action::Switch(_));
    let head = Edit::new(copy, ".git/HEAD", None)?;
    let active = obs.branch.clone().zip(obs.head.clone());
    let start = match &plan.action {
        Action::Create { start, .. } if start != "HEAD" && start != &target => {
            tx.lock(&format!(".git/refs/heads/{start}"))?;
            Some(start.clone())
        }
        _ => None,
    };
    Ok(Some(Box::new(move |attempt, allowed| {
        tx.publish(attempt, allowed, &|ws, budget, done| {
            if let Some((name, id)) = &active {
                refs::tip(ws, name, id, budget)?;
            }
            if let Some(name) = &start {
                refs::tip(ws, name, &target, budget)?;
            }
            if switching || done {
                refs::tip(ws, &branch, &target, budget)?;
            }
            if !switching || !done {
                head.check(ws, budget)?;
                refs::vacant(ws, &branch, None, budget)
            } else {
                refs::linked(ws, &branch, None, budget)
            }
        })
    })))
}
