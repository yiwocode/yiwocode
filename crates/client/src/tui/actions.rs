//! Each editor and confirmation pins its original snapshot and target.
//! A stale editor remains modal so typing cannot become a room shortcut.
use super::{Frame, Key, history::confirm};
use crate::presentation::text as tr;
use crate::turns::reconcile::{Evidence, Frozen, RISK};
use crate::{connections::Position, turns::Control};
use crossterm::event::Event;
use yiwocode_protocol::events::snapshot::Snapshot;
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) enum Actions {
    #[default]
    List,
    Edit(Pending),
    Review(Pending),
    Stale,
}

pub(super) struct Pending {
    key: char,
    revision: u64,
    pub action: Control,
    pub text: Zeroizing<String>,
}

fn select(state: &Snapshot, selected: Option<&str>, key: char) -> Option<Control> {
    if state.state.as_str() != "active" {
        return None;
    }
    let turn = state.active_turn.as_ref();
    let waiting = turn.filter(|t| matches!(t.state.as_str(), "waiting_input" | "waiting_approval"));
    if key == 'p' {
        let [prompt] = state.inputs.as_slice() else {
            return None;
        };
        if prompt.turn_id != waiting?.turn_id {
            return None;
        }
        return Some(Control::Input {
            turn: prompt.turn_id.as_str().into(),
            prompt: prompt.input_id.as_str().into(),
        });
    }
    if matches!(key, 'a' | 'd') {
        let [prompt] = state.approvals.as_slice() else {
            return None;
        };
        let allow = key == 'a';
        let decision = if allow { "allow" } else { "deny" };
        if !prompt.can_respond
            || prompt.turn_id != waiting?.turn_id
            || !prompt
                .options
                .as_ref()?
                .iter()
                .any(|s| s.as_str() == decision)
        {
            return None;
        }
        return Some(Control::Approval {
            turn: prompt.turn_id.as_str().into(),
            prompt: prompt.approval_id.as_str().into(),
            allow,
        });
    }
    if state.shared {
        return None;
    }
    match key {
        'r' => Frozen::current(state).map(Control::Resolve),
        'n' if state.queue.len() < 64 && !turn.is_some_and(|t| t.state.as_str() == "unknown") => {
            Some(Control::Add(state.binding.binding_id.as_str().into()))
        }
        'x' | 'e' => {
            let entry = state
                .queue
                .iter()
                .find(|q| Some(q.entry_id.as_str()) == selected)?;
            if entry.binding_id != state.binding.binding_id {
                return None;
            }
            let id = entry.entry_id.as_str().to_owned();
            match (key, entry.state.as_str()) {
                ('e', "queued") => Some(Control::Replace(id)),
                ('x', "queued" | "claimed" | "blocked") => Some(Control::Cancel(id)),
                _ => None,
            }
        }
        's' | 'f' => {
            let turn = turn?;
            let action = if key == 's' {
                Control::Steer(turn.turn_id.as_str().into())
            } else {
                Control::FollowUp(turn.turn_id.as_str().into())
            };
            turn.live_actions
                .iter()
                .any(|a| a.as_str() == action.operation())
                .then_some(action)
        }
        _ => None,
    }
}

fn index(state: &Snapshot, pos: &Position) -> usize {
    state
        .queue
        .iter()
        .position(|item| Some(item.entry_id.as_str()) == pos.selected.as_deref())
        .unwrap_or(0)
}

impl Actions {
    pub(super) fn reviewing_unknown(&self) -> bool {
        matches!(self,Self::Review(p) if matches!(p.action,Control::Resolve(_)) && p.text.is_empty())
    }
    pub(super) fn list(&self) -> bool {
        matches!(self, Self::List)
    }
    pub(super) fn refresh(&mut self, state: &Snapshot, pos: &mut Position) {
        pos.selected = state
            .queue
            .get(index(state, pos))
            .map(|q| q.entry_id.as_str().to_owned());
        if let Self::Edit(p) | Self::Review(p) = self
            && (p.revision != state.revision
                || select(state, pos.selected.as_deref(), p.key).as_ref() != Some(&p.action))
        {
            *self = Self::Stale;
        }
    }

    pub(super) fn render(
        &self,
        frame: &mut Frame,
        state: &Snapshot,
        pos: &Position,
        notice: &str,
        evidence: &[Evidence],
    ) -> bool {
        frame.title = tr("Work controls", "工作控制").into();
        frame.rows.push(ui_format!(
            "Server  {}",
            "服务  {}",
            state.server_id.as_str()
        ));
        frame.rows.push(ui_format!(
            "Session {}   revision {}",
            "会话 {}   版本 {}",
            state.session_id.as_str(),
            state.revision
        ));
        if let Some(turn) = &state.active_turn {
            frame.rows.push(ui_format!(
                "Turn    {}   {}",
                "轮次    {}   {}",
                turn.turn_id.as_str(),
                turn.state.as_str()
            ));
        }
        match self {
            Self::List => {
                if !notice.is_empty() {
                    frame.rows.push(notice.into());
                }
                if Frozen::current(state).is_some() {
                    frame
                        .rows
                        .push(tr("r review unknown dispatch", "r 核对未知派发").into());
                }
                if !state.shared {
                    frame.rows.push(
                        tr(
                            "n add to queue   j/k select   e replace   x cancel",
                            "n 加入队列   j/k 选择   e 替换   x 取消",
                        )
                        .into(),
                    );
                    if let Some(turn) = &state.active_turn {
                        for action in &turn.live_actions {
                            frame.rows.push(
                                if action.as_str() == "turn.steer" {
                                    tr("s steer current turn", "s 引导当前轮次")
                                } else {
                                    tr("f native follow-up", "f 原生跟进")
                                }
                                .into(),
                            );
                        }
                    }
                }
                for (key, label) in [
                    ('a', tr("a allow once", "a 允许一次")),
                    ('d', tr("d deny", "d 拒绝")),
                    ('p', tr("p answer input", "p 答复")),
                ] {
                    if let Some(action) = select(state, pos.selected.as_deref(), key) {
                        frame.rows.push(format!("{label}   {}", action.reference()));
                    }
                }
                let current = index(state, pos);
                let available = frame.height.saturating_sub(frame.rows.len());
                let start = (current + 1).saturating_sub(available);
                for (i, item) in state.queue.iter().enumerate().skip(start).take(available) {
                    frame.rows.push(format!(
                        "{} {}   {}   {}",
                        if i == current { ">" } else { " " },
                        i + 1,
                        item.entry_id.as_str(),
                        item.state.as_str()
                    ));
                }
                frame.keys = tr(" Esc back to timeline ", " Esc 返回时间线 ").into();
            }
            Self::Edit(p) => {
                let label = match &p.action {
                    Control::Add(_) => tr("Queue text", "队列文本"),
                    Control::Replace(_) => tr("Replacement text", "替换文本"),
                    Control::Input { .. } => tr("Requested input", "请求输入"),
                    _ => tr("Live text", "即时文本"),
                };
                frame
                    .rows
                    .push(format!("{label}   {}", p.action.operation()));
                if let Control::Input { .. } = p.action
                    && let Some(prompt) = state.inputs.first()
                {
                    frame.rows.push(
                        tr(
                            "Ordinary input only. Never enter credentials.",
                            "仅输入普通文本。切勿输入凭据。",
                        )
                        .into(),
                    );
                    frame
                        .rows
                        .push(ui_format!("Prompt: {}", "提示：{}", prompt.prompt.as_str()));
                }
                frame.rows.push(format!("> {}", p.text.as_str()));
                if !notice.is_empty() {
                    frame.rows.push(notice.into());
                }
                frame.keys = tr(" Enter review   Esc discard ", " Enter 复核   Esc 放弃 ").into();
            }
            Self::Review(p) => {
                frame
                    .rows
                    .push(ui_format!("Target  {}", "目标  {}", p.action.reference()));
                if let Control::Resolve(target) = &p.action {
                    frame.rows.push(ui_format!(
                        "Binding {}   {}",
                        "绑定 {}   {}",
                        target.binding,
                        target.operation
                    ));
                    frame.rows.push(ui_format!(
                        "Through {}   epoch {}",
                        "进度 {}   周期 {}",
                        target.through,
                        state.epoch.as_str()
                    ));
                    for row in evidence {
                        frame.rows.push(format!("#{} {}", row.seq, row.kind));
                    }
                    frame
                        .rows
                        .push(tr(RISK, "任务可能已执行。重复操作可能造成重复效果。").into());
                    frame.rows.push(
                        tr(
                            "Close tracking only. No retry. Outcome stays unknown.",
                            "仅结束跟踪。不会重试，结果仍未知。",
                        )
                        .into(),
                    );
                    frame.rows.push(
                        tr(
                            "Type the target ID to accept this risk.",
                            "输入目标 ID 接受此风险。",
                        )
                        .into(),
                    );
                    frame.rows.push(format!("> {}", p.text.as_str()));
                    if !notice.is_empty() {
                        frame.rows.push(notice.into());
                    }
                    return confirm(
                        frame,
                        tr(
                            " Enter close tracking   Esc cancel   v files ",
                            " Enter 结束跟踪   Esc 取消   v 文件 ",
                        )
                        .into(),
                    );
                }
                let detail = match &p.action {
                    Control::Approval { allow: true, .. } => tr(
                        "Allow fixture tool once in the active Mock turn",
                        "允许当前 Mock 轮次使用一次测试工具",
                    ),
                    Control::Approval { allow: false, .. } => tr(
                        "Deny and interrupt the active Mock turn",
                        "拒绝并中断当前 Mock 轮次",
                    ),
                    Control::Cancel(_) => tr("Cancel the selected queue entry", "取消选中的队列项"),
                    _ => tr("Submit the reviewed text", "提交已复核的文本"),
                };
                frame.rows.push(detail.into());
                if !p.text.is_empty() {
                    frame
                        .rows
                        .push(ui_format!("Text bytes: {}", "文本字节数：{}", p.text.len()));
                    // Prefix every line and bound by UTF-8 bytes, like confirm.
                    // Review cannot authorize text below the visible area.
                    for line in p.text.split('\n') {
                        let mut row = String::from("> ");
                        for c in line.chars() {
                            if row.len() + c.len_utf8() > frame.width.max(6) {
                                frame.rows.push(row);
                                row = String::from("  ");
                            }
                            row.push(c);
                        }
                        frame.rows.push(row);
                    }
                }
                return confirm(
                    frame,
                    ui_format!(
                        " y confirm {}   Esc cancel ",
                        " y 确认 {}   Esc 取消 ",
                        p.action.operation()
                    ),
                );
            }
            Self::Stale => {
                frame
                    .rows
                    .push(tr("Request changed. Nothing sent.", "请求已变更。未发送。").into());
                frame.keys = tr(" Esc review current state ", " Esc 查看当前状态 ").into();
            }
        }
        false
    }

    pub(super) fn input(
        &mut self,
        state: &Snapshot,
        pos: &mut Position,
        event: Event,
        confirmed: bool,
        notice: &mut String,
    ) -> Option<Pending> {
        self.refresh(state, pos);
        if matches!(event, Event::Key(k) if k.code == Key::Esc) {
            *self = match std::mem::take(self) {
                Self::Review(p)
                    if !matches!(p.action, Control::Resolve(_)) && !p.text.is_empty() =>
                {
                    Self::Edit(p)
                }
                _ => Self::List,
            };
            notice.clear();
            return None;
        }
        match self {
            Self::List => {
                let Event::Key(key) = event else { return None };
                notice.clear();
                if matches!(key.code, Key::Char('j' | 'k') | Key::Down | Key::Up) {
                    let i = index(state, pos);
                    let next = if matches!(key.code, Key::Char('j') | Key::Down) {
                        i + 1
                    } else {
                        i.saturating_sub(1)
                    };
                    if let Some(q) = state.queue.get(next) {
                        pos.selected = Some(q.entry_id.as_str().into());
                    }
                    return None;
                }
                let Key::Char(key) = key.code else {
                    return None;
                };
                let Some(action) = select(state, pos.selected.as_deref(), key) else {
                    *notice = match key {
                        's' => "Guidance unavailable",
                        'f' => "Native follow-up unavailable",
                        _ => "Action unavailable",
                    }
                    .into();
                    return None;
                };
                let p = Pending {
                    key,
                    revision: state.revision,
                    action,
                    text: Zeroizing::new(String::new()),
                };
                *self = if matches!(
                    p.action,
                    Control::Approval { .. } | Control::Cancel(_) | Control::Resolve(_)
                ) {
                    Self::Review(p)
                } else {
                    Self::Edit(p)
                };
            }
            Self::Edit(p) => {
                let mut ch = [0; 4];
                let text = match &event {
                    Event::Key(k) => match k.code {
                        Key::Backspace => {
                            p.text.pop();
                            return None;
                        }
                        Key::Enter if !p.text.trim().is_empty() => {
                            if let Self::Edit(current) = std::mem::take(self) {
                                *self = Self::Review(current);
                            }
                            return None;
                        }
                        Key::Char(c) => c.encode_utf8(&mut ch),
                        _ => return None,
                    },
                    Event::Paste(s) => s.as_str(),
                    _ => return None,
                };
                if text.len() + p.text.len() <= 8192 {
                    p.text.push_str(text);
                } else {
                    *notice = "Input limit reached".into();
                }
            }
            Self::Review(p) if matches!(p.action, Control::Resolve(_)) => {
                if matches!(event, Event::Paste(_)) {
                    p.text.clear();
                    *notice = "Type the target ID manually.".into();
                    return None;
                }
                let Event::Key(k) = event else { return None };
                let plain = k.modifiers.is_empty();
                match k.code {
                    Key::Char(c) if plain && c.is_ascii_hexdigit() && p.text.len() < 32 => {
                        notice.clear();
                        p.text.push(c);
                    }
                    Key::Char(_) => {
                        // Preserve invalid input as a bounded mismatch.
                        if p.text.len() <= 32 {
                            p.text.push('?');
                        }
                    }
                    Key::Backspace if plain => {
                        p.text.pop();
                    }
                    Key::Enter if plain && confirmed && p.text.as_str() == p.action.reference() => {
                        if let Self::Review(current) = std::mem::take(self) {
                            return Some(current);
                        }
                    }
                    Key::Enter if plain && confirmed => {
                        p.text.clear();
                        *notice = "ID mismatch. Nothing sent.".into();
                    }
                    _ => (),
                }
            }
            Self::Review(_)
                if confirmed
                    && matches!(event, Event::Key(k) if k.code == Key::Char('y') && k.modifiers.is_empty()) =>
            {
                if let Self::Review(p) = std::mem::take(self) {
                    return Some(p);
                }
            }
            _ => (),
        }
        None
    }
}
