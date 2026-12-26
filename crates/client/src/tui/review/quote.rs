//! Bind a displayed file or matching Git postimage to the active room.
//! Never pass deleted text, display escapes or patch headers as source.
use super::{Access, Error, Page, Panel, Position, Query};
use crate::{
    inputs::{
        Room,
        composer::{Item, Source},
    },
    review::File,
};

pub(super) struct Pin {
    pub(super) replacing: bool,
    item: Item,
    numbers: Option<Vec<Option<usize>>>,
}

impl Pin {
    pub(super) fn version(&self) -> &str {
        match &self.item.source {
            Source::Project { version, .. } => &version[..8],
            Source::Device { .. } => "",
        }
    }
    pub(super) fn number(&self, index: usize) -> Option<usize> {
        match &self.numbers {
            Some(lines) => lines.get(index).copied().flatten(),
            None => Some(index + 1),
        }
    }
    fn selected(&self, position: &Position) -> Option<Item> {
        let a = position.anchor.unwrap_or(position.index);
        let low = a.min(position.index);
        let high = a.max(position.index);
        let start = self.number(low)?;
        let end = self.number(high)?;
        if (low..=high).any(|i| self.number(i) != Some(start + i - low)) {
            return None;
        }
        let mut item = self.item.clone();
        let Source::Project { lines, .. } = &mut item.source else {
            return None;
        };
        *lines = Some((start, end));
        Some(item)
    }
}

fn numbers(patch: &str, content: &str, blob: &str) -> Option<Vec<Option<usize>>> {
    let oid = patch
        .lines()
        .take_while(|s| !s.starts_with("@@ "))
        .find_map(|s| s.strip_prefix("index "))?
        .split_whitespace()
        .next()?
        .split_once("..")?
        .1;
    if oid.len() < 7 || !blob.starts_with(oid) {
        return None;
    }
    let file: Vec<_> = content.lines().collect();
    let mut line = 0usize;
    let mut remaining = 0usize;
    let mut rows = Vec::new();
    for row in patch.lines() {
        let mut number = None;
        if row.starts_with("@@ -") {
            let range = row.split_whitespace().nth(2)?.strip_prefix('+')?;
            let (first, count) = range.split_once(',').unwrap_or((range, "1"));
            line = first.parse().ok()?;
            remaining = count.parse().ok()?;
        } else if remaining > 0 && row.starts_with(['+', ' ']) {
            if file.get(line.checked_sub(1)?)? != &row.get(1..)? {
                return None;
            }
            number = Some(line);
            line += 1;
            remaining -= 1;
        }
        rows.push(number);
    }
    rows.iter().any(Option::is_some).then_some(rows)
}

pub(super) fn reports(panel: &Panel) -> bool {
    enabled(panel)
        || matches!(panel,Panel::Room(room) if room.coding() && room.snapshot().binding.provider.as_ref().is_some_and(|p|matches!(p.as_str(),"agy"|"grok")))
}

pub(super) fn enabled(panel: &Panel) -> bool {
    matches!(panel,Panel::Room(room) if room.coding() && room.snapshot().binding.provider.as_ref().is_some_and(|p|matches!(p.as_str(),"codex"|"claude"|"pi"|"rpi")))
}

impl Access<'_> {
    async fn pin(
        &self,
        panel: &Panel,
        position: &mut Position,
        page: &mut Page,
    ) -> Result<Option<Pin>, Error> {
        let Panel::Room(room) = panel else {
            return Ok(None);
        };
        let path = match (&position.query, &*page) {
            (
                Query::Read { path, .. },
                Page::File(File::Text {
                    size: 1..=262144, ..
                }),
            ) => path,
            (_, Page::Diff(d)) if d.patch.is_some() => &d.path,
            _ => return Ok(None),
        };
        let access = Room {
            state: room.snapshot(),
            wire: self.wire,
            token: self.token,
        };
        let result = access.review_source(path).await;
        self.verify().await?;
        let (item, text, blob) = match result {
            Ok(data) => data,
            Err(Error::Status(400 | 404 | 413 | 422) | Error::Conflict | Error::RateLimited) => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let numbers = match page {
            Page::File(File::Text {
                size,
                offset,
                text: shown,
                next_offset,
            }) => {
                let start = usize::try_from(*offset).map_err(|_| Error::Protocol)?;
                let Some(prefix) = text.get(..start) else {
                    return Ok(None);
                };
                if *size != text.len() as u64 || !text[start..].starts_with(shown.as_str()) {
                    return Ok(None);
                }
                position.index = prefix.bytes().filter(|b| *b == b'\n').count();
                position.query = Query::Read {
                    path: item.path.clone(),
                    offset: 0,
                };
                *offset = 0;
                *shown = text;
                *next_offset = None;
                None
            }
            Page::Diff(diff) => {
                let Some(mapped) = diff.patch.as_deref().and_then(|p| numbers(p, &text, &blob))
                else {
                    return Ok(None);
                };
                Some(mapped)
            }
            _ => return Ok(None),
        };
        Ok(Some(Pin {
            replacing: room.has_reference(&item.path),
            item,
            numbers,
        }))
    }

    pub(super) async fn bind(
        &self,
        panel: &Panel,
        position: &mut Position,
        page: &mut Page,
    ) -> Result<(), Error> {
        position.quote = None;
        position.reports = reports(panel);
        if enabled(panel) {
            position.quote = self.pin(panel, position, page).await?;
        }
        if position.reports {
            position.overview = self.overview(position, page).await?;
            if position.index == 0
                && let Page::Diff(diff) = page
                && !diff.report.is_empty()
                && let Some(patch) = &diff.patch
            {
                position.index = patch
                    .lines()
                    .position(|line| line.starts_with('+') && !line.starts_with("+++ "))
                    .unwrap_or(0);
            }
        }
        Ok(())
    }

    pub(super) async fn quote(&self, panel: &mut Panel, position: &Position) -> Result<(), Error> {
        let Panel::Room(room) = panel else {
            return Err(Error::Denied);
        };
        let item = position
            .quote
            .as_ref()
            .and_then(|pin| pin.selected(position))
            .ok_or(Error::FileUsage)?;
        let mut ctx = room.quote_context().clone();
        ctx.items.retain(|p| p.device() || p.path != item.path);
        let access = Room {
            state: room.snapshot(),
            wire: self.wire,
            token: self.token,
        };
        access
            .verify_references(std::slice::from_ref(&item))
            .await?;
        ctx.push(item)?;
        if ctx.audience.is_none() {
            ctx.audience = Some(access.audience().await?);
        }
        self.verify().await?;
        *room.quote_context() = ctx;
        Ok(())
    }
}

#[test]
fn hunk_destinations_exclude_removals_metadata_and_mismatched_bytes() {
    let patch =
        "index aaaaaaa..bbbbbbb 100644\n@@ -1,2 +1,2 @@\n 头\n-old\n+new\n@@ -4 +4 @@\n+last\n";
    let content = "头\nnew\n\nlast";
    let oid = "b".repeat(40);
    assert_eq!(
        numbers(patch, content, &oid).unwrap(),
        [None, None, Some(1), None, Some(2), None, Some(4)]
    );
    assert!(numbers(patch, content, "aaaaaaa").is_none());
    assert!(numbers(patch, "changed", &oid).is_none());
}
