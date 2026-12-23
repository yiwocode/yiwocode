//! Grapheme-safe editing and wrapping. Saved offsets are byte positions in the
//! original text so they survive terminal resizes and reflow.
use super::{Key, Room, tr};
use crate::tui::screen::clean;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Hidden direction controls become visible replacement characters at paint time.
fn cells(cluster: &str) -> usize {
    match cluster.width() {
        0 => clean(cluster).width(),
        n => n,
    }
}

pub(super) fn wrapped(text: &str, width: usize) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut clusters = text.grapheme_indices(true).peekable();
    let mut start = Some(0);
    std::iter::from_fn(move || {
        let from = start.take()?;
        let mut columns = 0;
        while let Some(&(index, cluster)) = clusters.peek() {
            if matches!(cluster, "\n" | "\r\n") {
                clusters.next();
                start = Some(index + cluster.len());
                return Some(from..index);
            }
            columns += cells(cluster);
            if columns > width && index > from {
                start = Some(index);
                return Some(from..index);
            }
            clusters.next();
        }
        Some(from..text.len())
    })
}

// Insertions and deletions can join clusters on opposite sides of the edit.
fn boundary(text: &str, offset: usize) -> usize {
    if offset >= text.len() {
        return text.len();
    }
    text.grapheme_indices(true)
        .find(|(index, _)| *index >= offset)
        .map_or(text.len(), |(index, _)| index)
}

fn previous(text: &str, at: usize) -> usize {
    text[..at]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

fn next(text: &str, at: usize) -> usize {
    at + text[at..].graphemes(true).next().map_or(0, str::len)
}

struct Layout {
    rows: Vec<Range<usize>>,
    current: usize,
}

impl Layout {
    fn new(text: &str, caret: usize, width: usize) -> Self {
        // Reserve two columns for focus and one for the visible caret.
        let rows: Vec<_> = wrapped(text, width.saturating_sub(3).max(2)).collect();
        let current = rows.partition_point(|line| line.start <= caret) - 1;
        Self { rows, current }
    }

    fn move_to(&self, text: &str, at: usize, key: Key) -> usize {
        let here = &self.rows[self.current];
        let row = match key {
            Key::Home => return here.start,
            Key::End => self.current,
            Key::Up if self.current > 0 => self.current - 1,
            Key::Down if self.current + 1 < self.rows.len() => self.current + 1,
            _ => return at,
        };
        let line = &self.rows[row];
        let column: usize = text[here.start..at].graphemes(true).map(cells).sum();
        let mut x = 0;
        for (index, cluster) in text[line.clone()].grapheme_indices(true) {
            x += cells(cluster);
            if key != Key::End && x > column {
                return line.start + index;
            }
        }
        // The end of a soft-wrapped row belongs to the following row.
        if self
            .rows
            .get(row + 1)
            .is_some_and(|next| next.start == line.end)
        {
            previous(text, line.end)
        } else {
            line.end
        }
    }
}

impl Room {
    pub(super) fn caret(&self) -> usize {
        self.position
            .caret
            .map_or(self.draft.len(), |at| boundary(&self.draft, at))
    }

    pub(super) fn insert_coding(&mut self, text: &str) {
        if self.draft.len() + text.len() > 8192 {
            self.coding.size_hint = Some(tr("Draft limit reached", "已达草稿长度上限"));
            return;
        }
        let at = self.caret();
        self.draft.insert_str(at, text);
        self.position.caret = Some(boundary(&self.draft, at + text.len()));
    }

    pub(super) fn move_or_delete(&mut self, key: Key) {
        let at = self.caret();
        let updated = match key {
            Key::Left => previous(&self.draft, at),
            Key::Right => next(&self.draft, at),
            Key::Backspace | Key::Delete => {
                let range = if key == Key::Backspace {
                    previous(&self.draft, at)..at
                } else {
                    at..next(&self.draft, at)
                };
                let start = range.start;
                self.draft.replace_range(range, "");
                boundary(&self.draft, start)
            }
            _ => {
                let width = self.coding.cached.map_or(77, |(width, _)| width);
                Layout::new(&self.draft, at, width).move_to(&self.draft, at, key)
            }
        };
        self.position.caret = Some(updated);
    }

    pub(super) fn draft_rows(&self, width: usize, height: usize) -> (Vec<String>, usize) {
        let at = self.caret();
        let layout = Layout::new(&self.draft, at, width);
        let start = (layout.current + 1).saturating_sub(height);
        let rows = layout
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, line)| {
                if index == layout.current {
                    format!(
                        "> {}▏{}",
                        &self.draft[line.start..at],
                        &self.draft[at..line.end]
                    )
                } else {
                    format!("  {}", &self.draft[line.clone()])
                }
            })
            .collect();
        (rows, layout.current - start)
    }
}
