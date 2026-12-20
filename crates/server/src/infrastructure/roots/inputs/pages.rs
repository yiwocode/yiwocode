//! Traverse at most one directory level. Only a bounded page survives the scan.
use super::{Node, Workspace, invalid, valid_path};
use crate::application::login::workspace::{Page, Query, Reader};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    time::{Duration, Instant},
};

fn check_time(start: Instant) -> io::Result<()> {
    if start.elapsed() > Duration::from_secs(2) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

impl Reader for Workspace {
    fn page(&self, query: Query) -> io::Result<Page> {
        let start = Instant::now();
        let (path, directory) = match &query {
            Query::Tree { path, limit, .. } if (1..=100).contains(limit) => (path, true),
            Query::File { path, limit, .. } if (4..=65536).contains(limit) => (path, false),
            _ => return Err(invalid()),
        };
        if !valid_path(&self.root) || !(directory && path.is_empty() || valid_path(path)) {
            return Err(invalid());
        }
        let mut node = self.open_node(path, directory)?;
        let before = node.file.metadata()?;
        let page = match &query {
            Query::Tree { after, limit, .. } => {
                self.tree(&node, path, after.as_deref(), *limit, start)?
            }
            Query::File { offset, limit, .. } => {
                content(&mut node.file, before.len(), *offset, *limit, start)?
            }
        };
        let current = self.open_node(path, directory)?;
        let after = current.file.metadata()?;
        if node.identity != current.identity
            || before.len() != after.len()
            || before.modified()? != after.modified()?
        {
            return Err(invalid());
        }
        check_time(start)?;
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

impl Workspace {
    fn tree(
        &self,
        node: &Node,
        path: &str,
        after: Option<&str>,
        limit: usize,
        start: Instant,
    ) -> io::Result<Page> {
        let mut entries = BTreeMap::<String, bool>::new();
        let mut scanned = 0;
        let mut visit = |name: &str, directory: bool| -> io::Result<()> {
            check_time(start)?;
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
            if valid_path(&child) {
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
                check_time(start)?;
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
                check_time(start)?;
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
    start: Instant,
) -> io::Result<Page> {
    if size > 9_007_199_254_740_991 || offset > size {
        return Err(invalid());
    }
    let mut block = vec![0; 65536];
    let mut page = Vec::with_capacity(limit);
    let mut carried = 0;
    let mut pos = 0;
    while pos < size {
        check_time(start)?;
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
    Ok(Page::Text { size, offset, text })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let part = content(&mut Large, size, size - 5, 4, Instant::now()).unwrap();
        assert!(matches!(part, Page::Text {text, ..} if text=="aaaa" && text.capacity()<=4));
        let mut short = &b"aaa"[..];
        assert!(
            matches!(content(&mut short, size, 0, 4, Instant::now()), Err(e) if e.kind()==io::ErrorKind::UnexpectedEof)
        );
    }
}
