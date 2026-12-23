//! Keep the active target, latest output and draft on the same screen.
use super::{Focus, Frame, Key, Room, Snapshot, editor::wrapped, review, rpi, tr, wrap};
use crate::connections::Reading;
use std::{collections::VecDeque, sync::Arc};
use unicode_width::UnicodeWidthStr;

fn label(state: &Snapshot, last: Option<&str>) -> &'static str {
    if let Some(turn) = &state.active_turn {
        return match turn.state.as_str() {
            "accepted" => tr("Accepted", "已受理"),
            "running" => tr("Running", "运行中"),
            "waiting_approval" => tr("Approval pending", "待审批"),
            "waiting_input" => tr("Waiting for input", "等待输入"),
            "cancelling" => tr("Stopping", "正在中断"),
            _ => tr("Outcome unknown", "结果未知"),
        };
    }
    match last {
        Some("turn.interrupted") => tr("Interrupted", "已中断"),
        Some("turn.completed") => tr("Completed", "已完成"),
        Some("turn.failed") => tr("Failed", "失败"),
        Some("dispatch.unknown") => tr("Outcome unknown", "结果未知"),
        _ => tr("Ready", "就绪"),
    }
}

fn clipped(label: &str, width: usize) -> String {
    use crate::tui::screen::visible;
    if label.width() > width && width > 0 {
        format!("{}…", visible(label, width - 1))
    } else {
        visible(label, width)
    }
}

fn rule(label: &str, width: usize) -> String {
    let mut line = format!("─  {label}  ");
    line.push_str(&"─".repeat(width.saturating_sub(line.width())));
    line
}

fn shortcuts(width: usize, active: bool, tools: bool, reading: bool) -> String {
    let mut keys = String::new();
    let mut add = |hint: &str| {
        if keys.width() + hint.width() < width {
            keys.push(' ');
            keys.push_str(hint);
        }
    };
    if !active {
        add(tr("Enter send", "Enter 发送"));
    }
    if reading {
        add(tr("End latest", "End 最新"));
        add(tr("Esc draft", "Esc 返回草稿"));
        add(tr("PgUp/PgDn read", "PgUp/PgDn 翻页"));
    }
    add(tr("Tab actions", "Tab 操作"));
    add(tr("Ctrl+P switch", "Ctrl+P 会话"));
    if !reading {
        add(tr("Ctrl+J newline", "Ctrl+J 换行"));
        add(tr("PgUp read", "PgUp 回看"));
        add(tr("Esc home", "Esc 首页"));
        if tools {
            add(tr("Ctrl+O tools", "Ctrl+O 工具"));
        }
        if !active {
            add(tr("Ctrl+S send", "Ctrl+S 发送"));
        }
    }
    keys
}

impl Room {
    pub(super) fn scroll_output(&mut self, key: Key, through: u64) {
        let editor = &self.coding;
        let page = editor.shown.saturating_sub(1).max(1);
        let next = if key == Key::PageUp {
            editor.start.saturating_sub(page)
        } else {
            editor.start + page
        };
        let reading = if self.position.expanded {
            &mut self.position.tools_reading
        } else {
            &mut self.position.reading
        };
        if key == Key::PageDown && next + editor.shown >= editor.rows.len() {
            *reading = None;
        } else if let Some(line) = editor.rows.get(next) {
            *reading = Some(Reading {
                item: line.item.to_string(),
                row: line.row,
                through: reading.as_ref().map_or(through, |r| r.through),
                offset: line.offset,
            });
        }
    }

    pub(in crate::tui::live) fn render_coding(&mut self, frame: &mut Frame) -> bool {
        let state = self.replay.snapshot();
        let binding = &state.binding;
        let (Some(host), Some(root), Some(model), Some(effort)) = (
            &binding.host,
            &binding.root,
            &binding.model,
            &binding.effort,
        ) else {
            return false;
        };
        let active = state.active_turn.is_some();
        let approval = review::request(state).is_some();
        let status = label(state, self.activity.history.result());
        let target = format!("{} / {}", host.as_str(), root.as_str());
        let id = format!("#{:.6}", self.id());
        let budget = frame
            .setup_heading_width()
            .saturating_sub(status.width() + id.len() + 10);
        let host = clipped(host.as_str(), (budget / 3).max(1));
        let root = clipped(root.as_str(), budget.saturating_sub(host.width() + 6));
        let title = clipped(
            &self.title,
            budget.saturating_sub(host.width() + root.width()),
        );
        frame.title = format!("{status} / {title} {id} / {host} / {root}");
        let width = frame.width.max(5);
        if let Focus::Review(r) = &mut self.coding.focus {
            return r.render(frame, state);
        }
        if matches!(self.coding.focus, Focus::Stale) {
            frame.rows.push(
                tr(
                    "! Turn or request changed. Nothing sent.",
                    "! 轮次或请求已变更。未发送。",
                )
                .into(),
            );
            frame.keys = tr(" Esc return to conversation ", " Esc 返回对话 ").into();
            return false;
        }
        if self.coding.menu() {
            frame.rows.push(tr("Session actions", "会话操作").into());
            wrap(&mut frame.rows, &target, width);
            frame
                .rows
                .push(ui_format!("Session   {}", "会话      {}", self.id()));
            frame.rows.push(ui_format!(
                "Binding   {}",
                "绑定      {}",
                binding.binding_id.as_str()
            ));
            if let Some(turn) = &state.active_turn {
                frame.rows.push(ui_format!(
                    "Turn      {}   {status}",
                    "轮次      {}   {status}",
                    turn.turn_id.as_str()
                ));
            }
            frame.rows.push(String::new());
            if approval {
                frame
                    .rows
                    .push(tr("> a   Review approval", "> a   处理原生审批").into());
            }
            if review::interruptible(state) {
                frame
                    .rows
                    .push(tr("  s   Review interruption", "  s   核对中断目标").into());
            }
            frame
                .rows
                .push(tr("  n   Insert newline", "  n   换行").into());
            if self.saved_drafts() > 0 {
                frame
                    .rows
                    .push(tr("  d   Swap drafts", "  d   切换草稿").into());
            }
            if !rpi(state) {
                frame
                    .rows
                    .push(tr("  o   Tool output and diff", "  o   工具输出与差异").into());
            }
            frame
                .rows
                .push(tr("  v   Review files", "  v   审阅文件").into());
            frame
                .rows
                .push(tr("  r   Refresh session", "  r   核对会话状态").into());
            frame.keys = if active {
                tr(" Esc draft ", " Esc 返回草稿 ")
            } else {
                tr(
                    " Enter send draft   Esc back ",
                    " Enter 发送草稿   Esc 返回 ",
                )
            }
            .into();
            return !active && frame.rows.len() <= frame.height && frame.width >= 40;
        }
        let mut footer = Vec::new();
        if !self.notice.is_empty() {
            wrap(&mut footer, &self.notice, width);
        }
        if self.coding.waiting_to_send {
            wrap(
                &mut footer,
                tr(
                    "Draft kept. Wait for this turn to finish.",
                    "草稿已保留。请等待本轮结束。",
                ),
                width,
            );
        }
        if self.saved_drafts() > 0 {
            footer.push(tr("  Tab → d   Swap drafts", "  Tab → d   切换草稿").into());
        }
        if approval {
            footer.push(
                tr(
                    "! Approval pending   Tab → a to review",
                    "! 待审批   Tab → a 核对操作",
                )
                .into(),
            );
        } else if review::interruptible(state) {
            footer.push(tr("  Tab → s to review interruption", "  Tab → s 核对中断目标").into());
        } else if state
            .active_turn
            .as_ref()
            .is_some_and(|t| t.state.as_str() == "unknown")
        {
            footer.push(
                tr(
                    "! Check files and history. No automatic retry.",
                    "! 请核对文件与历史。不会自动重试。",
                )
                .into(),
            );
        }
        let title = if active {
            tr("Draft only", "仅编辑草稿")
        } else {
            tr("Message", "输入消息")
        };
        let expanded = self.position.expanded;
        let reading = if expanded {
            self.position.tools_reading.as_ref()
        } else {
            self.position.reading.as_ref()
        };
        if let Some(anchor) = reading {
            let count = state.through_seq.saturating_sub(anchor.through);
            footer.push(ui_format!(
                "  Reading   /   {count} new events   /   End latest",
                "  回看中   /   下方 {count} 条新动态   /   End 跳到最新"
            ));
        }
        let profile = if rpi(state) {
            ui_format!(
                "RPi / {} / {} · Text only",
                "RPi / {} / {} · 仅文本",
                model.as_str(),
                effort.as_str()
            )
        } else {
            format!(
                "{} / {} / {}",
                binding.profile_id.as_str(),
                model.as_str(),
                effort.as_str()
            )
        };
        frame.keys = shortcuts(
            frame.width,
            active,
            !rpi(state),
            reading.is_some() || expanded,
        );
        let key = (width, expanded);
        let editor = &mut self.coding;
        if editor.cached != Some(key) {
            editor.rows = history(state, &self.activity.history, &target, width, expanded);
            if editor.rows.len() > ROWS {
                editor.rows.pop_front();
                if let Some(first) = editor.rows.front_mut() {
                    first.text = tr("… Older output omitted", "… 更早的输出已省略").into();
                }
            }
            editor.cached = Some(key);
        }
        let anchor = reading.and_then(|reading| {
            editor.rows.iter().rposition(|line| {
                line.item.as_ref() == reading.item
                    && line.row == reading.row
                    && line.offset <= reading.offset
            })
        });
        if reading.is_some() && anchor.is_none() {
            footer.push(tr("! Older output unavailable", "! 更早的输出已不可用").into());
        }

        // Keep at least one output line and the caret when space is tight.
        let height = frame.height;
        let (mut draft, mut focus) =
            self.draft_rows(width, height.saturating_sub(footer.len() + 3).clamp(1, 4));
        if self.draft.is_empty() {
            draft[focus].push_str(tr(
                " Type a message or / to find actions",
                " 输入消息，/ 查找操作",
            ));
        }
        if width >= 117 && height >= 32 && draft.len() < 3 {
            draft.insert(0, String::new());
            draft.resize(3, String::new());
            focus += 1;
        }
        footer.truncate(height.saturating_sub(draft.len() + 1));
        let hints = footer.len();
        if height > hints + draft.len() + 1 {
            footer.push(rule(title, width));
        }
        let caret_row = footer.len() + focus;
        footer.extend(draft);
        if height > footer.len() + 1 {
            footer.push(rule(&profile, width));
        }
        let editor = &mut self.coding;
        let available = height.saturating_sub(footer.len());
        editor.editor_start = available + hints;
        editor.caret_row = available + caret_row;
        editor.shown = available;
        editor.start = if reading.is_some() {
            anchor.unwrap_or_default()
        } else {
            editor.rows.len().saturating_sub(available)
        };
        frame.rows.extend(
            editor
                .rows
                .iter()
                .skip(editor.start)
                .take(available)
                .map(|line| line.text.clone()),
        );
        frame.rows.resize(available, String::new());
        frame.rows.extend(footer);
        false
    }
}

// Keep only bounded rendered text. A saved reading position contains identifiers
// and offsets only, so restoring it always uses the new authorized projection.
const ROWS: usize = 8192;
pub(super) type Rows = VecDeque<Line>;

pub(super) struct Line {
    item: Arc<str>,
    // Sender, message and spacer use 0..=2. Tool snippets follow them.
    row: usize,
    offset: usize,
    text: String,
}

fn push(rows: &mut Rows, line: Line) {
    // One overflow row signals truncation without repeatedly allocating a notice.
    if rows.len() > ROWS {
        rows.pop_front();
    }
    rows.push_back(line);
}

fn lines(rows: &mut Rows, item: &str, row: usize, text: &str, width: usize) {
    let item: Arc<str> = item.into();
    for range in wrapped(text, width) {
        push(
            rows,
            Line {
                item: item.clone(),
                row,
                offset: range.start,
                // Even a single combining sequence can be arbitrarily long.
                text: if range.len() > width * ROWS {
                    tr("… Oversized row omitted", "… 过长的行已省略").into()
                } else {
                    text[range].to_owned()
                },
            },
        );
    }
}

fn history(
    state: &Snapshot,
    log: &super::history::History,
    target: &str,
    width: usize,
    expanded: bool,
) -> Rows {
    let mut rows = Rows::new();
    if expanded {
        lines(
            &mut rows,
            "",
            0,
            tr("Recent tools and diff", "最近的工具与差异"),
            width,
        );
        for (index, (turn, text)) in log.tools().enumerate() {
            lines(&mut rows, turn, index, text, width);
        }
        return rows;
    }
    let mut items = state
        .recent_items
        .iter()
        .chain(&state.open_items)
        .peekable();
    if items.peek().is_none() && state.through_seq == 0 {
        let help = if rpi(state) {
            tr(
                "  Ask a question. Text only · No tools.",
                "  输入问题。仅文本 · 无工具。",
            )
        } else {
            tr(
                "  Type a question or describe a change.",
                "  输入问题或描述希望修改的内容。",
            )
        };
        let intro = [
            tr("New session   /   Private", "新会话   /   仅自己可见"),
            "",
            &ui_format!("  Workspace   {target}", "  工作树      {target}"),
            help,
            tr("  No task has been sent.", "  未发送任务。"),
            "",
            tr("  /   Search actions", "  /   查找操作"),
            tr("  Tab   Open menu", "  Tab   打开菜单"),
        ];
        for (index, text) in intro.into_iter().enumerate() {
            lines(&mut rows, "", index, text, width);
        }
    }
    while let Some(item) = items.next() {
        let id = item.item_id.as_str();
        let user = item.role.as_ref().is_some_and(|r| r.as_str() == "user");
        let sender = if user {
            tr("You", "你")
        } else if rpi(state) {
            "RPi"
        } else {
            "Codex"
        };
        lines(&mut rows, id, 0, sender, width);
        if user {
            lines(&mut rows, id, 1, &item.text, width);
        }
        if items.peek().is_none_or(|next| next.turn_id != item.turn_id) {
            let mut output = Rows::new();
            for (index, (_, text)) in log
                .tools()
                .filter(|(turn, _)| *turn == item.turn_id.as_str())
                .enumerate()
            {
                lines(&mut output, id, index + 3, text, width - 2);
            }
            let tail = output.len().saturating_sub(7);
            for mut line in output.into_iter().skip(tail) {
                line.text.insert_str(0, "  ");
                push(&mut rows, line);
            }
        }
        if !user {
            lines(&mut rows, id, 1, &item.text, width);
        }
        lines(&mut rows, id, 2, "", width);
    }
    rows
}
