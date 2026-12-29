//! Shared checked reads for one-level directory pages, text ranges and search.
use super::{Node, Workspace, invalid, valid_path};
use crate::application::login::workspace::{Page, Query, Reader};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    time::{Duration, Instant},
};

mod git;
pub(crate) use git::{managed, preview};
mod search;

#[derive(Clone, Copy)]
struct Budget<'a> {
    start: Instant,
    cancelled: &'a dyn Fn() -> bool,
}

impl Budget<'_> {
    fn check(self) -> io::Result<()> {
        if (self.cancelled)() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.start.elapsed() > Duration::from_secs(2) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl Reader for Workspace {
    fn page(&self, query: Query, cancelled: &dyn Fn() -> bool) -> io::Result<Page> {
        let budget = Budget {
            start: Instant::now(),
            cancelled,
        };
        budget.check()?;
        self.verify_registration(budget)?;
        let page = match query {
            Query::Branches => git::managed::branches(self, budget),
            Query::Git(selection) => git::read(self, selection, budget),
            Query::Tree { path, after, limit }
                if (1..=100).contains(&limit) && self.visible(&path) =>
            {
                self.checked(&path, true, budget, |node, _| {
                    self.tree(
                        node,
                        &path,
                        Listing::Page {
                            after: after.as_deref(),
                            limit,
                        },
                        budget,
                    )
                })
            }
            Query::File {
                path,
                offset,
                limit,
            } if (4..=65536).contains(&limit) && self.visible(&path) => {
                self.checked(&path, false, budget, |node, size| {
                    self.check_file(&path, &node.identity)?;
                    content(&mut node.file, size, offset, limit, budget)
                })
            }
            Query::Search {
                mode,
                path,
                needle,
                after,
                limit,
            } if (1..=100).contains(&limit) && self.visible(&path) => {
                search::run(self, &path, mode, &needle, after.as_deref(), limit, budget)
            }
            _ => Err(invalid()),
        }?;
        self.verify_registration(budget)?;
        budget.check()?;
        Ok(page)
    }
}

impl Workspace {
    fn checked<T>(
        &self,
        path: &str,
        directory: bool,
        budget: Budget<'_>,
        read: impl FnOnce(&mut Node, u64) -> io::Result<T>,
    ) -> io::Result<T> {
        budget.check()?;
        if !valid_path(&self.root) || !(directory && path.is_empty() || valid_path(path)) {
            return Err(invalid());
        }
        let mut node = self.open_node(path, directory)?;
        let before = node.file.metadata()?;
        let page = read(&mut node, before.len())?;
        let current = self.open_node(path, directory)?;
        let after = current.file.metadata()?;
        if node.identity != current.identity
            || before.len() != after.len()
            || before.modified()? != after.modified()?
        {
            return Err(invalid());
        }
        budget.check()?;
        Ok(page)
    }
}

#[cfg(unix)]
pub(super) fn entry_type(
    node: &Node,
    name: &str,
    kind: rustix::fs::FileType,
) -> io::Result<Option<rustix::fs::FileType>> {
    use rustix::fs::{AtFlags, FileType, statat};
    if matches!(name, "." | "..") {
        return Ok(None);
    }
    if kind == FileType::Unknown {
        // The name comes from this directory. Never follow a link when
        // filling in a missing d_type. The guarded open still decides access.
        let stat = statat(&node.file, name, AtFlags::SYMLINK_NOFOLLOW)?;
        return Ok(Some(FileType::from_raw_mode(stat.st_mode)));
    }
    Ok(Some(kind))
}

enum Listing<'a> {
    Page {
        after: Option<&'a str>,
        limit: usize,
    },
    Search {
        remaining: usize,
    },
}

impl Workspace {
    fn tree(
        &self,
        node: &Node,
        path: &str,
        listing: Listing<'_>,
        budget: Budget<'_>,
    ) -> io::Result<Page> {
        let (after, limit) = match listing {
            Listing::Page { after, limit } => (after, limit),
            Listing::Search { remaining } => (None, remaining),
        };
        let mut entries = BTreeMap::<String, bool>::new();
        let mut scanned = 0;
        let mut visit = |name: &str, directory: bool| -> io::Result<()> {
            budget.check()?;
            scanned += 1;
            if scanned > 100_000 {
                return Err(invalid());
            }
            if after.is_some_and(|key| name <= key)
                || (entries.len() > limit
                    && entries
                        .last_key_value()
                        .is_some_and(|(k, _)| name >= k.as_str()))
            {
                return Ok(());
            }
            let child = if path.is_empty() {
                name.to_owned()
            } else {
                format!("{path}/{name}")
            };
            if valid_path(&child) && self.visible(&child) {
                match self.open_node(&child, directory) {
                    Ok(_) => (),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::InvalidInput
                                | io::ErrorKind::PermissionDenied
                                | io::ErrorKind::CrossesDevices
                        ) =>
                    {
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                }
                if matches!(listing, Listing::Search { .. }) && entries.len() == limit {
                    return Err(invalid());
                }
                entries.insert(name.to_owned(), directory);
                if entries.len() > limit + 1 {
                    entries.pop_last();
                }
            }
            Ok(())
        };
        #[cfg(unix)]
        {
            use rustix::fs::{Dir, FileType};
            for entry in Dir::read_from(&node.file)? {
                budget.check()?;
                let entry = entry?;
                if let Ok(name) = entry.file_name().to_str() {
                    match entry_type(node, name, entry.file_type())? {
                        Some(FileType::RegularFile) => visit(name, false)?,
                        Some(FileType::Directory) => visit(name, true)?,
                        _ => (),
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            // The node and every ancestor deny write/delete sharing while enumerating.
            let _guards = node;
            for entry in std::fs::read_dir(self.parent.directory.join(&self.root).join(path))? {
                budget.check()?;
                let entry = entry?;
                let kind = entry.file_type()?;
                if (kind.is_dir() || kind.is_file())
                    && let Some(name) = entry.file_name().to_str()
                {
                    visit(name, kind.is_dir())?;
                }
            }
        }
        let next = if entries.len() > limit {
            entries.pop_last();
            entries.last_key_value().map(|(name, _)| name.clone())
        } else {
            None
        };
        Ok(Page::Tree {
            entries: entries.into_iter().collect(),
            next,
        })
    }
}

// A valid prefix cannot establish that the rest is text. Stream through the
// checked handle, carrying incomplete scalars across blocks. Retain one page.
fn content(
    file: &mut impl Read,
    size: u64,
    offset: u64,
    limit: usize,
    budget: Budget<'_>,
) -> io::Result<Page> {
    if size > 9_007_199_254_740_991 || offset > size {
        return Err(invalid());
    }
    let mut block = vec![0; 65536];
    let mut page = Vec::with_capacity(limit);
    let mut first_line = 1;
    let mut previous_offset = None;
    let previous_start = offset.saturating_sub(limit as u64);
    let mut carried = 0;
    let mut pos = 0;
    while pos < size {
        budget.check()?;
        let count = (size - pos).min((block.len() - carried) as u64) as usize;
        file.read_exact(&mut block[carried..carried + count])?;
        let end = carried + count;
        let bytes = &block[..end];
        if bytes.contains(&0) {
            return Ok(Page::Binary { size });
        }
        let valid = match str::from_utf8(bytes) {
            Ok(_) => end,
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Ok(Page::Binary { size }),
        };
        let skip = offset.saturating_sub(pos).min(count as u64) as usize;
        // Count each input byte once even when an incomplete UTF-8 sequence
        // crosses a read boundary. Previous pages must begin at a scalar.
        let prefix = &bytes[carried..carried + skip];
        first_line += prefix.iter().filter(|&&b| b == b'\n').count() as u64;
        if previous_offset.is_none() && pos + skip as u64 > previous_start {
            let from = previous_start.saturating_sub(pos) as usize;
            previous_offset = prefix[from..]
                .iter()
                .position(|b| b & 0xc0 != 0x80)
                .map(|i| pos + (from + i) as u64);
        }
        let take = (limit - page.len()).min(count - skip);
        page.extend_from_slice(&bytes[carried + skip..carried + skip + take]);
        block.copy_within(valid..end, 0);
        carried = end - valid;
        pos += count as u64;
    }
    if carried != 0 {
        return Ok(Page::Binary { size });
    }
    if let Err(error) = str::from_utf8(&page) {
        if error.error_len().is_some() {
            return Err(invalid());
        }
        page.truncate(error.valid_up_to());
    }
    let text = String::from_utf8(page).map_err(|_| invalid())?;
    Ok(Page::Text {
        size,
        offset,
        text,
        first_line,
        previous_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_search_stops_at_first_excess_entry() {
        use std::cell::Cell;
        let (fixture, workspace) = super::super::tests::setup("early-stop");
        for i in 0..64 {
            std::fs::write(fixture.0.join(format!("allowed/project/entry-{i}")), b"x").unwrap();
        }
        for remaining in [0, 1] {
            let node = workspace.open_node("", true).unwrap();
            let calls = Cell::new(0);
            let stop = || {
                calls.set(calls.get() + 1);
                calls.get() >= 32
            };
            let budget = Budget {
                start: Instant::now(),
                cancelled: &stop,
            };
            // Excess must be detected before the cancellation checkpoint.
            let result = workspace.tree(&node, "", Listing::Search { remaining }, budget);
            assert!(matches!(result,Err(e) if e.kind()==io::ErrorKind::InvalidInput));
        }
    }

    #[test]
    fn text_page_reports_absolute_lines_and_aligned_previous_offset() {
        let mut text = "a\n文z\nw".as_bytes();
        let budget = Budget {
            start: Instant::now(),
            cancelled: &|| false,
        };
        let page = content(&mut text, 8, 7, 4, budget).unwrap();
        assert!(
            matches!(page,Page::Text {first_line:3,previous_offset:Some(5),text,..} if text=="w")
        );
    }

    #[test]
    fn workspace_pages_stream_with_bounded_reads() {
        struct Large;
        impl Read for Large {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert!(buf.len() <= 65536);
                buf.fill(b'a');
                Ok(buf.len())
            }
        }
        let size = 16 * 1024 * 1024;
        let budget = Budget {
            start: Instant::now(),
            cancelled: &|| false,
        };
        let part = content(&mut Large, size, size - 5, 4, budget).unwrap();
        assert!(matches!(part, Page::Text {text, ..} if text=="aaaa" && text.capacity()<=4));
        let mut short = &b"aaa"[..];
        assert!(
            matches!(content(&mut short, size, 0, 4, budget), Err(e) if e.kind()==io::ErrorKind::UnexpectedEof)
        );
    }
}
