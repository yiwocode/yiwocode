//! The cursor and selection are logical line indices, independent of width.
use super::{Error, Page, Position, Query, count};
use crate::presentation::text as tr;
use crate::{review::File, tui::Frame};
use crossterm::style::Color;

pub(super) fn content(page: &Page) -> Option<&str> {
    match page {
        Page::File(File::Text { text, .. }) => Some(text.as_str()),
        Page::Diff(diff) => diff.patch.as_deref(),
        _ => None,
    }
}
fn shade(line: &str, diff: bool) -> Option<Color> {
    if diff {
        return match line.as_bytes().first() {
            Some(b'+') => Some(Color::Green),
            Some(b'-') => Some(Color::Red),
            Some(b'@') => Some(Color::Cyan),
            _ => None,
        };
    }
    let code = line.trim_start();
    if code.starts_with("//") || code.starts_with('#') {
        return Some(Color::DarkGrey);
    }
    matches!(
        code.split_whitespace().next(),
        Some(
            "pub"
                | "fn"
                | "let"
                | "def"
                | "class"
                | "const"
                | "import"
                | "function"
                | "return"
                | "use"
                | "struct"
                | "enum"
                | "impl"
                | "async"
                | "export"
        )
    )
    .then_some(Color::Cyan)
}

impl Position {
    fn heading(&self, page: &Page) -> String {
        match page {
            Page::Tree(_) => ui_format!("Workspace files  /{}", "工作区文件  /{}", self.folder()),
            Page::Search(_) => ui_format!("Search results  /{}", "搜索结果  /{}", self.folder()),
            Page::Changes(_) => tr("Change evidence", "变更证据").into(),
            Page::Status(status) => ui_format!(
                "Git changes  {}",
                "Git 变更  {}",
                status.branch.as_deref().unwrap_or("HEAD")
            ),
            Page::File(File::Binary { size }) => {
                ui_format!("Binary  {size} bytes", "二进制  {size} 字节")
            }
            Page::File(File::Text { offset, size, .. }) => {
                ui_format!("Text  byte {offset}/{size}", "文本  字节 {offset}/{size}")
            }
            Page::Diff(diff) => format!(
                "{}  {}  {}",
                if diff.binary { "Binary" } else { "Diff" },
                diff.scope,
                diff.path
            ),
        }
    }
    fn label(&self, page: &Page, n: usize) -> Option<String> {
        Some(match page {
            Page::Tree(list) => {
                let entry = list.items.get(n)?;
                format!(
                    "{}{}",
                    entry.name,
                    if entry.kind == "directory" { "/" } else { "" }
                )
            }
            Page::Search(list) => {
                let hit = list.items.get(n)?;
                format!("{}  byte {}", hit.path, hit.offset)
            }
            Page::Changes(list) => {
                let e = list.items.get(n)?;
                format!(
                    "#{} {}{} {}  {}  {}",
                    e.seq,
                    e.source,
                    if e.fixture { " (fixture)" } else { "" },
                    e.path,
                    e.evidence.join("+"),
                    e.binding_id.as_deref().unwrap_or("")
                )
            }
            Page::Status(status) => {
                let (item, scope) = if let Some(item) = status.staged.get(n) {
                    (item, "staged")
                } else {
                    (
                        status.changes.get(n.checked_sub(status.staged.len())?)?,
                        "worktree",
                    )
                };
                let old = item
                    .original_path
                    .as_deref()
                    .map(|p| format!("{p} -> "))
                    .unwrap_or_default();
                format!("{scope} {} {old}{}", item.change, item.path)
            }
            Page::File(_) | Page::Diff(_) => match &self.query {
                Query::Read { path, .. } | Query::Diff { path, .. } => path.clone(),
                _ => return None,
            },
        })
    }
    pub(super) fn render(
        &self,
        page: &Page,
        search: Option<&str>,
        notice: Option<&str>,
        session: bool,
        root: Option<&str>,
        branch: Option<&str>,
    ) -> Result<usize, Error> {
        let mut frame = Frame::new()?;
        let height = frame.height.clamp(1, 128);
        let len = count(page);
        frame.title = self.heading(page);
        if let Some(root) = root {
            use crate::tui::screen::visible;
            let root = visible(root, frame.setup_heading_width() / 4);
            frame.title = if matches!(page, Page::Diff(_)) {
                let label = visible(branch.unwrap_or("HEAD"), frame.setup_heading_width() / 4);
                format!("{root} · {label} / {}", frame.title)
            } else {
                format!("{root} / {}", frame.title)
            };
        }
        frame.keys = if let Some(query) = search {
            ui_format!(" Search /{query}", " 搜索 /{query}")
        } else if let Some(message) = notice {
            message.to_owned()
        } else if let Some(anchor) = self.anchor {
            ui_format!(
                " Selected {}   v clear",
                " 已选择 {}   v 清除",
                anchor.abs_diff(self.index) + 1
            )
        } else {
            let action = if content(page).is_some() {
                tr("v select", "v 选择")
            } else {
                tr("Enter open", "Enter 打开")
            };
            let next = if self.next(page).is_some() {
                tr(" n next", " n 下一页")
            } else {
                ""
            };
            let evidence = if session {
                tr(" c evidence", " c 证据")
            } else {
                ""
            };
            let keys = if frame.width < 95 {
                tr(
                    "Esc close / find g git BS back h/l pan",
                    "Esc 关闭 / 搜索 g Git 退格返回 h/l 平移",
                )
            } else {
                tr(
                    "Esc close  / find  g git  Backspace back  h/l pan  0 root",
                    "Esc 关闭  / 搜索  g Git  Backspace 返回  h/l 平移  0 根目录",
                )
            };
            format!(
                " {action}{next}{evidence} {keys}  {}/{}",
                (self.index + 1).min(len),
                len
            )
        };
        if len == 0 {
            frame.rows.push(tr("No entries", "无条目").into())
        }
        let start = self
            .index
            .saturating_sub(height / 2)
            .min(len.saturating_sub(height));
        let mut lines = content(page).map(|s| s.lines().skip(start));
        let mut marks = Vec::new();
        for n in start..len.min(start + height) {
            let label;
            let (text, color) = if let Some(lines) = &mut lines {
                let line = lines.next().unwrap_or_default();
                (line, shade(line, matches!(page, Page::Diff(_))))
            } else {
                label = self.label(page, n).ok_or(Error::Protocol)?;
                (label.as_str(), None)
            };
            let selected = self
                .anchor
                .is_some_and(|a| (a.min(self.index)..=a.max(self.index)).contains(&n));
            let prefix = if n == self.index { "> " } else { "  " };
            let visible: String = text
                .chars()
                .skip(self.column)
                .take((frame.width + 32).min(4096))
                .collect();
            frame.rows.push(format!("{prefix}{visible}"));
            marks.push((color, selected));
        }
        frame.draw_review(&marks)?;
        Ok(height)
    }
}

#[test]
fn highlight_diff_and_source() {
    assert_eq!(shade("+line", true), Some(Color::Green));
    assert_eq!(shade("-line", true), Some(Color::Red));
    assert_eq!(shade(" fn main()", false), Some(Color::Cyan));
}
