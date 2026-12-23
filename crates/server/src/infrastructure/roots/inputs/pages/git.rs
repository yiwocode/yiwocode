//! Porcelain v2 separates index and worktree state. Match each selected
//! UTF-8 path literally against the same snapshot used to produce its diff.
mod branch;
mod commit;
mod index;
mod layout;
pub(crate) mod managed;
pub(crate) mod preview;
mod process;
mod publish;
mod snapshot;
use super::{Budget, Page, Workspace, invalid, io, valid_path};
use crate::application::login::workspace::{GitChange, GitSelection};
use sha2::{Digest, Sha256};
use snapshot::Snapshot;

fn name(path: &str) -> io::Result<&str> {
    if !valid_path(path)
        || path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git"))
    {
        return Err(invalid());
    }
    Ok(path)
}

impl Snapshot {
    fn change(
        &self,
        record: &str,
        path: &str,
        original: Option<&str>,
        kind: u8,
        working: bool,
    ) -> io::Result<GitChange> {
        let mut hash = Sha256::new();
        hash.update(record.as_bytes());
        if let Some(old) = original {
            hash.update([0]);
            hash.update(old.as_bytes());
        }
        if working && kind != b'D' {
            let mut file = std::fs::File::open(self.root.join(path))?;
            hash.update([0]);
            use std::io::Read;
            let mut buffer = [0u8; 65536];
            loop {
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
        }
        Ok(GitChange {
            path: path.to_owned(),
            original: original.map(str::to_owned),
            change: char::from(kind),
            digest: data_encoding::HEXLOWER.encode(&hash.finalize()),
        })
    }

    fn patch(
        &self,
        selected: &GitSelection,
        change: &GitChange,
        budget: Budget<'_>,
    ) -> io::Result<Option<String>> {
        let no_index = change.change == '?';
        // Use the same paths before and after staging. A bare "-" would
        // ask git diff --no-index to consume standard input.
        let new_file = if change.path == "-" {
            "./-"
        } else {
            &change.path
        };
        let diff = |format: &str| {
            let mut args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--ignore-submodules=all",
                format,
            ];
            if format == "--numstat" {
                args.push("-z");
            }
            if no_index {
                args.extend(["--no-index", "--", "/dev/null", new_file]);
            } else {
                args.push("--find-renames");
                if selected.staged {
                    args.push("--cached");
                }
                args.push("--");
                if let Some(old) = &change.original {
                    args.push(old);
                }
                args.push(&change.path);
            }
            process::run(&self.root, &args, no_index, budget)
        };
        let stats = diff("--numstat")?;
        // Even a literal path can include descendants when a tracked
        // file is replaced by a directory. Reject every additional record.
        let paths = stats
            .splitn(3, |b| *b == b'\t')
            .nth(2)
            .ok_or_else(invalid)?;
        let expected = if no_index {
            format!("\0/dev/null\0{new_file}\0")
        } else if let Some(old) = &change.original {
            format!("\0{old}\0{}\0", change.path)
        } else {
            format!("{}\0", change.path)
        };
        if paths != expected.as_bytes() {
            return Err(invalid());
        }
        if stats.starts_with(b"-\t-\t") {
            return Ok(None);
        }
        let bytes = diff("--patch")?;
        if bytes.contains(&0) {
            return Ok(None);
        }
        Ok(String::from_utf8(bytes).ok())
    }
}

pub(super) fn read(
    ws: &Workspace,
    selected: Option<GitSelection>,
    budget: Budget<'_>,
) -> io::Result<Page> {
    let copy = Snapshot::new(ws, budget)?;
    observe(&copy, selected, budget)
}

fn observe(
    copy: &Snapshot,
    selected: Option<GitSelection>,
    budget: Budget<'_>,
) -> io::Result<Page> {
    let bytes = process::run(
        &copy.root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--find-renames",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ],
        false,
        budget,
    )?;
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
    if !text.ends_with('\0') {
        return Err(invalid());
    }
    let mut records = text.split_terminator('\0');
    let oid = records
        .next()
        .and_then(|s| s.strip_prefix("# branch.oid "))
        .ok_or_else(invalid)?;
    let tip = records
        .next()
        .and_then(|s| s.strip_prefix("# branch.head "))
        .ok_or_else(invalid)?;
    let mut staged = Vec::new();
    let mut changes = Vec::new();
    let mut observed = Sha256::new();
    observed.update(&bytes);
    while let Some(record) = records.next() {
        budget.check()?;
        if staged.len() + changes.len() >= 2048 {
            return Err(invalid());
        }
        if let Some(path) = record.strip_prefix("? ") {
            changes.push(copy.change(record, name(path)?, None, b'?', true)?);
            continue;
        }
        let rename = record.starts_with("2 ");
        if !rename && !record.starts_with("1 ") {
            return Err(invalid());
        }
        let mut fields = record.splitn(if rename { 10 } else { 9 }, ' ');
        let xy = fields.nth(1).ok_or_else(invalid)?.as_bytes();
        let path = name(fields.last().ok_or_else(invalid)?)?;
        let original = if rename {
            Some(name(records.next().ok_or_else(invalid)?)?)
        } else {
            None
        };
        let &[x, y] = xy else {
            return Err(invalid());
        };
        if x != b'.' {
            staged.push(copy.change(record, path, original, x, false)?);
        }
        if y != b'.' {
            if staged.len() + changes.len() >= 2048 {
                return Err(invalid());
            }
            changes.push(copy.change(
                record,
                path,
                if y == b'R' { original } else { None },
                y,
                true,
            )?);
        }
    }
    for entry in &changes {
        observed.update(entry.digest.as_bytes());
    }
    let digest = observed.finalize();
    let revision = u64::from_be_bytes(digest[..8].try_into().map_err(|_| invalid())?) >> 11;
    if let Some(selected) = selected {
        let entries = if selected.staged { &staged } else { &changes };
        let item = entries
            .iter()
            .find(|item| item.path == selected.path)
            .ok_or_else(invalid)?;
        let patch = copy.patch(&selected, item, budget)?;
        return Ok(Page::GitDiff {
            revision,
            selected,
            patch,
        });
    }
    Ok(Page::GitStatus {
        revision,
        head: (oid != "(initial)").then(|| oid.to_owned()),
        branch: (tip != "(detached)").then(|| tip.to_owned()),
        staged,
        changes,
    })
}
