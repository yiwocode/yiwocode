//! Optional private session metadata, kept separate from profiles and prompts.
use super::{Event, Frame, Key, key, tr, wrap};
use crate::tui::screen::{clean, visible};
use crossterm::event::KeyModifiers;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const MAX_CHARS: usize = 128;

#[derive(Default)]
pub(super) struct Title {
    value: String,
    draft: Option<String>,
    rejected: bool,
}

impl Title {
    pub(super) fn for_creation(&self, project: &str) -> String {
        if !self.value.is_empty() {
            return self.value.clone();
        }
        // Leave room for the timestamp under the server's 128-character limit.
        let project: String = project.chars().take(100).collect();
        let now = time::OffsetDateTime::now_utc();
        format!(
            "{project} · {} {:02}:{:02}:{:02} UTC",
            now.date(),
            now.hour(),
            now.minute(),
            now.second()
        )
    }

    pub(super) fn start(&mut self) {
        self.draft = Some(self.value.clone());
        self.rejected = false;
    }

    pub(super) fn editing(&self) -> bool {
        self.draft.is_some()
    }

    pub(super) fn input(&mut self, event: &Event) {
        let Some(draft) = &mut self.draft else { return };
        match key(event) {
            Some(Key::Esc) => self.draft = None,
            Some(Key::Enter) => {
                self.value = draft.trim().into();
                self.draft = None;
            }
            _ => {
                let mut bytes = [0; 4];
                let part: &str = match event {
                    Event::Paste(text) => text,
                    Event::Key(k) if k.code == Key::Backspace => {
                        if let Some((i, _)) = draft.grapheme_indices(true).next_back() {
                            draft.truncate(i);
                        }
                        self.rejected = false;
                        return;
                    }
                    Event::Key(k)
                        if let Key::Char(c) = k.code
                            && (k.modifiers.is_empty() || k.modifiers == KeyModifiers::SHIFT) =>
                    {
                        c.encode_utf8(&mut bytes)
                    }
                    _ => return,
                };
                self.rejected = draft.chars().chain(part.chars()).nth(MAX_CHARS).is_some()
                    || clean(part) != part;
                if !self.rejected {
                    draft.push_str(part);
                }
            }
        }
    }

    pub(super) fn render(&self, frame: &mut Frame) {
        if let Some(draft) = &self.draft {
            let width = frame.width.max(2);
            wrap(
                &mut frame.rows,
                tr(
                    "Session title · Leave blank for project and time",
                    "会话标题 · 留空使用项目和时间",
                ),
                width,
            );
            if self.rejected {
                wrap(
                    &mut frame.rows,
                    tr(
                        "! Input ignored. Use one line of up to 128 printable characters.",
                        "! 未接受输入。请使用单行文本，最多 128 个可打印字符。",
                    ),
                    width,
                );
            }
            wrap(&mut frame.rows, &format!("> {draft}_"), width);
            frame
                .rows
                .drain(..frame.rows.len().saturating_sub(frame.height));
            frame.keys = tr(
                " Enter apply title   Esc cancel ",
                " Enter 应用标题   Esc 取消 ",
            )
            .into();
            return;
        }
        let name = if self.value.is_empty() {
            tr("Automatic · project and time", "自动 · 项目和时间")
        } else {
            &self.value
        };
        let row = ui_format!("  [n] Title   {name}", "  [n] 标题    {name}");
        frame.rows.push(if row.width() > frame.width {
            format!("{}…", visible(&row, frame.width.saturating_sub(1)))
        } else {
            row
        });
    }
}
