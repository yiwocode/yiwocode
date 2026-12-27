//! A decision belongs to the displayed revision and turn. Only a fresh
//! key after the final page can authorize an operation.
use super::{Command, Frame, Key, Snapshot, tr, wrap};
use crate::turns::Control;
use yiwocode_protocol::events::snapshot::Approval;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Approve,
    Interrupt,
}

pub(super) fn request(state: &Snapshot) -> Option<&Approval> {
    let [request] = state.approvals.as_slice() else {
        return None;
    };
    let turn = state.active_turn.as_ref()?;
    (request.can_respond
        && request.turn_id == turn.turn_id
        && turn.state.as_str() == "waiting_approval"
        && request
            .detail
            .as_ref()
            .is_some_and(|s| !s.as_str().trim().is_empty())
        && request
            .options
            .as_ref()?
            .iter()
            .any(|s| s.as_str() == "deny"))
    .then_some(request)
}

pub(super) fn interruptible(state: &Snapshot) -> bool {
    state.active_turn.as_ref().is_some_and(|turn| {
        matches!(
            turn.state.as_str(),
            "running" | "waiting_approval" | "waiting_input" | "accepted"
        )
    })
}

pub(super) struct Review {
    kind: Kind,
    turn: String,
    revision: u64,
    prompt: Option<String>,
    allow: bool,
    selected: usize,
    page: usize,
    size: (usize, usize),
    pages: usize,
}

impl Review {
    pub(super) fn open(state: &Snapshot, kind: Kind) -> Option<Self> {
        let turn = state.active_turn.as_ref()?;
        let approval = match kind {
            Kind::Approve => Some(request(state)?),
            Kind::Interrupt if interruptible(state) => None,
            _ => return None,
        };
        Some(Self {
            kind,
            turn: turn.turn_id.as_str().into(),
            revision: state.revision,
            prompt: approval.map(|p| p.approval_id.as_str().into()),
            allow: approval
                .and_then(|p| p.options.as_ref())
                .is_some_and(|v| v.iter().any(|s| s.as_str() == "allow")),
            selected: 0,
            page: 0,
            pages: 0,
            size: (0, 0),
        })
    }

    fn options(&self) -> Vec<&'static str> {
        match self.kind {
            Kind::Interrupt => vec![tr("Cancel", "取消"), tr("Interrupt this turn", "中断本轮")],
            Kind::Approve => {
                let mut options = vec![tr("Later", "稍后处理")];
                if self.allow {
                    options.push(tr("Allow once", "仅允许本次"));
                }
                options.push(tr("Deny", "拒绝"));
                options
            }
        }
    }

    pub(super) fn render(&mut self, frame: &mut Frame, state: &Snapshot) -> bool {
        let Some(turn) = &state.active_turn else {
            return false;
        };
        let binding = &state.binding;
        // Only the private coding owner can initiate these turns. Keep the
        // server's session-local actor reference for cross-device correlation.
        let requester = match turn.attribution.as_ref().and_then(|a| a.actor.as_ref()) {
            Some(actor) if !state.shared => {
                let channel = match actor.client_kind.as_str() {
                    "cli" => tr("Terminal", "终端"),
                    "web" => "Web",
                    _ => tr("Unknown client", "未知客户端"),
                };
                ui_format!(
                    "You (session owner) / {channel} / {}",
                    "你（会话所有者）/ {channel} / {}",
                    actor.actor_id.as_str()
                )
            }
            _ => tr("Unavailable", "不可用").into(),
        };
        let mut detail = vec![
            ui_format!("Session   {}", "会话      {}", state.session_id.as_str()),
            ui_format!("Turn      {}", "轮次      {}", self.turn),
            ui_format!("Requester {requester}", "发起人    {requester}"),
        ];
        // Escape terminal, bidi and zero-width controls in every sensitive preview.
        let escape = |s: &str| {
            let mut visible = String::new();
            for ch in s.chars() {
                if ch.is_ascii_graphic() || ch == ' ' {
                    visible.push(ch);
                } else {
                    visible.extend(ch.escape_debug());
                }
            }
            visible
        };
        if let (Some(host), Some(root)) = (&binding.host, &binding.root) {
            detail.push(format!(
                "{:<9} {} / {}",
                if super::rpi(state) || super::pi(state) {
                    if super::pi(state) { "Pi" } else { "RPi" }
                } else if super::acp(state) {
                    "ACP"
                } else if super::grok(state) {
                    "Grok"
                } else if super::agy(state) {
                    "AGY"
                } else if super::claude(state) {
                    "Claude Code"
                } else {
                    "Codex"
                },
                escape(host.as_str()),
                escape(root.as_str())
            ));
        }
        let heading = match self.kind {
            Kind::Approve => {
                let Some(operation) = request(state).and_then(|r| r.detail.as_ref()) else {
                    return false;
                };
                if let Some(id) = &self.prompt {
                    detail.push(ui_format!("Approval  #{id:.8}", "审批      #{id:.8}"));
                }
                detail.push(tr("Operation and scope", "操作与范围").into());
                for line in operation.as_str().split('\n') {
                    detail.push(format!("  {}", escape(line)));
                }
                detail.push(
                    if super::claude(state)
                        && operation
                            .as_str()
                            .starts_with("Claude Code · ReportFindings · ")
                    {
                        tr(
                            "Shares this report with the current model.",
                            "将这份报告发送给当前模型。",
                        )
                    } else if super::claude(state)
                        && operation
                            .as_str()
                            .starts_with("Claude Code · ScheduleWakeup · ")
                    {
                        tr(
                            "Schedules one follow-up in this turn. Additional model usage applies.",
                            "本轮安排一次后续请求，将增加模型用量。",
                        )
                    } else if super::claude(state)
                        && ["Claude Code · WebSearch · ", "Claude Code · WebFetch · "]
                            .iter()
                            .any(|prefix| operation.as_str().starts_with(prefix))
                    {
                        tr(
                            "Sends the request above to an external service.",
                            "会将上方请求发送给外部服务。",
                        )
                    } else if (super::rpi(state) && operation.as_str().contains("\nHost access · "))
                        || (super::pi(state)
                            && operation
                                .as_str()
                                .lines()
                                .nth(1)
                                .is_some_and(|line| line.starts_with("Host access · ")))
                    {
                        tr(
                            "! Runs on the host. May access other files and the network.",
                            "! 在主机上运行，可能访问其他文件和网络。",
                        )
                    } else if super::claude(state)
                        && operation.as_str().starts_with("Claude Code · Read\n")
                        || super::rpi(state) && operation.as_str().starts_with("RPi · read\n")
                        || super::pi(state)
                            && operation
                                .as_str()
                                .lines()
                                .nth(1)
                                .is_some_and(|s| s.starts_with("Read "))
                    {
                        tr(
                            "! Shares the requested file content with this model.",
                            "! 将向当前模型发送所请求的文件内容。",
                        )
                    } else if super::pi(state)
                        && operation.as_str().lines().nth(1)
                            == Some("Search the workspace (read-only)")
                    {
                        tr(
                            "! Shares search results with this model.",
                            "! 将搜索结果发送给当前模型。",
                        )
                    } else {
                        tr(
                            "! This operation can run tools or change files.",
                            "! 此操作可能运行工具或改动文件。",
                        )
                    }
                    .into(),
                );
                tr("Native approval", "处理原生审批")
            }
            Kind::Interrupt => {
                detail.push(
                    tr(
                        "! Completed changes remain. Queued messages are kept.",
                        "! 已完成的修改不会撤销。排队消息仍会保留。",
                    )
                    .into(),
                );
                tr("Review interruption", "核对中断目标")
            }
        };
        frame.title = format!("{heading} · {}", frame.title);
        let options = self.options();
        let height = frame.height.saturating_sub(options.len() + 2);
        if frame.width < 48 || height < 2 {
            frame.keys = tr(" Enlarge terminal   Esc cancel ", " 请放大终端   Esc 取消 ").into();
            self.page = 0;
            self.pages = 0;
            self.selected = 0;
            return false;
        }
        if std::mem::replace(&mut self.size, (frame.width, frame.height))
            != (frame.width, frame.height)
        {
            self.page = 0;
            self.selected = 0;
        }
        let mut rows = Vec::new();
        for line in detail {
            wrap(&mut rows, &line, frame.width);
        }
        let total = rows.len().div_ceil(height);
        self.pages = total;
        let page = self.page.min(total - 1);
        frame
            .rows
            .extend(rows.into_iter().skip(page * height).take(height));
        frame.rows.push(if total > 1 {
            format!("PgUp / PgDn   {} / {total}", page + 1)
        } else {
            String::new()
        });
        let last = page + 1 == total;
        if !last {
            self.selected = 0;
            frame.keys = tr(
                " PgDn review next page   Esc cancel ",
                " PgDn 核对下一页   Esc 取消 ",
            )
            .into();
            return false;
        }
        for (i, label) in options.into_iter().enumerate() {
            let mark = if self.selected == i { "> " } else { "  " };
            frame.rows.push(format!("{mark}{label}"));
        }
        frame.keys = tr(
            " j/k choose   Enter decide   Esc cancel ",
            " j/k 选择   Enter 执行所选决定   Esc 取消 ",
        )
        .into();
        true
    }

    pub(super) fn input(&mut self, key: Key, confirmed: bool, state: &Snapshot) -> Command {
        match key {
            Key::Esc => return Command::Back,
            Key::PageUp => self.page = self.page.saturating_sub(1),
            Key::PageDown if self.page + 1 < self.pages => self.page += 1,
            // Only Enter requires an empty input queue after drawing. Dropping
            // navigation in a burst can turn the second Down (Deny) into Allow.
            _ if self.page + 1 != self.pages => (),
            Key::Down | Key::Char('j') => {
                self.selected = (self.selected + 1).min(self.options().len() - 1)
            }
            Key::Up | Key::Char('k') => self.selected = self.selected.saturating_sub(1),
            Key::Enter if !confirmed => (),
            Key::Enter if self.selected == 0 => return Command::Back,
            Key::Enter
                if state.revision == self.revision
                    && state
                        .active_turn
                        .as_ref()
                        .is_some_and(|t| t.turn_id.as_str() == self.turn) =>
            {
                match &self.prompt {
                    None if interruptible(state) => return Command::Interrupt(self.turn.clone()),
                    Some(prompt)
                        if request(state).is_some_and(|p| p.approval_id.as_str() == prompt) =>
                    {
                        return Command::Respond(Control::Approval {
                            turn: self.turn.clone(),
                            prompt: prompt.clone(),
                            allow: self.allow && self.selected == 1,
                        });
                    }
                    _ => (),
                }
            }
            _ => (),
        }
        Command::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pending() -> Snapshot {
        serde_json::from_value(json!({
            "serverId":"server", "sessionId":"session","epoch":"epoch","throughSeq":1,
            "state":"active","revision":1,
            "binding":{"bindingId":"b","profileId":"codex-2","profileRevision":3,
                       "provider":"codex","model":"model","effort":"low","host":"host","root":"root"},
            "activeTurn":{"turnId":"first","state":"waiting_approval"},
            "approvals":[{"approvalId":"p","turnId":"first","canRespond":true,
                          "options":["deny"],"detail":"line\n".repeat(24)+"last\u{1b}"}],
            "handoff":null,"openItems":[],"recentItems":[],"inputs":[],"queue":[],"dispatches":[]
        })).unwrap()
    }

    #[test]
    fn archived_acp_preserves_the_transcript_without_enabling_input() {
        let mut state = pending();
        state.binding.profile_id = String::from("acp").try_into().unwrap();
        state.binding.provider = Some(String::from("acp").try_into().unwrap());
        state.binding.model = Some(String::from("local/model").try_into().unwrap());
        state.binding.effort = Some(String::from("default").try_into().unwrap());
        state.active_turn = None;
        state.approvals.clear();
        assert!(super::super::enabled(&state));
        state.state = String::from("archived").try_into().unwrap();
        assert!(super::super::transcript(&state));
        assert!(!super::super::enabled(&state));
        state.shared = true;
        assert!(!super::super::transcript(&state));
    }

    #[test]
    fn rpi_approval_requires_a_complete_current_binding() {
        let mut state = pending();
        state.binding.profile_id = String::from("rpi").try_into().unwrap();
        state.binding.profile_revision = 1;
        state.binding.model = Some(String::from("provider/model").try_into().unwrap());
        assert!(super::super::profile(&state));
        assert!(!super::super::enabled(&state));
        state.binding.provider = Some(String::from("rpi").try_into().unwrap());
        assert!(super::super::enabled(&state));
        assert!(Review::open(&state, Kind::Approve).is_some());
        assert!(Review::open(&state, Kind::Interrupt).is_some());
        state.binding.profile_revision = 2;
        assert!(super::super::enabled(&state));
        state.binding.profile_revision = 0;
        assert!(!super::super::enabled(&state));
        state.binding.profile_revision = 1;
        state.shared = true;
        assert!(!super::super::enabled(&state));
        state.shared = false;
        state.binding.profile_id = String::from("rpi-history").try_into().unwrap();
        assert!(!super::super::enabled(&state));
    }

    #[test]
    fn pi_search_explains_disclosure_without_suggesting_write_access() {
        let mut state = pending();
        state.binding.profile_id = String::from("pi").try_into().unwrap();
        state.binding.provider = Some(String::from("pi").try_into().unwrap());
        state.approvals[0].detail = Some(
            String::from("Pi · atlas\nSearch the workspace (read-only)\n{}")
                .try_into()
                .unwrap(),
        );
        let mut frame = Frame {
            width: 80,
            height: 24,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        let mut review = Review::open(&state, Kind::Approve).unwrap();
        assert!(review.render(&mut frame, &state));
        let text = frame.rows.join("\n");
        assert!(text.contains("Shares search results"));
        assert!(!text.contains("change files"));
    }

    #[test]
    fn claude_report_approval_names_the_effect_without_claiming_execution() {
        let mut state = pending();
        state.binding.profile_id = String::from("claude").try_into().unwrap();
        state.binding.provider = Some(String::from("claude").try_into().unwrap());
        state.binding.profile_revision = 1;
        state.approvals[0].detail = Some(
            String::from(
                "Claude Code · ReportFindings · Submit this review to the current session\n{}",
            )
            .try_into()
            .unwrap(),
        );
        let mut review = Review::open(&state, Kind::Approve).unwrap();
        let mut frame = Frame {
            width: 120,
            height: 36,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        assert!(review.render(&mut frame, &state));
        let text = frame.rows.join("\n");
        assert!(text.contains("Shares this report"));
        assert!(!text.contains("run tools or change files"));
        state.approvals[0].detail = Some(
            String::from("Claude Code · WebSearch · Public search")
                .try_into()
                .unwrap(),
        );
        let mut review = Review::open(&state, Kind::Approve).unwrap();
        frame.rows.clear();
        assert!(review.render(&mut frame, &state));
        let text = frame.rows.join("\n");
        assert!(text.contains("external service"));
        assert!(!text.contains("run tools or change files"));
    }

    #[test]
    fn only_a_reviewed_current_option_can_be_submitted() {
        let state = pending();
        let mut review = Review::open(&state, Kind::Approve).unwrap();
        let mut frame = Frame {
            width: 77,
            height: 20,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        assert!(!review.render(&mut frame, &state));
        assert!(matches!(
            review.input(Key::Down, false, &state),
            Command::Stay
        ));
        assert!(matches!(
            review.input(Key::Enter, false, &state),
            Command::Stay
        ));
        assert!(matches!(
            review.input(Key::PageDown, false, &state),
            Command::Stay
        ));
        frame.rows.clear();
        assert!(review.render(&mut frame, &state));
        assert!(frame.rows.iter().any(|row| row.contains("last\\u{1b}")));
        assert_eq!(review.options().len(), 2);
        assert!(matches!(
            review.input(Key::Enter, true, &state),
            Command::Back
        ));
        review.input(Key::Down, true, &state);
        assert!(matches!(
            review.input(Key::Enter, true, &state),
            Command::Respond(Control::Approval { allow: false, .. })
        ));
    }

    #[test]
    fn changes_invalidate_open_decisions_and_incomplete_targets_are_read_only() {
        let state = pending();
        let mut changed = pending();
        assert!(super::super::enabled(&state));
        changed.shared = true;
        assert!(!super::super::enabled(&changed));
        changed.shared = false;
        changed.binding.root = None;
        assert!(!super::super::enabled(&changed));
        changed.approvals[0].detail = None;
        assert!(Review::open(&changed, Kind::Approve).is_none());
        let mut editor = super::super::Editor::default();
        editor.review(&state, Kind::Approve);
        editor.refresh(&state, &changed);
        assert!(matches!(editor.focus, super::super::Focus::Stale));

        let mut stop = Review::open(&state, Kind::Interrupt).unwrap();
        let mut frame = Frame {
            width: 77,
            height: 20,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        assert!(stop.render(&mut frame, &state));
        assert!(matches!(
            stop.input(Key::Enter, true, &state),
            Command::Back
        ));
        stop.input(Key::Down, true, &state);
        changed.active_turn.as_mut().unwrap().turn_id = String::from("new").try_into().unwrap();
        assert!(matches!(
            stop.input(Key::Enter, true, &changed),
            Command::Stay
        ));
    }
}
