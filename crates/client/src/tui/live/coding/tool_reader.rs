//! Read raw logical lines without wrapping. Save only a cursor and re-resolve
//! the selected tool against every fresh, authorized projection.
use super::{
    Command, Editor, Frame, Key,
    history::{Entry, History},
    tr,
};
use crate::tui::screen::{clean, visible};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Reader {
    seq: Option<u64>,
    row: Option<usize>,
    column: usize,
    step: usize,
    height: usize,
}

fn outputs(history: &History) -> impl DoubleEndedIterator<Item = u64> + '_ {
    history.entries.iter().filter_map(|entry| match entry {
        Entry::Tool { seq, text, .. } if !text.is_empty() => Some(*seq),
        _ => None,
    })
}

impl Reader {
    pub(super) fn open(editor: &Editor, history: &History) -> Self {
        let mut tools = editor
            .rows
            .iter()
            .skip(editor.start)
            .take(editor.shown)
            .filter_map(|line| {
                let seq = line.item.strip_prefix("tool:")?.parse::<u64>().ok()?;
                Some((seq, line.offset))
            })
            .filter(|(id, _)| outputs(history).any(|seq| seq == *id));
        let seq = tools
            .clone()
            .find(|(_, offset)| *offset > 0)
            .or_else(|| tools.next())
            .map(|(seq, _)| seq)
            .or_else(|| outputs(history).next_back());
        Self {
            seq,
            ..Self::default()
        }
    }

    pub(super) fn input(&mut self, key: Key, history: &History) -> Command {
        let row = self.row.unwrap_or_default();
        match key {
            Key::Esc | Key::F(2) => return Command::Back,
            Key::Up | Key::Char('k') => self.row = Some(row.saturating_sub(1)),
            Key::Down | Key::Char('j') => self.row = Some(row + 1),
            Key::PageUp => self.row = Some(row.saturating_sub(self.height)),
            Key::PageDown => self.row = Some(row + self.height),
            Key::Left => self.column = self.column.saturating_sub(self.step),
            Key::Right => self.column = self.column.saturating_add(self.step),
            Key::Home => self.column = 0,
            Key::End => self.column = usize::MAX,
            Key::Char('n' | 'p') => {
                self.seq = if key == Key::Char('n') {
                    outputs(history)
                        .find(|s| Some(*s) > self.seq)
                        .or_else(|| outputs(history).next())
                } else {
                    outputs(history)
                        .rev()
                        .find(|s| Some(*s) < self.seq)
                        .or_else(|| outputs(history).next_back())
                };
                self.row = None;
                self.column = 0;
            }
            _ => (),
        }
        Command::Stay
    }

    pub(super) fn render(&mut self, frame: &mut Frame, history: &History) -> bool {
        frame.title = tr("Tool output · Read only", "工具输出 · 只读").into();
        frame.keys = tr(
            " Esc back  ← → pan  ↑ ↓ line  PgUp/PgDn scroll  n/p tool",
            " Esc 返回  ← → 平移  ↑ ↓ 选行  PgUp/PgDn 翻页  n/p 切换工具",
        )
        .into();
        let Some(Entry::Tool {
            text,
            name,
            result,
            truncated,
            ..
        }) = history
            .entries
            .iter()
            .find(|entry| matches!(entry,Entry::Tool{seq,..} if Some(*seq)==self.seq))
        else {
            frame
                .rows
                .push(tr("Tool output unavailable", "工具输出不可用").into());
            return false;
        };
        let width = frame.width.saturating_sub(4).max(2);
        self.step = (width / 2).max(1);
        self.height = frame.height.saturating_sub(1).max(1);
        let lines: Vec<_> = text.lines().collect();
        let Some(last) = lines.len().checked_sub(1) else {
            return false;
        };
        let row = (*self.row.get_or_insert_with(|| {
            lines
                .iter()
                .position(|l| l.width() > width)
                .unwrap_or_default()
        }))
        .min(last);
        self.row = Some(row);
        let length = clean(lines[row]).graphemes(true).count();
        self.column = self.column.min(length.saturating_sub(self.step));
        let name = name.as_deref().unwrap_or(tr("Tool", "工具"));
        let status = result.as_deref().unwrap_or_default();
        let clipped = if *truncated {
            tr(" · Output truncated", " · 输出已截断")
        } else {
            ""
        };
        let line = row + 1;
        let column = self.column + 1;
        let total = lines.len();
        frame.rows.push(ui_format!(
            "Line {line}/{total} · Col {column} · {name} {status}{clipped}",
            "第 {line}/{total} 行 · 第 {column} 列 · {name} {status}{clipped}"
        ));
        let start = row
            .saturating_sub(self.height / 2)
            .min(total.saturating_sub(self.height));
        for (index, raw) in lines.iter().enumerate().skip(start).take(self.height) {
            let marker = if index == row { "> " } else { "  " };
            let left = if self.column > 0 { "‹" } else { " " };
            let tail: String = clean(raw).graphemes(true).skip(self.column).collect();
            let right = if tail.width() > width { "›" } else { "" };
            frame
                .rows
                .push(format!("{marker}{left}{}{right}", visible(&tail, width)));
        }
        false
    }
}
