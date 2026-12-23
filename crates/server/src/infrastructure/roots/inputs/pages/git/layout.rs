//! Translate private snapshot paths using only the verified registration.
//! The checkout's .git pointer is data to compare, never a path to follow.
use super::{Workspace, invalid, io};

pub(super) fn target<'a>(ws: &Workspace, path: &'a str) -> io::Result<(Workspace, &'a str)> {
    let (Some(link), Some(name)) = (&ws.managed, path.strip_prefix(".git/")) else {
        return Ok((ws.clone(), path));
    };
    let (common, admin) = link.directories(ws)?;
    let root = match name {
        "HEAD" | "HEAD.lock" | "index" | "index.lock" | "MERGE_HEAD" | "CHERRY_PICK_HEAD"
        | "REVERT_HEAD" | "rebase-apply" | "rebase-merge" | "sequencer" | "BISECT_START" => admin,
        "config" | "packed-refs" | "packed-refs.lock" | "refs" | "refs/heads" => common,
        _ if name.starts_with("objects/") || name.starts_with("refs/heads/") => common,
        _ => return Err(invalid()),
    };
    Ok((root, name))
}

pub(super) fn common_lock(ws: &Workspace, path: &str) -> io::Result<String> {
    match path.strip_prefix(".git/").ok_or_else(invalid)? {
        name @ ("HEAD.lock" | "index.lock") => Ok(format!("worktrees/{}/{name}", ws.root)),
        name => Ok(name.to_owned()),
    }
}
