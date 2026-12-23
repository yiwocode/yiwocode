//! Keep the active target, latest output and draft on the same screen.
use super::{Focus, Frame, Room, Snapshot, review, rpi, tr, wrap};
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

fn rule(label: &str, width: usize) -> String {
    let mut line = format!("─  {label}  ");
    line.push_str(&"─".repeat(width.saturating_sub(line.width())));
    line
}

fn lines(rows: &mut Vec<String>, text: &str, width: usize) {
    for line in text.split('\n') {
        if rows.len() >= ROWS * 2 {
            rows.drain(..rows.len() - ROWS);
        }
        // Bound each temporary allocation even on a multi-megabyte line.
        if line.len() > ROWS * width {
            let start = line.ceil_char_boundary(line.len() - ROWS * width);
            wrap(rows, &line[start..], width);
        } else {
            wrap(rows, line, width);
        }
    }
    if rows.len() > ROWS {
        rows.drain(..rows.len() - ROWS);
        rows[0] = tr("… Older output omitted", "… 更早的输出已省略").into();
    }
}

impl Room {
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
        frame.title = format!("{status}   /   {:.8}   /   {target}", self.id());
        let width = frame.width.max(4);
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
        footer.push(rule(title, width));
        let mut draft = Vec::new();
        lines(&mut draft, &format!("{}▏", self.draft), width - 2);
        let skip = draft.len().saturating_sub(4);
        footer.extend(draft.into_iter().skip(skip).map(|row| format!("> {row}")));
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
        wrap(&mut footer, &rule(&profile, width), width);
        frame.keys = if rpi(state) && active {
            tr(
                " Tab actions   PgUp read   Esc home ",
                " Tab 操作   PgUp 回看   Esc 首页 ",
            )
        } else if rpi(state) {
            tr(
                " Enter send  Ctrl+J newline  Tab actions  PgUp read  Esc home",
                " Enter 发送   Ctrl+J 换行   Tab 操作   PgUp 回看   Esc 首页",
            )
        } else if active {
            tr(
                " Tab actions   Ctrl+O tools   PgUp read   Esc home ",
                " Tab 操作   Ctrl+O 工具   PgUp 回看   Esc 首页 ",
            )
        } else {
            tr(
                " Enter send  Ctrl+J newline  Tab actions  Ctrl+O tools  PgUp read  Esc home",
                " Enter 发送   Ctrl+J 换行   Tab 操作   Ctrl+O 工具   PgUp 回看   Esc 首页",
            )
        }
        .into();
        let key = (width, self.coding.tools);
        if self.coding.cached != Some(key) {
            let rows = history(
                state,
                &self.activity.history,
                &target,
                width,
                self.coding.tools,
            );
            if self.coding.scroll > 0 {
                self.coding.scroll += rows.len().saturating_sub(self.coding.rows.len());
            }
            self.coding.rows = rows;
            self.coding.cached = Some(key);
        }
        let rows = &self.coding.rows;
        let available = frame.height.saturating_sub(footer.len());
        let latest = rows.len().saturating_sub(available);
        self.coding.scroll = self.coding.scroll.min(latest);
        let start = latest - self.coding.scroll;
        if self.coding.scroll > 0 || self.coding.tools {
            frame.keys = tr(
                " PgUp/PgDn read   End latest   Esc draft ",
                " PgUp/PgDn 回看   End 最新   Esc 返回草稿 ",
            )
            .into();
        }
        frame
            .rows
            .extend(rows.iter().skip(start).take(available).cloned());
        frame.rows.resize(available, String::new());
        frame.rows.extend(footer);
        false
    }
}

// The server already bounds the event window and message count. Cap
// wrapped scrollback too, including newline-heavy native output.
const ROWS: usize = 8192;

fn history(
    state: &Snapshot,
    log: &super::history::History,
    target: &str,
    width: usize,
    expanded: bool,
) -> Vec<String> {
    let mut rows = vec![];
    if expanded {
        rows.push(tr("Recent tools and diff", "最近的工具与差异").into());
        for (_, text) in log.tools() {
            lines(&mut rows, text, width);
        }
        return rows;
    }
    let mut items = state
        .recent_items
        .iter()
        .chain(&state.open_items)
        .peekable();
    if items.peek().is_none() && state.through_seq == 0 {
        rows.push(tr("New session   /   Private", "新会话   /   仅自己可见").into());
        rows.push(String::new());
        wrap(
            &mut rows,
            &ui_format!("  Workspace   {target}", "  工作树      {target}"),
            width,
        );
        rows.push(
            if rpi(state) {
                tr(
                    "  Ask a question. Text only · No tools.",
                    "  输入问题。仅文本 · 无工具。",
                )
            } else {
                tr(
                    "  Type a question or describe a change.",
                    "  输入问题或描述希望修改的内容。",
                )
            }
            .into(),
        );
        rows.push(tr("  No task has been sent.", "  未发送任务。").into());
    }
    while let Some(item) = items.next() {
        let user = item.role.as_ref().is_some_and(|r| r.as_str() == "user");
        let sender = if user {
            tr("You", "你")
        } else if rpi(state) {
            "RPi"
        } else {
            "Codex"
        };
        rows.push(sender.into());
        if user {
            lines(&mut rows, &item.text, width);
        }
        if items.peek().is_none_or(|next| next.turn_id != item.turn_id) {
            let mut output = Vec::new();
            for (_, text) in log.tools().filter(|(id, _)| *id == item.turn_id.as_str()) {
                lines(&mut output, text, width - 2);
            }
            let tail = output.len().saturating_sub(7);
            rows.extend(output.into_iter().skip(tail).map(|s| format!("  {s}")));
        }
        if !user {
            lines(&mut rows, &item.text, width);
        }
        rows.push(String::new());
    }
    rows
}
