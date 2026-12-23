//! Bounded, bottom-aligned result window above the current draft.
use super::{Filter, Frame, PAGE_SIZE, Row, Switcher, tr};
use crate::tui::screen::visible;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn column(text: &str, width: usize) -> String {
    let mut result = if text.width() > width && width > 0 {
        format!("{}…", visible(text, width - 1))
    } else {
        visible(text, width)
    };
    result.push_str(&" ".repeat(width.saturating_sub(result.width())));
    result
}

impl Row {
    fn status(&self) -> String {
        let phase = match self.session.activity.as_deref() {
            Some("waiting_approval") => tr("Approval", "待审批"),
            Some("waiting_input") => tr("Input needed", "待回答"),
            Some("cancelling") => tr("Stopping", "正在中断"),
            _ if self.phase() == Some(Filter::Running) => tr("Running", "运行中"),
            Some(_) => tr("Check result", "核对结果"),
            None if self.session.state == "archived" => tr("Archived", "已归档"),
            None if !self.session.editable() => tr("View only", "只读"),
            None if self.current => "",
            None => tr("Ready", "就绪"),
        };
        let mut parts = vec![phase];
        if self.current {
            parts.push(tr("Current", "当前"));
        }
        if self.unread {
            parts.push(tr("Unread", "未读"));
        }
        if self.draft {
            parts.push(tr("Draft", "草稿"));
        }
        parts.join(" ").trim().to_owned()
    }

    fn line(&self, width: usize, status_width: usize) -> String {
        let available = width.saturating_sub(status_width + 1);
        let project = if available >= 28 {
            (available / 4).min(20)
        } else {
            0
        };
        let branch = if available >= 37 {
            (available / 4).min(24)
        } else {
            0
        };
        let mut title = available.saturating_sub(project + branch);
        let mut result = String::new();
        if project > 0 {
            result.push_str(&column(&self.project, project - 1));
            result.push(' ');
        }
        if !self.tag.is_empty() {
            result.push_str(&self.tag);
            result.push(' ');
            title = title.saturating_sub(self.tag.len() + 1);
        }
        result.push_str(&column(&self.session.title, title));
        result.push(' ');
        if branch > 0 {
            result.push_str(&column(&self.branch, branch - 1));
            result.push(' ');
        }
        result.push_str(&self.status());
        visible(&result, width)
    }
}

impl Switcher {
    fn heading(&self, width: usize) -> String {
        let filter = match self.filter {
            Filter::All => tr("All", "全部"),
            Filter::Running => tr("Running", "运行中"),
            Filter::Requests => tr("Requests", "待办"),
            Filter::Unread => tr("Unread", "未读"),
        };
        let title = if width >= 58 {
            tr("Switch session", "切换会话")
        } else {
            tr("Switch", "切换")
        };
        let count = self.matches.len();
        let prefix = format!("─  {title}  [{filter} {count}]  / ");
        let search = if self.query.is_empty() {
            tr("Type title, project or branch", "输入标题、项目或分支筛选")
        } else {
            let mut remaining = width.saturating_sub(prefix.width() + 1);
            let mut start = self.query.len();
            for (i, glyph) in self.query.grapheme_indices(true).rev() {
                let Some(next) = remaining.checked_sub(glyph.width()) else {
                    break;
                };
                remaining = next;
                start = i;
            }
            &self.query[start..]
        };
        let caret = if self.query.is_empty() { "" } else { "▏" };
        visible(&format!("{prefix}{search}{caret}"), width)
    }

    pub(in crate::tui) fn render(&self, frame: &mut Frame) {
        let width = frame.width;
        frame.keys = if width >= 60 {
            tr(
                " ↑/↓ select   Enter switch   Tab filter   Ctrl+N new   Esc back",
                " 上/下 选择   Enter 切换   Tab 筛选   Ctrl+N 新建   Esc 返回",
            )
        } else {
            tr(
                " ↑↓ Enter switch  Tab filter  Esc back",
                " 上下 Enter 切换  Tab 筛选  Esc 返回",
            )
        }
        .into();
        if frame.height == 0 {
            return;
        }
        frame.rows.push(self.heading(width));
        let notice = if self.count() == 0 {
            Some(tr(
                "No match. Change search or filter.",
                "无匹配项，请更换关键词或筛选条件。",
            ))
        } else if self.selected.is_none() {
            Some(tr(
                "List changed. Use ↑/↓ to select.",
                "列表已更新，请按上下键重新选择。",
            ))
        } else {
            None
        };
        if let Some(notice) = notice
            && frame.rows.len() < frame.height
        {
            frame.rows.push(visible(notice, width));
        }
        if self.partial && !self.query.trim().is_empty() && frame.rows.len() + 1 < frame.height {
            frame.rows.push(visible(
                tr(
                    "Some branches unavailable. Search by title or project.",
                    "部分分支不可用，请按标题或项目查找。",
                ),
                width,
            ));
        }
        let capacity = frame.height.saturating_sub(frame.rows.len()).min(PAGE_SIZE);
        let start = (self.selected.unwrap_or(0) + 1).saturating_sub(capacity);
        let end = (start + capacity).min(self.count());
        let rows = self
            .matches
            .iter()
            .skip(start)
            .take(capacity)
            .map(|&i| &self.rows[i]);
        let status = rows
            .map(|row| row.status().width())
            .max()
            .unwrap_or_default()
            .min(width / 2);
        for i in start..end {
            let mark = if self.selected == Some(i) { "> " } else { "  " };
            let content = match self.matches.get(i) {
                Some(&index) => self.rows[index].line(width.saturating_sub(2), status),
                None => tr("+ New session", "+ 新建会话").into(),
            };
            frame.rows.push(visible(&format!("{mark}{content}"), width));
        }
    }
}
