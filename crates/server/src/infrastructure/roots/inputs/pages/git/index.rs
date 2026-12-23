//! Edit the disposable index with literal file names. Verify its complete
//! entry list and publish only new blob objects followed by the index.
use super::{
    Budget, Snapshot, Workspace, branch, invalid, io,
    managed::refs,
    name, process,
    publish::{Edit, FileData, Transaction},
};
use crate::application::login::git::{Observation, Publish};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

type Entries = BTreeMap<String, (String, bool)>;

pub(super) fn entries(copy: &Snapshot, budget: Budget<'_>) -> io::Result<Entries> {
    let data = process::run(&copy.root, &["ls-files", "--stage", "-z"], false, budget)?;
    let mut entries = BTreeMap::new();
    for record in std::str::from_utf8(&data)
        .map_err(|_| invalid())?
        .split_terminator('\0')
    {
        let (fields, path) = record.split_once('\t').ok_or_else(invalid)?;
        let mut parts = fields.split(' ');
        let mode = parts.next().ok_or_else(invalid)?;
        let id = parts.next().ok_or_else(invalid)?;
        if !matches!(mode, "100644" | "100755")
            || id.len() != 40
            || !id.bytes().all(|c| c.is_ascii_hexdigit())
            || parts.next() != Some("0")
            || parts.next().is_some()
            || entries
                .insert(name(path)?.to_owned(), (id.to_owned(), mode == "100755"))
                .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(entries)
}

pub(super) fn object(
    ws: &Workspace,
    copy: &Snapshot,
    id: &str,
    edits: &mut Vec<Edit>,
    checks: &mut Vec<Edit>,
) -> io::Result<()> {
    // The object might already be packed. A loose object that was present
    // at inspection is a precondition and must never be replaced.
    let path = format!(".git/objects/{}/{}", &id[..2], &id[2..]);
    if !copy.root.join(&path).try_exists()? {
        return Ok(());
    }
    let (common, object) = super::layout::target(ws, &path)?;
    match common.open_node(object, false) {
        Ok(_) => checks.push(Edit::new(copy, &path, None)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let data = fs::read(copy.root.join(&path))?;
            edits.push(Edit::create(path, FileData::plain(data))?);
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

pub(super) fn prepare(
    ws: &Workspace,
    copy: &Snapshot,
    paths: &[String],
    stage: bool,
    obs: &Observation,
    budget: Budget<'_>,
) -> io::Result<Publish> {
    let run = |args: &[&str]| process::run(&copy.root, args, false, budget);
    let before = entries(copy, budget)?;
    let mut index = Edit::new(copy, ".git/index", None)?;
    let mut checks = vec![Edit::new(copy, ".git/HEAD", None)?];
    if stage && copy.root.join(".git/info/attributes").try_exists()? {
        return Err(invalid());
    }
    let tree = if !stage && let Some(head) = &obs.head {
        branch::tree(copy, head, budget)?
    } else {
        Entries::new()
    };
    for path in paths {
        if stage {
            branch::check_attributes(copy, path, &before, None)?;
        }
        checks.push(Edit::new(copy, path, None)?);
    }
    let mut args = if stage {
        vec!["update-index", "--add", "--remove", "--"]
    } else if obs.head.is_some() {
        vec!["reset", "--quiet", "--no-refresh", "HEAD", "--"]
    } else {
        vec!["update-index", "--force-remove", "--"]
    };
    args.extend(paths.iter().map(String::as_str));
    run(&args)?;
    let after = entries(copy, budget)?;
    if before
        .keys()
        .chain(after.keys())
        .any(|path| !paths.contains(path) && before.get(path) != after.get(path))
    {
        return Err(invalid());
    }
    let mut edits = Vec::new();
    let mut objects = BTreeSet::new();
    let mut remaining = 32 * 1024 * 1024usize;
    for (path, working) in paths.iter().zip(&checks[1..]) {
        let entry = after.get(path);
        if !stage && entry != tree.get(path) {
            return Err(invalid());
        }
        if let Some((id, executable)) = entry {
            let bytes = run(&["cat-file", "blob", id])?;
            remaining = remaining.checked_sub(bytes.len()).ok_or_else(invalid)?;
            if stage
                && working.before
                    != Some(
                        FileData {
                            bytes,
                            executable: *executable,
                        }
                        .digest(),
                    )
            {
                return Err(invalid());
            }
            objects.insert(id);
        } else if stage && working.before.is_some() {
            return Err(invalid());
        }
    }
    for id in objects {
        object(ws, copy, id, &mut edits, &mut checks)?;
    }
    index.after = Some(FileData::plain(fs::read(copy.root.join(".git/index"))?));
    edits.push(index);
    let active = obs.branch.clone().zip(obs.head.clone());
    let tx = Transaction::new(ws, obs, edits)?;
    Ok(Box::new(move |attempt, allowed| {
        tx.publish(attempt, allowed, &|ws, budget, _| {
            ws.verify_registration(budget)?;
            if let Some((branch, id)) = &active {
                refs::tip(ws, branch, id, budget)?;
            }
            for edit in &checks {
                edit.check(ws, budget)?;
            }
            Ok(())
        })
    }))
}
