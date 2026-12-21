//! Check the live repository through pinned handles. Never trust a gitdir
//! pointer from a linked tree, or run a command against live configuration.
use super::{Budget, Workspace, invalid, io, manifest};
use std::io::Read;

fn small(ws: &Workspace, path: &str, limit: u64, budget: Budget<'_>) -> io::Result<String> {
    ws.checked(path, false, budget, |file, size| {
        if size > limit {
            return Err(invalid());
        }
        let mut text = String::new();
        (&file.file).take(size + 1).read_to_string(&mut text)?;
        if text.len() as u64 != size {
            return Err(invalid());
        }
        Ok(text)
    })
}

fn head(ws: &Workspace, path: &str, target: &str, budget: Budget<'_>) -> io::Result<bool> {
    let raw = small(ws, path, 512, budget)?;
    let value = raw.trim_end();
    if let Some(reference) = value.strip_prefix("ref: refs/heads/") {
        if !crate::domain::workspace::branch_name(reference) {
            return Err(invalid());
        }
        // A linked HEAD may name a symbolic alias of the requested branch.
        // A missing loose file is normal for packed and unborn branches.
        match small(ws, &format!(".git/refs/heads/{reference}"), 128, budget) {
            Ok(raw)
                if raw.trim_end().len() == 40
                    && raw.trim_end().bytes().all(|c| c.is_ascii_hexdigit()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(invalid()),
        }
        return Ok(reference.eq_ignore_ascii_case(target));
    }
    if value.len() != 40 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok(false)
}

fn idle(ws: &Workspace, base: &str) -> io::Result<()> {
    // A rebase or bisect can temporarily detach HEAD while retaining a branch.
    for (name, directory) in [
        ("rebase-merge", true),
        ("rebase-apply", true),
        ("BISECT_START", false),
        ("HEAD.lock", false),
    ] {
        let path = format!("{base}/{name}");
        if !super::valid_path(&path) {
            return Err(invalid());
        }
        match ws.open_node(&path, directory) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(invalid()),
        }
    }
    Ok(())
}

pub(in crate::infrastructure::roots::inputs::pages::git) fn check(
    ws: &Workspace,
    branch: &str,
    oid: &str,
    owned: Option<&str>,
    budget: Budget<'_>,
) -> io::Result<()> {
    idle(ws, ".git")?;
    tip(ws, branch, oid, budget)?;
    vacant(ws, branch, owned, budget)
}

pub(in crate::infrastructure::roots::inputs::pages::git) fn tip(
    ws: &Workspace,
    branch: &str,
    oid: &str,
    budget: Budget<'_>,
) -> io::Result<()> {
    let reference = format!("refs/heads/{branch}");
    let tip = match small(ws, &format!(".git/{reference}"), 128, budget) {
        Ok(value) => value.trim_end().to_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let packed = small(ws, ".git/packed-refs", 1 << 20, budget)?;
            let mut lines = packed
                .lines()
                .filter_map(|line| line.split_once(' '))
                .filter(|(_, r)| *r == reference);
            let value = lines.next().ok_or_else(invalid)?.0;
            if lines.next().is_some() {
                return Err(invalid());
            }
            value.to_owned()
        }
        Err(e) => return Err(e),
    };
    if tip != oid {
        return Err(invalid());
    }
    Ok(())
}

pub(in crate::infrastructure::roots::inputs::pages::git) fn vacant(
    ws: &Workspace,
    branch: &str,
    owned: Option<&str>,
    budget: Budget<'_>,
) -> io::Result<()> {
    if head(ws, ".git/HEAD", branch, budget)? {
        return Err(invalid());
    }
    linked(ws, branch, owned, budget)
}

pub(in crate::infrastructure::roots::inputs::pages::git) fn linked(
    ws: &Workspace,
    branch: &str,
    owned: Option<&str>,
    budget: Budget<'_>,
) -> io::Result<()> {
    let list = match manifest::entries(ws, ".git/worktrees", 256, budget) {
        Ok(list) => list,
        Err(e) if e.kind() == io::ErrorKind::NotFound && owned.is_none() => return Ok(()),
        Err(e) => return Err(e),
    };
    if owned.is_some_and(|name| !list.contains_key(name)) || (owned.is_none() && list.len() >= 256)
    {
        return Err(invalid());
    }
    for (name, dir) in list {
        budget.check()?;
        idle(ws, &format!(".git/worktrees/{name}"))?;
        if !dir
            || head(ws, &format!(".git/worktrees/{name}/HEAD"), branch, budget)?
                != (Some(name.as_str()) == owned)
        {
            return Err(invalid());
        }
    }
    Ok(())
}
