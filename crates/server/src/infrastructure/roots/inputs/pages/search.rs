//! Literal path, name and content search. Return the first content offset per
//! matching file. No snippet, filesystem metadata or query is persisted.
use super::{Budget, Listing, Page, Workspace, content, invalid, io, valid_path};
use crate::application::login::workspace::SearchMode;
use std::collections::BTreeMap;

const DEPTH: usize = 8;
const FILE_BYTES: u64 = 256 * 1024;
const TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const ENTRIES: usize = 4096;

struct Search<'a> {
    mode: SearchMode,
    needle: &'a str,
    after: Option<&'a str>,
    budget: Budget<'a>,
    limit: usize,
    remaining: usize,
    bytes: u64,
    hits: BTreeMap<String, usize>,
}

pub(super) fn run(
    workspace: &Workspace,
    path: &str,
    mode: SearchMode,
    needle: &str,
    after: Option<&str>,
    limit: usize,
    budget: Budget<'_>,
) -> io::Result<Page> {
    if !(1..=256).contains(&needle.len()) || needle.contains('\0') {
        return Err(invalid());
    }
    // Avoid encoding the starting directory twice in a continuation URL.
    let prefix = if path.is_empty() {
        String::new()
    } else {
        format!("{path}/")
    };
    let boundary = after.map(|name| format!("{prefix}{name}"));
    if boundary.as_deref().is_some_and(|name| !valid_path(name)) {
        return Err(invalid());
    }
    let mut search = Search {
        mode,
        needle,
        after: boundary.as_deref(),
        budget,
        limit,
        remaining: ENTRIES,
        bytes: TOTAL_BYTES,
        hits: BTreeMap::new(),
    };
    search.directory(workspace, path, 0)?;
    let mut hits = search.hits;
    let next = if hits.len() > limit {
        hits.pop_last();
        let (last, _) = hits.last_key_value().ok_or_else(invalid)?;
        Some(last.strip_prefix(&prefix).ok_or_else(invalid)?.to_owned())
    } else {
        None
    };
    Ok(Page::Matches {
        hits: hits.into_iter().collect(),
        next,
    })
}

impl Search<'_> {
    fn directory(&mut self, workspace: &Workspace, path: &str, depth: usize) -> io::Result<()> {
        workspace.checked(path, true, self.budget, |node, _| {
            let Page::Tree {
                entries,
                next: None,
            } = workspace.tree(
                node,
                path,
                Listing::Search {
                    remaining: self.remaining,
                },
                self.budget,
            )?
            else {
                return Err(invalid());
            };
            self.remaining = self
                .remaining
                .checked_sub(entries.len())
                .ok_or_else(invalid)?;
            for (name, dir) in entries {
                self.budget.check()?;
                let child = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                if dir {
                    if depth < DEPTH {
                        self.directory(workspace, &child, depth + 1)?;
                    }
                } else if self.after.is_none_or(|key| child.as_str() > key) {
                    self.file(workspace, child)?;
                }
            }
            Ok(())
        })
    }

    fn file(&mut self, workspace: &Workspace, path: String) -> io::Result<()> {
        let hit = workspace.checked(&path, false, self.budget, |node, size| {
            match self.mode {
                SearchMode::Name => {
                    return Ok(path
                        .rsplit('/')
                        .next()
                        .filter(|s| s.contains(self.needle))
                        .map(|_| 0));
                }
                SearchMode::Path => return Ok(path.contains(self.needle).then_some(0)),
                SearchMode::Content => {}
            }
            if size > FILE_BYTES {
                return Ok(None);
            }
            self.bytes = self.bytes.checked_sub(size).ok_or_else(invalid)?;
            match content(&mut node.file, size, 0, size as usize, self.budget)? {
                Page::Text { text, .. } => Ok(text.find(self.needle)),
                _ => Ok(None),
            }
        })?;
        if let Some(offset) = hit {
            self.hits.insert(path, offset);
            if self.hits.len() > self.limit + 1 {
                self.hits.pop_last();
            }
        }
        Ok(())
    }
}
