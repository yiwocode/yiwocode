//! The isolated Git copy and the complete live inventory must agree across
//! observation. Never invoke the original configuration, hooks or filters.
use super::{
    Budget, GitChange, Page, Snapshot, Workspace, invalid, io,
    managed::{manifest, refs},
    name, observe, process,
};
use crate::application::login::git::{Action, Observation, Plan};
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, io::Read, time::Instant};

pub(super) fn text(output: Vec<u8>) -> io::Result<String> {
    let mut text = String::from_utf8(output).map_err(|_| invalid())?;
    if text.ends_with('\n') {
        text.pop();
    }
    if text.trim() != text || text.is_empty() || text.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(text)
}

pub(super) fn readable_oid(oid: &str) -> bool {
    oid.len() == 40
        && oid
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

fn resolve(
    repo: &Snapshot,
    reference: &str,
    local: bool,
    budget: Budget<'_>,
) -> io::Result<String> {
    let oid = if !local && readable_oid(reference) {
        reference.to_owned()
    } else if !local && reference == "HEAD" {
        text(process::run(
            &repo.root,
            &["rev-parse", "--verify", "HEAD"],
            false,
            budget,
        )?)?
    } else {
        let full = format!("refs/heads/{reference}");
        let raw = text(process::run(
            &repo.root,
            &["show-ref", "--verify", "--hash", &full],
            false,
            budget,
        )?)?;
        if repo.root.join(".git").join(&full).try_exists()?
            && fs::read_to_string(repo.root.join(".git").join(&full))?.trim_end() != raw
        {
            return Err(invalid());
        }
        raw
    };
    if !readable_oid(&oid)
        || text(process::run(
            &repo.root,
            &["cat-file", "-t", &oid],
            false,
            budget,
        )?)? != "commit"
    {
        return Err(invalid());
    }
    Ok(oid)
}

fn regular(repo: &Snapshot, args: &[&str], budget: Budget<'_>) -> io::Result<()> {
    let raw = process::run(&repo.root, args, false, budget)?;
    for record in std::str::from_utf8(&raw)
        .map_err(|_| invalid())?
        .split_terminator('\0')
    {
        let (metadata, path) = record.split_once('\t').ok_or_else(invalid)?;
        let mode = metadata.split_once(' ').ok_or_else(invalid)?.0;
        if !matches!(mode, "100644" | "100755") {
            return Err(invalid());
        }
        name(path)?;
    }
    Ok(())
}

// Packed refs can occupy either side of a file/directory conflict
// even when the entire loose namespace is absent.
pub(super) fn vacant_branch(copy: &Snapshot, branch: &str, budget: Budget<'_>) -> io::Result<()> {
    let raw = process::run(
        &copy.root,
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
        false,
        budget,
    )?;
    let proposed = format!("refs/heads/{branch}/").to_ascii_lowercase();
    for name in std::str::from_utf8(&raw).map_err(|_| invalid())?.lines() {
        let existing = format!("{name}/").to_ascii_lowercase();
        if existing.starts_with(&proposed) || proposed.starts_with(&existing) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn normal_state(ws: &Workspace) -> io::Result<()> {
    for (path, dir) in [
        (".git/MERGE_HEAD", false),
        (".git/CHERRY_PICK_HEAD", false),
        (".git/REVERT_HEAD", false),
        (".git/rebase-apply", true),
        (".git/rebase-merge", true),
        (".git/sequencer", true),
        (".git/BISECT_START", false),
        (".git/index.lock", false),
    ] {
        let (location, path) = super::layout::target(ws, path)?;
        match location.open_node(path, dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(invalid()),
        }
    }
    Ok(())
}

pub(super) fn author(
    ws: &Workspace,
    repo: &Snapshot,
    budget: Budget<'_>,
) -> io::Result<(String, String)> {
    // Parse only local identity values, with include expansion disabled.
    // This private file is never installed as the snapshot's Git config.
    let file = repo.root.join(".git/preview-author");
    let (common, config) = super::layout::target(ws, ".git/config")?;
    common.checked(config, false, budget, |node, size| {
        if size > 65536 {
            return Err(invalid());
        }
        let mut out = fs::File::create_new(file)?;
        if io::copy(&mut (&node.file).take(size + 1), &mut out)? != size {
            return Err(invalid());
        }
        Ok(())
    })?;
    let get = |key: &str| {
        let value = text(process::run(
            &repo.root,
            &[
                "config",
                "--file=.git/preview-author",
                "--no-includes",
                "--get-all",
                key,
            ],
            false,
            budget,
        )?)?;
        if value.len() > 256 || value.contains(['<', '>']) {
            return Err(invalid());
        }
        Ok(value)
    };
    let author = get("user.name")?;
    let email = get("user.email")?;
    if !email.contains('@') || email.chars().any(char::is_whitespace) {
        return Err(invalid());
    }
    Ok((author, email))
}

fn select(entries: &[GitChange], paths: &[String], all: bool) -> io::Result<Vec<GitChange>> {
    let requested = paths.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let mut found = BTreeSet::new();
    let mut selected = Vec::new();
    for entry in entries {
        if all
            || requested.contains(entry.path.as_str())
            || entry
                .original
                .as_ref()
                .is_some_and(|p| requested.contains(p.as_str()))
        {
            found.insert(entry.path.as_str());
            if let Some(old) = &entry.original {
                found.insert(old.as_str());
            }
            selected.push(entry.clone());
        }
    }
    if found != requested {
        return Err(invalid());
    }
    Ok(selected)
}

fn difference(
    repo: &Snapshot,
    head: &str,
    target: &str,
    budget: Budget<'_>,
) -> io::Result<Vec<GitChange>> {
    let output = process::run(
        &repo.root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-status",
            "-z",
            head,
            target,
            "--",
        ],
        false,
        budget,
    )?;
    let mut fields = std::str::from_utf8(&output)
        .map_err(|_| invalid())?
        .split_terminator('\0');
    let mut changes = Vec::new();
    while let Some(kind) = fields.next() {
        let path = name(fields.next().ok_or_else(invalid)?)?;
        if !matches!(kind, "M" | "A" | "D") || changes.len() >= 2048 {
            return Err(invalid());
        }
        changes.push(GitChange {
            path: path.to_owned(),
            original: None,
            change: kind.chars().next().ok_or_else(invalid)?,
            digest: HEXLOWER.encode(&Sha256::digest(format!("{head}{target}{kind}{path}"))),
        });
    }
    Ok(changes)
}

pub(crate) fn inspect(
    ws: &Workspace,
    plan: &Plan,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Observation> {
    let budget = Budget {
        start: Instant::now(),
        cancelled,
    };
    if ws.managed.is_some() && matches!(plan.action, Action::Create { .. } | Action::Switch(_)) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let inventory = manifest::witness(ws, budget)?;
    normal_state(ws)?;
    let identity = if let Some(link) = &ws.managed {
        link.repository.clone()
    } else {
        ws.open_node(".git", true)?.identity
    };
    let repository = HEXLOWER.encode(&Sha256::digest(identity));
    let copy = Snapshot::new(ws, budget)?;
    let index = match fs::read(copy.root.join(".git/index")) {
        Ok(bytes) => HEXLOWER.encode(&Sha256::digest(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => HEXLOWER.encode(&Sha256::digest([])),
        Err(e) => return Err(e),
    };
    let Page::GitStatus {
        revision,
        head,
        branch,
        staged,
        changes: unstaged,
    } = observe(&copy, None, budget)?
    else {
        return Err(invalid());
    };
    if revision != plan.revision {
        return Err(invalid());
    }
    // Porcelain deliberately suppresses submodule changes. Verify both
    // sides in full before using its staged projection for confirmation.
    regular(&copy, &["ls-files", "--stage", "-z"], budget)?;
    if let Some(id) = &head {
        regular(&copy, &["ls-tree", "-rz", id], budget)?;
    }
    let mut target = head.clone();
    let changes = match &plan.action {
        Action::Create { branch, start } => {
            vacant_branch(&copy, branch, budget)?;
            target = Some(resolve(&copy, start, false, budget)?);
            Vec::new()
        }
        Action::Switch(next) => {
            let oid = resolve(&copy, next, true, budget)?;
            regular(&copy, &["ls-tree", "-rz", &oid], budget)?;
            refs::check(ws, next, &oid, None, budget)?;
            let files = difference(&copy, head.as_deref().ok_or_else(invalid)?, &oid, budget)?;
            target = Some(oid);
            files
        }
        Action::Stage(paths) => select(&unstaged, paths, false)?,
        Action::Unstage(paths) => select(&staged, paths, false)?,
        Action::Commit { paths, .. } => select(&staged, paths, true)?,
    };
    let mut obs = Observation {
        publish: None,
        repository,
        head,
        branch,
        target,
        index,
        inventory,
        changes,
        staged,
        commit: None,
    };
    obs.publish = match &plan.action {
        Action::Stage(paths) | Action::Unstage(paths) => Some(super::index::prepare(
            ws,
            &copy,
            paths,
            matches!(plan.action, Action::Stage(_)),
            &obs,
            budget,
        )?),
        Action::Commit { message, .. } => {
            let (commit, publish) = super::commit::prepare(ws, &copy, &obs, message, budget)?;
            obs.commit = Some(commit);
            Some(publish)
        }
        _ => super::branch::prepare(ws, &copy, plan, &obs, budget)?,
    };
    if manifest::witness(ws, budget)? != inventory {
        return Err(invalid());
    }
    Ok(obs)
}
