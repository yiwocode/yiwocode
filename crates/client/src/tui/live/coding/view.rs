//! Keep the active target, latest output and draft on the same screen.
mod changes;
use super::{
    Delivery, Focus, Frame, Key, Room, Snapshot, composer,
    history::{self, Entry},
    markdown, review, rpi, tr, wrap,
};
use crate::{connections::Reading, tui::screen::Tone};
use std::{collections::VecDeque, sync::Arc};
use unicode_width::UnicodeWidthStr;

fn label(state: &Snapshot, last: Option<&str>) -> &'static str {
    if state.state.as_str() == "archived" {
        return tr("Archived", "已归档");
    }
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
    outcome(last)
}

fn outcome(last: Option<&str>) -> &'static str {
    match last {
        Some("turn.interrupted") => tr("Interrupted", "已中断"),
        Some("permission.denied") => tr("Permission denied", "操作被拒绝"),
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

pub(super) fn rule(label: &str, width: usize) -> String {
    let mut line = format!("─  {label}  ");
    line.push_str(&"─".repeat(width.saturating_sub(line.width())));
    line
}

fn shortcuts(
    width: usize,
    settings: bool,
    active: bool,
    tools: bool,
    files: bool,
    reading: bool,
) -> String {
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
    if settings && !active {
        add(tr("F4 session", "F4 会话设置"));
    }
    if !reading {
        if files {
            add(tr("@ files", "@ 引用"));
        }
        add(if settings && width < 90 {
            tr("^J newline", "Ctrl+J 换行")
        } else {
            tr("Ctrl+J newline", "Ctrl+J 换行")
        });
        add(if width < 90 && (tools || settings) {
            "PgUp"
        } else {
            tr("PgUp read", "PgUp 回看")
        });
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
    pub(super) fn still_visible(&self, block: &super::clipboard::Block) -> bool {
        let mut rows = Rows::new();
        if let Some(message) = messages(self.snapshot(), &self.activity.history)
            .into_iter()
            .find(|m| !m.user && m.id == &*block.item)
        {
            message.body(
                &mut rows,
                self.snapshot(),
                &self.activity.history,
                0..0,
                77,
                false,
            );
        }
        rows.iter()
            .any(|line| line.block.as_ref() == Some(&block.code))
    }

    pub(in crate::tui) fn draw_editor(&self, frame: Frame) -> std::io::Result<()> {
        let editor = &self.coding;
        let tones = editor
            .rows
            .iter()
            .skip(editor.start)
            .take(editor.shown)
            .map(|line| line.tone)
            .collect::<Vec<_>>();
        frame.draw_editor(self.caret_row(), &tones)
    }

    pub(in crate::tui::live) fn scroll_output(&mut self, key: Key, through: u64) {
        let editor = &self.coding;
        let page = editor.shown.saturating_sub(1).max(1);
        let next = if key == Key::PageUp {
            editor.start.saturating_sub(page)
        } else {
            editor.start + page
        };
        if key == Key::PageUp && next == 0 {
            self.activity.history.older();
        }
        let reading = if self.position.expanded {
            &mut self.position.tools_reading
        } else {
            self.position.tools_reading = None;
            &mut self.position.reading
        };
        if key == Key::PageDown && next + editor.shown >= editor.rows.len() {
            *reading = None;
        } else if let Some(line) = editor.rows.get(next) {
            *reading = Some(line.anchor(reading.as_ref().map_or(through, |r| r.through)));
        }
    }

    pub(in crate::tui::live) fn render_coding(&mut self, frame: &mut Frame) -> bool {
        let state = self.replay.snapshot();
        if self.coding.capabilities.details() {
            self.coding.capabilities.render(frame, state);
            return false;
        }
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
        let status = if self.offline {
            tr("Offline", "离线")
        } else {
            label(state, self.activity.history.result())
        };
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
        if let Focus::Fork(revision, branch) = self.coding.focus {
            let clear = branch.clear;
            let pi = super::pi(state) || rpi(state);
            frame.keys = (if rpi(state) && branch.position.is_some() {
                tr(
                    " ↑↓ message   y create branch   Esc cancel ",
                    " ↑↓ 选择消息   y 创建分支   Esc 取消 ",
                )
            } else if pi && branch.position.is_some() {
                tr(
                    " ↑↓ answer   y create branch   Esc cancel ",
                    " ↑↓ 选择回复   y 创建分支   Esc 取消 ",
                )
            } else if pi {
                tr(
                    " y create private copy   Esc cancel ",
                    " y 创建私有副本   Esc 取消 ",
                )
            } else if clear {
                tr(
                    " y clear in new session  Esc cancel ",
                    " y 在新会话中清空  Esc 取消 ",
                )
            } else {
                tr(
                    " y create private branch  Esc cancel ",
                    " y 创建私有分支  Esc 取消 ",
                )
            })
            .into();
            wrap(
                &mut frame.rows,
                &format!(
                    "{} · {} · {target}",
                    if rpi(state) {
                        "RPi"
                    } else if super::codex(state) {
                        "Codex"
                    } else if super::grok(state) {
                        "Grok"
                    } else if pi {
                        "Pi"
                    } else {
                        "Claude Code"
                    },
                    model.as_str()
                ),
                width,
            );
            wrap(
                &mut frame.rows,
                if super::grok(state) {
                    tr(
                        "Grok copies history on the first message in the new private session. Files stay shared. Plan mode carries over. If the original changes first, branch again. Nothing is sent now.",
                        "在新私有会话中首次发送消息时，Grok 会复制历史。文件仍共用，规划模式会保留。如果原会话先有变化，请重新创建分支。本次不发送。",
                    )
                } else if pi || super::codex(state) {
                    tr(
                        "Copy native history to a new private session on the same model and worktree. The original, draft and files stay unchanged.",
                        "复制原生历史到新私有会话。沿用当前模型和工作树，原会话、草稿和文件保持不变。",
                    )
                } else if clear {
                    tr(
                        "Start with empty context? Claude Code runs /clear on a private copy of the last completed turn. The original session and files stay available. Both sessions share the worktree. No draft or files will be sent.",
                        "使用空白上下文开始？Claude Code 将在上次完成轮次的私有副本中执行 /clear。原会话和文件保留，新会话共用工作树。本次不发送草稿或文件。",
                    )
                } else {
                    tr(
                        "Branch from the last completed turn? Claude Code will use this history in a new private session. The worktree stays shared. The first message saves the native branch. Nothing is sent now.",
                        "从上次完成的轮次分叉？Claude Code 将在新私有会话中使用此处的历史。工作树仍共用。发送首条消息后保存原生分支。本次不发送。",
                    )
                },
                width,
            );
            if pi {
                let scope = if rpi(state)
                    && let Some(pos) = branch.position
                {
                    ui_format!(
                        "Before user message · /tree #{pos}",
                        "在用户消息之前 · /tree #{pos}"
                    )
                } else if let Some(pos) = branch.position {
                    let points = self.coding.capabilities.branch_points();
                    match points.iter().position(|p| *p == pos) {
                        Some(0) => ui_format!(
                            "Through latest answer · /tree #{pos}",
                            "截至最近回复 · /tree #{pos}"
                        ),
                        Some(1) => ui_format!(
                            "Through previous answer · /tree #{pos}",
                            "截至上一条回复 · /tree #{pos}"
                        ),
                        Some(index) => ui_format!(
                            "Through answer {index} replies earlier · /tree #{pos}",
                            "往前 {index} 条回复 · /tree #{pos}"
                        ),
                        None => tr("Unavailable", "不可用").to_owned(),
                    }
                } else {
                    tr("All entries", "全部节点").to_owned()
                };
                wrap(&mut frame.rows, &scope, width);
            }
            let ready = revision == state.revision
                && !active
                && self.coding.capabilities.branch_available(branch);
            if !ready {
                frame.keys = tr(
                    " Session changed · Esc to return ",
                    " 会话已变化 · Esc 返回 ",
                )
                .into();
            }
            return ready && frame.rows.len() <= frame.height;
        }
        if let Focus::Tool(reader) = &mut self.coding.focus {
            return reader.render(frame, &self.activity.history);
        }
        if let Focus::Copy(selection) = &mut self.coding.focus {
            return selection.render(frame);
        }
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
        if let Some(h) = &state.handoff {
            frame.rows.push(
                if h.state.as_str() == "unknown" {
                    tr(
                        "Transfer outcome unknown · Tab → x to review. Do not resend.",
                        "交接结果未知 · Tab → x 核对。切勿重发。",
                    )
                } else {
                    tr(
                        "Transfer preview active. Wait for cancellation or expiry.",
                        "交接预览中，等待取消或到期。",
                    )
                }
                .into(),
            );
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
            if super::transferable(state, &self.coding.capabilities)
                && self.position.uncertain.is_none()
            {
                frame
                    .rows
                    .push(tr("  x   Switch provider", "  x   切换提供方").into());
            }
            if self.saved_drafts() > 0 {
                frame
                    .rows
                    .push(tr("  d   Swap drafts", "  d   切换草稿").into());
            }
            if super::has_tool_output(state) {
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
            frame.keys = if active || self.grok_draft_only().is_some() {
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
        if let Some(hint) = self.coding.size_hint {
            wrap(&mut footer, hint, width);
        }
        if (super::pi(state) || rpi(state))
            && state.through_seq == 0
            && self.coding.capabilities.has("session.tree")
        {
            wrap(
                &mut footer,
                tr(
                    "Native history copied. Inspect /tree before continuing.",
                    "已复制原生历史。继续前可用 /tree 查看。",
                ),
                width,
            );
        }
        if self.coding.capabilities.grok_plan() {
            wrap(
                &mut footer,
                tr(
                    "Grok plan active · Start a new session for edits",
                    "Grok 规划中 · 编辑请新建会话",
                ),
                width,
            );
        }
        if self.coding.capabilities.branch_pending() {
            wrap(
                &mut footer,
                tr(
                    "Branch prepared. Send the first message to save it in Claude Code.",
                    "分支已准备。发送首条消息后 Claude Code 将保存分支。",
                ),
                width,
            );
        }
        if let Some(hint) = self.slash_hint() {
            wrap(&mut footer, &hint, width)
        }
        if !self.notice.is_empty() && !self.composer_open() {
            wrap(&mut footer, &self.notice, width);
        }
        let mode = self.position.delivery.as_ref().map(|(_, mode)| *mode);
        if self.coding.waiting_to_send {
            wrap(
                &mut footer,
                tr(
                    "Draft kept. Tab to choose delivery or wait for this turn.",
                    "草稿已保留。按 Tab 选择发送方式，或等待本轮结束。",
                ),
                width,
            );
        }
        if !self.position.earlier_pi.is_empty()
            && (super::pi(state) || rpi(state))
            && !self.read_only()
        {
            let count = self.position.earlier_pi.len() + 1;
            footer.push(ui_format!(
                "  {count} inputs awaiting receipts · Tab → u details",
                "  {count} 条输入待核对 · Tab → u 详情"
            ));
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
        } else if super::work::question(state).is_some() {
            footer.push(
                tr(
                    "! Question pending   Tab → p to reply",
                    "! 待回复问题   Tab → p 回复",
                )
                .into(),
            );
        } else if review::interruptible(state) {
            let tool = self
                .activity
                .history
                .entries
                .iter()
                .rev()
                .find_map(|entry| match entry {
                    Entry::Tool {
                        turn,
                        name: Some(name),
                        result: None,
                        ..
                    } if state
                        .active_turn
                        .as_ref()
                        .is_some_and(|t| t.turn_id.as_str() == turn) =>
                    {
                        Some(name)
                    }
                    _ => None,
                });
            let hint = tr("  Tab → s to review interruption", "  Tab → s 核对中断目标");
            footer.push(if let Some(name) = tool {
                clipped(
                    &ui_format!("{hint} · Current: {name}", "{hint} · 本轮工具：{name}"),
                    width,
                )
            } else {
                hint.into()
            });
        } else if let Some(reason) = self.grok_draft_only() {
            wrap(&mut footer, reason, width);
        } else if super::frozen(state) {
            wrap(
                &mut footer,
                if super::acp(state) {
                    tr(
                        "! Check the ACP peer on the host. Do not resend.",
                        "! 请核对主机上的 ACP 对端，不要重发。",
                    )
                } else if super::pi(state) {
                    tr(
                        "! Check Pi history on the host. Do not resend.",
                        "! 请在主机上核对 Pi 历史，不要重发。",
                    )
                } else if super::claude(state) {
                    tr(
                        "! Check Claude Code history and Tab /diff. Do not resend.",
                        "! 核对主机上的 Claude Code 历史和 Tab /diff 变更，不要重发。",
                    )
                } else if super::grok(state) {
                    tr(
                        "! Check Grok history and Tab /diff. Do not resend.",
                        "! 核对主机上的 Grok 历史和 Tab /diff 变更，不要重发。",
                    )
                } else {
                    tr(
                        "! Check AGY history on the host. Do not resend.",
                        "! 请在主机上核对 AGY 历史，不要重发。",
                    )
                },
                width,
            );
            wrap(
                &mut footer,
                tr(
                    "  Tab → Ctrl+N   Start a new private session for new work.",
                    "  Tab → Ctrl+N   新任务请新建私有会话。",
                ),
                width,
            );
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
        if !state.queue.is_empty() {
            footer.push(ui_format!(
                "  Queue {}   Tab → q to review",
                "  队列 {}   Tab → q 查看",
                state.queue.len()
            ));
        }
        let title = match mode {
            _ if super::frozen(state) || self.grok_draft_only().is_some() => {
                tr("Draft only", "仅编辑草稿")
            }
            Some(Delivery::Queue) => tr(
                "Enter queue · Platform sends after this turn",
                "Enter 排队 · 本轮结束后由平台发送",
            ),
            Some(Delivery::Steer) => {
                tr("Enter Steer · Guide this turn", "Enter Steer · 引导当前轮")
            }
            Some(Delivery::FollowUp) => tr(
                "Enter Follow-up · Agent handles after current work",
                "Enter Follow-up · 当前任务结束后由 Agent 处理",
            ),
            Some(Delivery::Changed) => tr(
                "Delivery changed · Draft kept · Tab to choose again",
                "发送方式已失效 · 草稿已保留 · Tab 重新选择",
            ),
            None if active => tr(
                "Draft only · Tab to choose delivery",
                "仅编辑草稿 · Tab 选择发送方式",
            ),
            None => tr("Message", "输入消息"),
        };
        let expanded = self.position.expanded;
        if expanded {
            footer.push(
                tr(
                    "  Ctrl+O fold tools · F2 long lines · Read only",
                    "  Ctrl+O 收起工具 · F2 查看长行 · 只读",
                )
                .into(),
            );
        }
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
        if (frame.height >= 24 || !self.position.context.active())
            && let Some(summary) = self.readings.coding_summary(&self.position.display, state)
        {
            footer.push(clipped(&summary, width));
        }
        let profile = if super::acp(state) {
            format!("ACP / {}", model.as_str())
        } else if super::pi(state) {
            ui_format!(
                "Pi / {} / {} · @ files · Tab source",
                "Pi / {} / {} · @ 文件 · Tab 切换来源",
                model.as_str(),
                effort.as_str()
            )
        } else if super::grok(state) {
            format!("Grok / {}", model.as_str())
        } else if super::agy(state) {
            if let Some(name) = self.coding.capabilities.agent() {
                format!("AGY / {name} / {}", model.as_str())
            } else {
                format!("AGY / {}", model.as_str())
            }
        } else if super::claude(state) {
            format!("Claude Code / {} / {}", model.as_str(), effort.as_str())
        } else if rpi(state) {
            ui_format!(
                "RPi / {} / {} · @ files · Tab source",
                "RPi / {} / {} · @ 文件 · Tab 切换来源",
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
            super::acp(state) || super::pi(state) || rpi(state),
            active || mode.is_some(),
            super::has_tool_output(state),
            !super::plain_input(state),
            reading.is_some() || expanded,
        );
        if super::frozen(state) || self.grok_draft_only().is_some() {
            frame.keys = tr(
                " Tab actions   Ctrl+P switch   Esc home ",
                " Tab 操作   Ctrl+P 切换会话   Esc 首页 ",
            )
            .into();
        } else if active || mode.is_some() {
            let action = match mode {
                Some(Delivery::Queue) => tr("Enter queue", "Enter 排队"),
                Some(Delivery::Steer) => "Enter Steer",
                Some(Delivery::FollowUp) => "Enter Follow-up",
                _ => "",
            };
            frame.keys = ui_format!(
                " {action}  Tab delivery   Ctrl+P switch   PgUp read   Ctrl+J newline",
                " {action}  Tab 发送方式   Ctrl+P 会话   PgUp 回看   Ctrl+J 换行"
            );
            if !active {
                frame.keys = tr(
                    " Tab choose how to send   Ctrl+P switch ",
                    " Tab 选择发送方式   Ctrl+P 会话 ",
                )
                .into();
            }
        }
        if (super::pi(state) || rpi(state))
            && self.draft.trim() == "/tree"
            && self.menu_flags().pi_tree
            && mode.is_none()
        {
            frame.keys = tr(
                " Enter view tree   Tab actions ",
                " Enter 查看会话树   Tab 操作 ",
            )
            .into();
        }
        let ctx = &self.position.context;
        if ctx.active() && !self.composer_open() {
            let rows = composer::view::preview(ctx, state, width);
            self.coding.context_visible = composer::view::fits(
                &rows,
                frame.width,
                frame.height.saturating_sub(footer.len()),
            );
            if self.coding.context_visible {
                footer.extend(rows);
            } else {
                footer.push(ui_format!(
                    "{} attached · Review full context before sending",
                    "已附 {} 项 · 发送前请核对完整上下文",
                    ctx.items.len()
                ));
            }
            if !active && mode.is_none() {
                let label = if self.coding.context_visible {
                    composer::view::send_label(ctx)
                } else {
                    tr("Enter review", "Enter 核对")
                };
                frame.keys = ui_format!(
                    " {label}   Tab /manage   Ctrl+J newline",
                    " {label}   Tab /manage   Ctrl+J 换行"
                );
            }
        }
        if !super::frozen(state)
            && super::pi(state)
            && mode.is_none()
            && self.draft.split_whitespace().next() == Some("/extension")
        {
            frame.keys = if !self.menu_flags().pi_extension || self.position.context.active() {
                tr(
                    " Need idle Pi without files or overrides · /status",
                    " 需要空闲 Pi 会话，移除附件和本轮设置后复查 /status",
                )
            } else if self.coding.capabilities.choice(&self.draft).is_some() {
                if self.draft.trim_start() == "/extension list" {
                    tr(" Enter list commands", " Enter 查看命令")
                } else {
                    tr(" Enter review command", " Enter 核对命令")
                }
            } else {
                tr(
                    " /extension list or /extension /name args · One line ≤4096 bytes",
                    " /extension list 或 /extension /名称 参数 · 单行最多 4096 字节",
                )
            }
            .into();
        }
        if !super::frozen(state)
            && super::pi(state)
            && self.draft.split_whitespace().next() == Some("/bug-summary")
            && mode.is_none()
        {
            frame.keys = if !self.menu_flags().pi_report || self.position.context.active() {
                tr(
                    " Need idle Pi conversation without files or overrides · /status",
                    " 需要空闲 Pi 对话，移除附件和本轮设置后复查 /status",
                )
            } else if self.coding.capabilities.choice(&self.draft).is_some() {
                tr(
                    " Enter draft summary · No publication",
                    " Enter 生成摘要 · 不发布",
                )
            } else {
                tr(
                    " Describe the issue on one line ≤4096 bytes · No edge spaces",
                    " 单行描述问题，最多 4096 字节，去掉首尾空格",
                )
            }
            .into();
        }
        if !super::frozen(state)
            && (super::pi(state) || super::rpi(state))
            && self.draft.split_whitespace().next() == Some("/bash")
            && mode.is_none()
        {
            frame.keys = if !self.menu_flags().pi_shell || self.position.context.active() {
                tr(
                    " Check /status · Need idle shell without files or overrides",
                    " 请用 /status 复查，需空闲并移除文件和本轮设置",
                )
            } else if self.coding.capabilities.choice(&self.draft).is_some() {
                tr(
                    " Enter review command   Tab actions",
                    " Enter 核对命令   Tab 操作",
                )
            } else if !matches!(self.draft.trim_start(), "/bash" | "/bash ") {
                tr(
                    " Retype one line ≤4096 bytes · Remove hidden marks and edge spaces",
                    " 请重输单行命令，最多 4096 字节，去掉隐藏字符和首尾空格",
                )
            } else {
                tr(
                    " /bash command · One line up to 4096 bytes",
                    " /bash 命令 · 单行最多 4096 字节",
                )
            }
            .into();
        }
        if !super::frozen(state)
            && (super::pi(state) || rpi(state))
            && self.draft.split_whitespace().next() == Some("/export")
            && mode.is_none()
        {
            frame.keys = if self.export_format().is_some() {
                tr(
                    " Enter save in current folder   Tab actions",
                    " Enter 保存至当前目录   Tab 操作",
                )
            } else if !self.menu_flags().pi_export || self.position.context.active() {
                tr(
                    " Need idle native history without files or overrides · /status",
                    " 需要空闲原生会话历史，请移除文件和本轮设置 · /status",
                )
            } else {
                tr(
                    " Use /export html or /export jsonl",
                    " 使用 /export html 或 /export jsonl",
                )
            }
            .into();
        }
        if !super::frozen(state)
            && (super::pi(state) || super::rpi(state))
            && self.coding.capabilities.has("session.name.set")
            && self.draft.trim_start().starts_with("/rename ")
        {
            frame.keys = tr(
                " Enter rename native history   Tab actions",
                " Enter 更改原生历史名称   Tab 操作",
            )
            .into();
        }
        if !super::frozen(state)
            && super::pi(state)
            && self.draft.trim_start().starts_with("/tree ")
        {
            frame.keys = if self.position.delivery.is_some()
                || self.position.context.active()
                || state.active_turn.is_some()
            {
                tr(
                    " Wait for idle and remove files and turn settings",
                    " 请等本轮结束并移除文件和本轮设置",
                )
            } else {
                match self.coding.capabilities.navigation(&self.draft) {
                    Some(nav) if nav.summarize => {
                        tr(" Enter switch and summarize", " Enter 切换并生成摘要")
                    }
                    Some(_) => tr(" Enter switch branch", " Enter 切换分支"),
                    None if self.coding.capabilities.empty_summary(&self.draft) => tr(
                        " Remove summary for a direct switch",
                        " 移除 summary 可直接切换",
                    ),
                    None => tr(
                        " Edit the answer number · /tree lists answers",
                        " 请修改回复编号 · /tree 查看回复",
                    ),
                }
            }
            .into();
        }
        if !super::frozen(state) && self.turn_settings_command() {
            frame.keys = tr(
                " Enter settings   Tab complete   Esc dismiss ",
                " Enter 本轮设置   Tab 补全   Esc 收起 ",
            )
            .into();
        }
        if self.position.uncertain.is_some() {
            frame.keys = tr(
                " Ctrl+R check receipt   Tab actions   Ctrl+P switch",
                " Ctrl+R 核对回执   Tab 操作   Ctrl+P 会话",
            )
            .into();
        }
        let key = (width, expanded);
        let editor = &mut self.coding;
        if editor.cached != Some(key) {
            editor.rows = history(
                state,
                &self.activity.history,
                &target,
                width,
                expanded,
                self.offline,
            );
            if editor.rows.len() > ROWS {
                editor.rows.pop_front();
                if let Some(first) = editor.rows.front_mut() {
                    *first = Line::new("", 0);
                    first.text = tr("… Older output omitted", "… 更早的输出已省略").into();
                }
            }
            editor.cached = Some(key);
        }
        let anchor = reading.and_then(|reading| {
            editor
                .rows
                .iter()
                .rposition(|line| {
                    line.item.as_ref() == reading.item
                        && line.row == reading.row
                        && line.offset <= reading.offset
                })
                .or_else(|| {
                    if reading.item.starts_with("tool:") {
                        editor
                            .rows
                            .iter()
                            .position(|line| line.item.as_ref() == reading.item && line.row == 0)
                    } else if reading.item.is_empty() {
                        Some(0)
                    } else {
                        None
                    }
                })
        });
        if reading.is_some() && anchor.is_none() {
            self.activity.history.older();
            let notice = if self.activity.history.pending() {
                tr("Loading older output…", "正在加载历史…")
            } else {
                tr("! Older output unavailable", "! 更早的输出已不可用")
            };
            footer.push(notice.into());
        }

        if state.state.as_str() == "archived" {
            frame.keys = tr(
                " PgUp/PgDn read   End latest   Ctrl+P switch   Esc home ",
                " PgUp/PgDn 翻页   End 最新   Ctrl+P 切换会话   Esc 首页 ",
            )
            .into();
            if rpi(state) || super::acp(state) {
                frame.keys = tr(
                    " F4 reopen   PgUp/PgDn read   Esc home ",
                    " F4 重新打开   PgUp/PgDn 翻页   Esc 首页 ",
                )
                .into();
            }
            editor.shown = frame.height.saturating_sub(1);
            editor.start = anchor.unwrap_or_else(|| editor.rows.len().saturating_sub(editor.shown));
            frame.rows.extend(
                editor
                    .rows
                    .iter()
                    .skip(editor.start)
                    .take(editor.shown)
                    .map(|line| line.text.clone()),
            );
            frame.rows.resize(editor.shown, String::new());
            frame.rows.push(rule(
                if rpi(state) {
                    tr("Archived · Read only", "已归档 · 只读")
                } else {
                    if self.notice.is_empty() {
                        tr("ACP archive · Read only", "ACP 归档 · 只读")
                    } else {
                        &self.notice
                    }
                },
                width,
            ));
            return false;
        }

        if super::codex(state)
            && state.active_turn.is_none()
            && self.draft.starts_with("/subagent ")
        {
            footer.push(
                tr(
                    " Codex subagent · Shared worktree, no chat history · Extra model usage",
                    " Codex 子代理 · 共用工作树，不传聊天记录 · 额外使用模型额度",
                )
                .into(),
            );
        }
        if super::pi(state) && state.active_turn.is_none() && self.draft.starts_with("/subagent ") {
            footer.push(
                tr(
                    " One Pi subagent · This task only · Uses extra model quota",
                    " 一个 Pi 子 Agent · 仅本次任务 · 额外使用模型额度",
                )
                .into(),
            );
        }
        let title = if self.offline {
            frame.keys = Self::offline_keys().into();
            footer.clear();
            footer.push(
                tr(
                    "! Connection lost. Check results after reconnect. Nothing will be resent.",
                    "! 连接中断。重连后请核对结果，不会自动重发。",
                )
                .into(),
            );
            if let Some(hint) = self.coding.size_hint {
                footer.push(hint.into());
            }
            if self.position.uncertain.is_some() || self.position.pi_delivery.is_some() {
                tr("Receipt unknown · Sending disabled", "回执未知 · 不会发送")
            } else if active
                || self.activity.history.result() == Some("dispatch.unknown")
                || state.handoff.is_some()
                || self
                    .position
                    .drafts
                    .as_ref()
                    .is_some_and(|d| d.submitted.is_some())
            {
                tr(
                    "Check previous result · Sending disabled",
                    "待核对上次结果 · 不会发送",
                )
            } else {
                tr("Draft only · Sending disabled", "仅编辑草稿 · 不会发送")
            }
        } else {
            title
        };
        // Keep at least one output line and the caret when space is tight.
        let height = frame.height;
        let (mut draft, mut focus) =
            self.draft_rows(width, height.saturating_sub(footer.len() + 3).clamp(1, 4));
        if !self.offline && self.draft.is_empty() {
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
        if matches!(self.coding.focus, Focus::Draft) {
            self.coding.thinking.render(
                &mut footer,
                self.readings.thinking(),
                width,
                height.saturating_sub(draft.len() + 5),
            );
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
        if let Focus::Work(panel) = &mut editor.focus {
            return panel.render(frame, state, &self.notice, &profile);
        }
        frame.rows.resize(available, String::new());
        frame.rows.extend(footer);
        if let Focus::Composer(panel) = &mut editor.focus {
            return panel.render(
                frame,
                &self.position.context,
                state,
                &self.notice,
                editor.editor_start,
            );
        }
        false
    }
}

// Keep only bounded rendered text. A saved reading position contains identifiers
// and offsets only, so restoring it always uses the new authorized projection.
pub(super) const ROWS: usize = 8192;
pub(super) type Rows = VecDeque<Line>;

#[derive(Clone, Default)]
pub(super) struct Line {
    pub(super) item: Arc<str>,
    row: usize,
    pub(super) offset: usize,
    pub(super) text: String,
    pub(super) tone: Tone,
    pub(super) block: Option<Arc<str>>,
}

impl Line {
    pub(super) fn anchor(&self, through: u64) -> Reading {
        Reading {
            item: self.item.to_string(),
            row: self.row,
            through,
            offset: self.offset,
        }
    }

    pub(super) fn new(item: &str, row: usize) -> Self {
        Self {
            item: item.into(),
            row,
            ..Self::default()
        }
    }
}

pub(super) fn push(rows: &mut Rows, line: Line) {
    // One overflow row signals truncation without repeatedly allocating a notice.
    if rows.len() > ROWS {
        rows.pop_front();
    }
    rows.push_back(line);
}

fn lines(rows: &mut Rows, item: &str, row: usize, text: &str, width: usize) {
    markdown::append(rows, Line::new(item, row), text, width);
}

fn history(
    state: &Snapshot,
    log: &history::History,
    target: &str,
    width: usize,
    expanded: bool,
    offline: bool,
) -> Rows {
    let mut rows = Rows::new();
    if state.through_seq == 0 && state.recent_items.is_empty() && state.state.as_str() == "archived"
    {
        lines(
            &mut rows,
            "",
            0,
            tr("No messages were sent.", "此会话没有发送过消息。"),
            width,
        );
        return rows;
    }
    if !offline && state.through_seq == 0 && state.recent_items.is_empty() {
        let help = if super::claude(state) {
            tr(
                "  Ask for a change. Review each operation here. Check /status for shell.",
                "  描述想要的修改，逐项核对操作。用 /status 查看命令执行能力。",
            )
        } else if super::acp(state) {
            tr(
                "  Ask a question. Text only · Permission requests denied.",
                "  输入问题。仅文本 · 自动拒绝权限请求。",
            )
        } else if super::grok(state) {
            tr(
                "  Check /status for tools. Host policy applies. Operations needing approval stop.",
                "  用 /status 查看工具支持。操作遵循主机策略，需要审批时会停止。",
            )
        } else if rpi(state) || super::pi(state) {
            tr(
                "  Describe a change. Review any tool request before execution.",
                "  描述希望修改的内容。工作区工具执行前需要审批。",
            )
        } else if super::agy(state) {
            tr(
                "  Check /status for tools. Host policy applies. Approval requests are denied.",
                "  用 /status 查看工具支持。操作遵循主机策略，需要审批时会被拒绝。",
            )
        } else {
            tr(
                "  Type a question or describe a change.",
                "  输入问题或描述希望修改的内容。",
            )
        };
        let intro = [
            tr("New session", "新会话"),
            "",
            &ui_format!("  Workspace   {target}", "  工作树      {target}"),
            help,
            tr("  No task has been sent.", "  未发送任务。"),
            "",
            tr("  /   Search actions", "  /   查找操作"),
            if super::plain_input(state) {
                tr("  Tab   Open menu", "  Tab   打开菜单")
            } else if super::project_only(state) {
                tr(
                    "  @   Project files    Tab   Open menu",
                    "  @   引用项目文件    Tab   打开菜单",
                )
            } else {
                tr(
                    "  @   Project files    Tab   Attach files or choose reasoning",
                    "  @   引用项目文件    Tab   添加设备文件或选择推理强度",
                )
            },
        ];
        for (index, text) in intro.into_iter().enumerate() {
            lines(&mut rows, "", index, text, width);
        }
    }
    if log.truncated {
        lines(
            &mut rows,
            "",
            0,
            tr("… Older output omitted", "… 更早的输出已省略"),
            width,
        );
    }
    if expanded {
        lines(
            &mut rows,
            "",
            1,
            tr("Recent tools and diff", "最近的工具与差异"),
            width,
        );
    }
    timeline(&mut rows, state, log, width, expanded);
    if !expanded
        && state.active_turn.is_none()
        && super::has_tool_output(state)
        && let Some(reply) = state
            .open_items
            .last()
            .or_else(|| state.recent_items.last())
        && !reply
            .role
            .as_ref()
            .is_some_and(|role| role.as_str() == "user")
    {
        changes::append_review(&mut rows, log, width, reply.turn_id.as_str());
    }
    rows
}

struct Message<'a> {
    turn: &'a str,
    id: &'a str,
    user: bool,
    sender: String,
    text: Option<&'a str>,
}

impl Message<'_> {
    // Only use event boundaries when every segment agrees with the snapshot.
    // An incomplete page must never replace or duplicate authoritative text.
    fn ordered(&self, log: &history::History) -> bool {
        let Some(mut remaining) = self.text else {
            return true;
        };
        let mut started = false;
        for entry in &log.entries {
            if let Entry::Message {
                turn,
                id,
                sender,
                text,
            } = entry
                && turn == self.turn
                && id == self.id
            {
                started |= sender.is_some();
                let Some(rest) = remaining.strip_prefix(text) else {
                    return false;
                };
                remaining = rest;
            }
        }
        started && remaining.is_empty()
    }

    fn body(
        &self,
        rows: &mut Rows,
        state: &Snapshot,
        log: &history::History,
        activities: std::ops::Range<usize>,
        width: usize,
        expanded: bool,
    ) {
        let ordered = !self.user && self.ordered(log);
        let mut offset = 0;
        for (index, entry) in log.entries.iter().enumerate() {
            match entry {
                Entry::Message { turn, id, text, .. }
                    if ordered && turn == self.turn && id == self.id =>
                {
                    let section = if offset == 0 {
                        &**text
                    } else {
                        text.trim_start_matches(['\r', '\n'])
                    };
                    offset += text.len();
                    markdown::message(rows, self.id, section, width, offset - section.len());
                }
                Entry::Tool { turn, .. } | Entry::Agent { turn, .. }
                    if turn == self.turn && activities.contains(&index) =>
                {
                    tool(rows, state, entry, width, expanded);
                }
                _ => (),
            }
        }
        if !self.user
            && !ordered
            && let Some(text) = self.text
        {
            markdown::message(rows, self.id, text, width, 0);
        }
    }
}

fn messages<'a>(state: &'a Snapshot, log: &'a history::History) -> Vec<Message<'a>> {
    let snapshot = || state.recent_items.iter().chain(&state.open_items);
    let mut messages = Vec::new();
    for entry in &log.entries {
        if let Entry::Message {
            turn,
            id,
            sender: Some((user, sender)),
            text,
        } = entry
            && !snapshot().any(|m| m.item_id.as_str() == id)
        {
            messages.push(Message {
                turn,
                id,
                user: *user,
                sender: sender.clone(),
                text: user.then_some(text.as_str()),
            });
        }
    }
    for item in snapshot() {
        let user = item.role.as_ref().is_some_and(|r| r.as_str() == "user");
        messages.push(Message {
            turn: item.turn_id.as_str(),
            id: item.item_id.as_str(),
            user,
            sender: history::sender(state, user, item.attribution.as_ref()),
            text: Some(&item.text),
        });
    }
    messages
}

fn timeline(
    rows: &mut Rows,
    state: &Snapshot,
    log: &history::History,
    width: usize,
    expanded: bool,
) {
    let mut messages = messages(state, log).into_iter().peekable();
    let mut start = 0;
    while let Some(m) = messages.next() {
        let last = messages.peek().is_none_or(|next| next.turn != m.turn);
        let mut heading = Line::new(m.id, 0);
        heading.tone = Tone::Heading;
        markdown::append(rows, heading, &m.sender, width);
        if m.user {
            for (i, text) in m.text.unwrap_or_default().split('\n').enumerate() {
                lines(rows, m.id, 1 + i, text, width);
            }
        }
        // A follow-up may create another exchange within the same turn.
        // Consume receipts up to the next message boundary only once. If
        // the log page lacks that boundary, retain the first placement.
        if last || !m.user || messages.peek().is_some_and(|next| next.user) {
            let end = messages
                .peek()
                .filter(|_| !last)
                .and_then(|next| {
                    log.entries[start..].iter().position(|e| {
                    matches!(e, Entry::Message { turn, id, .. } if turn == m.turn && id == next.id)
                }).map(|offset| start + offset)
                })
                .unwrap_or(log.entries.len());
            m.body(rows, state, log, start..end, width, expanded);
            start = if last { 0 } else { end };
        }
        if last {
            for entry in &log.entries {
                if let Entry::Interaction {
                    turn,
                    seq,
                    label,
                    receipt,
                } = entry
                    && (expanded || !receipt)
                    && turn == m.turn
                {
                    let mut detail = Line::new(&format!("interaction:{seq}"), 0);
                    detail.tone = Tone::Detail;
                    markdown::append(rows, detail, label, width);
                }
            }
        }
        if last
            && let Some(Entry::Outcome {
                kind,
                usage,
                permission_denied,
                rate_limited,
                context_overflow,
                ..
            }) = log
                .entries
                .iter()
                .rev()
                .find(|e| matches!(e,Entry::Outcome{turn,..} if turn==m.turn))
        {
            let mut text = outcome(Some(kind)).to_string();
            if *rate_limited && super::pi(state) {
                text = tr("Pi reached the provider rate limit. Review changes and wait before sending again.",
                          "Pi 已达到提供方的请求频率限制。请检查变更，稍后再发送。").into();
            } else if *context_overflow && super::pi(state) {
                text = tr(
                    "Pi context full. Check changes. Shorten input or start a new session.",
                    "Pi 上下文已满。请核对变更，缩短输入或新建会话。",
                )
                .into();
            } else if *rate_limited && super::grok(state) {
                text=tr("Grok reported a usage limit. Check history and changes. Wait for access before new work.", "Grok 已达到用量限制。请核对历史和变更，等待恢复后再开始新任务。").into();
            } else if *permission_denied && (super::pi(state) || super::rpi(state)) {
                text = tr("Command denied. Nothing ran.", "已拒绝，命令未执行。").into();
            } else if *permission_denied && super::grok(state) {
                text=if *kind=="turn.interrupted" {tr("Grok stopped without approval. Review changes and host permissions, then start a new session.","Grok 未获得审批，已停止。请核对变更和主机权限，再新建会话。")}else{tr("Grok denied an operation. Check host permissions and review changes before continuing.","Grok 已拒绝操作。继续前请检查主机权限并核对变更。")}.into();
            } else if super::grok(state) && kind == "turn.interrupted" {
                text=tr("Grok interrupted. Review partial changes and start a new session for new work.", "Grok 已中断。请核对已产生的变更，新任务请新建会话。").into();
            } else if *permission_denied && super::agy(state) {
                text=tr("AGY denied an operation. Check host permissions and review changes before continuing.", "AGY 已拒绝操作。继续前请检查主机权限并核对变更。").into();
            } else if *permission_denied {
                text.push_str(tr(
                    " · ACP permission request denied",
                    " · 已拒绝 ACP 权限请求",
                ));
            }
            if let Some(usage) = usage {
                let metrics = ui_format!(" · Historical usage · {usage}", " · 历史用量 · {usage}");
                // Keep the answer above the composer. Ctrl+O expands the
                // original per-turn metrics without losing their attribution.
                if !expanded
                    && super::has_tool_output(state)
                    && text.width() + metrics.width() > width
                {
                    text.push_str(tr(" · Ctrl+O historical usage", " · Ctrl+O 历史用量"));
                } else {
                    text.push_str(&metrics);
                }
            }
            let mut detail = Line::new(m.id, usize::MAX);
            detail.tone = Tone::Detail;
            append_outcome(rows, detail, &text, width);
        }
        if messages.peek().is_some() {
            lines(rows, m.id, usize::MAX - 1, "", width);
        }
    }
}

// Wrap the historical counters between measurements whenever possible.
// Preserve byte offsets for reading anchors across viewport changes.
fn append_outcome(rows: &mut Rows, mut detail: Line, text: &str, width: usize) {
    let mut start = 0;
    for (index, _) in text.match_indices("  ") {
        if text[start..index].width() > width {
            break;
        }
        let tail = &text[index + 2..];
        let end = index + 2 + tail.find("  ").unwrap_or(tail.len());
        if text[start..end].width() > width {
            detail.offset = start;
            markdown::append(rows, detail.clone(), &text[start..index], width);
            start = index + 2;
        }
    }
    detail.offset = start;
    markdown::append(rows, detail, &text[start..], width);
}

fn tool(rows: &mut Rows, state: &Snapshot, entry: &Entry, width: usize, expanded: bool) {
    let (turn, seq, name, text, result, truncated) = match entry {
        Entry::Tool {
            turn,
            seq,
            name,
            text,
            result,
            truncated,
            ..
        } => (
            turn,
            seq,
            name.as_deref().unwrap_or(tr("Tool", "工具")).to_owned(),
            text.as_str(),
            result,
            *truncated,
        ),
        Entry::Agent {
            turn,
            seq,
            id,
            result,
        } => (
            turn,
            seq,
            ui_format!("Subagent · {id}", "子 Agent · {id}"),
            "",
            result,
            false,
        ),
        _ => return,
    };
    let current = state
        .active_turn
        .as_ref()
        .is_some_and(|t| t.turn_id.as_str() == turn);
    let phase = if current {
        tr("Current", "本轮")
    } else {
        tr("History", "历史")
    };
    let marker = if text.is_empty() {
        ""
    } else if expanded {
        "[-]"
    } else {
        "[+]"
    };
    let status = result.as_deref().unwrap_or_else(|| {
        if current {
            label(state, None)
        } else {
            tr("Outcome unknown", "结果未知")
        }
    });
    let key = format!("tool:{seq}");
    let mut title = Line::new(&key, 0);
    title.tone = Tone::Heading;
    let hint = if text.is_empty() { "" } else { "  Ctrl+O" };
    let header = format!("  {marker} {phase} · {name} · {status}{hint}");
    markdown::append(rows, title, &header, width);
    if text.is_empty() {
        return;
    }
    let start = if expanded {
        0
    } else {
        text.rmatch_indices('\n').nth(2).map_or(0, |(at, _)| at + 1)
    };
    let mut offset = start;
    // A stream of very short lines must not evict the whole conversation.
    let mut remaining = 1024;
    let mut clipped_rows = false;
    for chunk in text[start..].split_inclusive('\n') {
        let raw = chunk.trim_end_matches(['\r', '\n']);
        let mut row = Line::new(&key, 1 + offset);
        row.tone = match raw.as_bytes().first() {
            Some(b'+') => Tone::Add,
            Some(b'-') => Tone::Remove,
            _ => Tone::Detail,
        };
        let line = if expanded {
            raw.into()
        } else {
            clipped(raw, width.saturating_sub(4))
        };
        if !markdown::bounded(rows, row, &format!("    {line}"), width, &mut remaining) {
            clipped_rows = true;
            break;
        }
        offset += chunk.len();
    }
    if truncated || clipped_rows {
        let notice = tr("Output truncated", "输出已截断");
        lines(
            rows,
            &key,
            usize::MAX,
            &format!("    … {notice} · {status}"),
            width,
        );
    }
}
