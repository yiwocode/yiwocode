//! One delivery choice belongs to one active turn. Editing a queue entry or
//! answering a prompt never borrows the ordinary draft as its input buffer.
use super::{
    Command, Control, Delivery, Event, Flags, Focus, Frame, Key, KeyEventKind, KeyModifiers, Kind,
    Room, Snapshot, editor, review, tr, wrap,
};
use crate::{
    connections::{DeferredReply, Position},
    tui::screen::visible,
};
use yiwocode_protocol::events::snapshot::{Input, QueueEntry, ReplyFormat};

pub(super) fn question(state: &Snapshot) -> Option<&Input> {
    let [input] = state.inputs.as_slice() else {
        return None;
    };
    let turn = state.active_turn.as_ref()?;
    (turn.state.as_str() == "waiting_input"
        && turn.turn_id == input.turn_id
        && !input.prompt.as_str().trim().is_empty())
    .then_some(input)
}

fn text_only(text: &str, state: &Snapshot) -> bool {
    if (super::acp(state) || super::grok(state)) && text.trim_start().starts_with('!') {
        return false;
    }
    let literal = super::pi(state)
        || super::claude(state)
        || state.binding.profile_id.as_str().starts_with("codex");
    use yiwocode_protocol::native::slash::{Route, resolve};
    !text.trim().is_empty()
        && text.len() <= 4096
        && !text.contains('\0')
        && match resolve(text, &[], None) {
            Route::Text(_) => true,
            Route::Literal(_) => literal,
            _ => false,
        }
}

impl Room {
    pub(in crate::tui) fn can_submit_draft(&self) -> bool {
        self.editor_active()
            && !super::frozen(self.snapshot())
            && self.grok_draft_only().is_none()
            && (self.snapshot().active_turn.is_none() || self.position.delivery.is_some())
    }

    pub(in crate::tui) fn action_target(&self) -> (Option<String>, Flags) {
        (
            self.snapshot()
                .active_turn
                .as_ref()
                .map(|t| t.turn_id.as_str().into()),
            self.menu_flags(),
        )
    }

    pub(in crate::tui) fn choose_delivery(&mut self, mode: Delivery) {
        if let Some(turn) = &self.snapshot().active_turn {
            self.position.delivery = Some((turn.turn_id.as_str().into(), mode));
            self.coding.waiting_to_send = false;
            self.notice.clear();
            self.check_work();
        }
    }

    pub(in crate::tui::live) fn check_work(&mut self) {
        let state = self.replay.snapshot();
        if let Some((turn, mode)) = &self.position.delivery {
            let flags = self.menu_flags();
            let valid = state
                .active_turn
                .as_ref()
                .is_some_and(|t| t.turn_id.as_str() == turn)
                && match mode {
                    Delivery::Queue => flags.platform,
                    Delivery::Steer => flags.steer,
                    Delivery::FollowUp => flags.follow_up,
                    Delivery::Changed => false,
                };
            if !valid {
                self.position.delivery = Some((turn.clone(), Delivery::Changed));
            }
        }
        if let Some(answer) = &self.position.answer
            && !question(state).is_some_and(|input| {
                input.turn_id.as_str() == answer.turn && input.input_id.as_str() == answer.prompt
            })
        {
            self.position.answer = None;
        }
    }

    pub(super) fn delivery_command(&mut self) -> Option<Command> {
        self.check_work();
        let (turn, mode) = self.position.delivery.as_ref()?;
        let control = match mode {
            Delivery::Queue => Control::Add(self.snapshot().binding.binding_id.as_str().into()),
            Delivery::Steer => Control::Steer(turn.clone()),
            Delivery::FollowUp => Control::FollowUp(turn.clone()),
            Delivery::Changed => return None,
        };
        if self.position.context.active()
            || self.settings.changed()
            || !text_only(&self.draft, self.snapshot())
        {
            self.notice = tr(
                "Text only, 1–4096 bytes. Remove files, overrides or commands. Draft kept.",
                "仅限 1–4096 字节正文。请移除文件、参数或命令。草稿已保留。",
            )
            .into();
            return None;
        }
        Some(Command::Apply(control, self.draft.clone()))
    }

    pub(super) fn applied(&mut self, control: Control) {
        self.coding.focus = Focus::Draft;
        if matches!(
            control,
            Control::Add(_) | Control::Steer(_) | Control::FollowUp(_)
        ) {
            self.take_message();
            self.position.delivery = None;
        }
        self.notice = match control {
            Control::Add(_) => tr("Platform queue accepted.", "平台已受理排队。"),
            Control::Steer(_) => tr(
                "Steer accepted. Check the agent response.",
                "已受理 Steer，请核对 Agent 结果。",
            ),
            Control::FollowUp(_) => tr(
                "Follow-up accepted. Check the agent response.",
                "已受理 Follow-up，请核对 Agent 结果。",
            ),
            Control::Replace(_) => tr("Queue updated.", "队列已更新。"),
            Control::Cancel(_) => tr(
                "Queue entry cancelled. Current work continues.",
                "已撤回排队消息，当前任务不受影响。",
            ),
            Control::Input { .. } => {
                self.position.answer = None;
                tr(
                    "Reply accepted. Check the agent response.",
                    "回答已受理，请核对 Agent 结果。",
                )
            }
            _ => tr("Request accepted.", "请求已受理。"),
        }
        .into();
        self.coding.receipt_notice = Some(self.notice.clone());
    }

    pub(in crate::tui) fn open_question(&mut self) {
        self.check_work();
        if let Some(q) = question(self.snapshot()) {
            let text = self
                .position
                .answer
                .as_ref()
                .map_or_else(String::new, |answer| answer.text.clone());
            self.coding.focus = Focus::Work(Panel::new(
                Mode::Answer {
                    turn: q.turn_id.as_str().into(),
                    prompt: q.input_id.as_str().into(),
                },
                text,
            ));
            self.notice.clear();
        }
    }

    pub(in crate::tui) fn open_approval(&mut self) {
        self.coding.review(self.replay.snapshot(), Kind::Approve);
    }

    pub(super) fn open_queue(&mut self) {
        let state = self.snapshot();
        if !state.queue.is_empty() {
            let index = state
                .queue
                .iter()
                .position(|q| Some(q.entry_id.as_str()) == self.position.selected.as_deref())
                .unwrap_or(0);
            self.coding.focus = Focus::Work(Panel::new(Mode::Queue(index), String::new()));
            self.notice.clear();
        }
    }
}

enum Mode {
    Queue(usize),
    Edit(String),
    Answer { turn: String, prompt: String },
}

pub(super) struct Panel {
    mode: Mode,
    text: String,
    caret: usize,
    width: usize,
    offset: usize,
    page: usize,
    last: bool,
    warning: &'static str,
}

impl Panel {
    fn new(mode: Mode, text: String) -> Self {
        Self {
            mode,
            caret: text.len(),
            text,
            width: 0,
            offset: 0,
            page: 0,
            last: false,
            warning: "",
        }
    }

    pub(super) fn stale(&self, before: &Snapshot, after: &Snapshot) -> bool {
        match &self.mode {
            Mode::Answer { .. } => question(before) != question(after),
            Mode::Queue(_) | Mode::Edit(_) => {
                before.queue != after.queue
                    || before.revision != after.revision
                    || before.active_turn != after.active_turn
            }
        }
    }

    fn entry(state: &Snapshot, index: usize) -> Option<&QueueEntry> {
        state
            .queue
            .get(index)
            .filter(|q| q.binding_id == state.binding.binding_id && q.text.is_some())
    }

    pub(super) fn input(
        &mut self,
        event: Event,
        confirmed: bool,
        state: &Snapshot,
        pos: &mut Position,
    ) -> Command {
        let key = match event {
            Event::Paste(text) if !matches!(self.mode, Mode::Queue(_)) => {
                self.insert(&text);
                self.remember(pos);
                return Command::Stay;
            }
            Event::Key(key) if key.kind == KeyEventKind::Press => key,
            _ => return Command::Stay,
        };
        let plain = key.modifiers.is_empty();
        if plain {
            match key.code {
                Key::Esc => return Command::Back,
                Key::PageUp => self.offset = self.offset.saturating_sub(self.page),
                Key::PageDown if !self.last => self.offset += self.page,
                _ => (),
            }
        }
        if let Mode::Queue(index) = self.mode {
            if !plain {
                return Command::Stay;
            }
            let entry = Self::entry(state, index);
            match key.code {
                Key::Char('j') | Key::Down | Key::Char('k') | Key::Up => {
                    let i = if matches!(key.code, Key::Down | Key::Char('j')) {
                        (index + 1).min(state.queue.len().saturating_sub(1))
                    } else {
                        index.saturating_sub(1)
                    };
                    pos.selected = state.queue.get(i).map(|q| q.entry_id.as_str().into());
                    self.mode = Mode::Queue(i);
                    self.offset = 0;
                }
                Key::Char('e')
                    if let Some(q) = entry
                        && q.state.as_str() == "queued" =>
                {
                    *self = Self::new(
                        Mode::Edit(q.entry_id.as_str().into()),
                        q.text.clone().unwrap_or_default(),
                    );
                }
                Key::Char('x')
                    if confirmed
                        && self.last
                        && let Some(q) = entry
                        && cancellable(q) =>
                {
                    return Command::Apply(
                        Control::Cancel(q.entry_id.as_str().into()),
                        String::new(),
                    );
                }
                Key::Char('s') if review::interruptible(state) => return Command::ReviewStop,
                _ => (),
            }
            return Command::Stay;
        }

        match key.code {
            Key::Char('j') if key.modifiers == KeyModifiers::CONTROL => self.insert("\n"),
            Key::Char(c) if !c.is_control() && (plain || key.modifiers == KeyModifiers::SHIFT) => {
                self.insert(c.encode_utf8(&mut [0; 4]))
            }
            Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
            | Key::Home
            | Key::End
            | Key::Delete
            | Key::Backspace
                if plain =>
            {
                self.caret = editor::movement(&mut self.text, self.caret, key.code, self.width);
                self.warning = "";
            }
            Key::Enter if plain && confirmed && self.last => match &self.mode {
                Mode::Answer { turn, prompt } if let Some(q) = question(state) => {
                    if let Some(format) = &q.reply_format {
                        let choice = match format {
                            ReplyFormat::Select { options } => self
                                .text
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|n| n.checked_sub(1))
                                .and_then(|i| options.get(i)),
                            _ => Some(&self.text),
                        };
                        if let Some(answer) = choice.filter(|s| format.accepts(s)) {
                            return Command::Apply(
                                Control::Input {
                                    turn: turn.clone(),
                                    prompt: prompt.clone(),
                                },
                                answer.clone(),
                            );
                        }
                        self.warning = tr(
                            "Check the requested answer format.",
                            "请检查要求的回答格式。",
                        );
                    } else if self.text.lines().count()
                        != usize::from(q.question_count.unwrap_or(1))
                        || self.text.lines().any(|line| line.trim().is_empty())
                    {
                        self.warning = tr(
                            "One nonblank line per question.",
                            "每个问题请用一行非空文字回答。",
                        );
                    } else {
                        return Command::Apply(
                            Control::Input {
                                turn: turn.clone(),
                                prompt: prompt.clone(),
                            },
                            self.text.clone(),
                        );
                    }
                }
                Mode::Edit(entry) => {
                    if text_only(&self.text, state) {
                        return Command::Apply(Control::Replace(entry.clone()), self.text.clone());
                    }
                    self.warning = tr(
                        "Enter nonblank text without commands.",
                        "请输入非空正文，不可使用命令。",
                    );
                }
                _ => (),
            },
            _ => (),
        }
        self.remember(pos);
        Command::Stay
    }

    fn remember(&self, pos: &mut Position) {
        if let Mode::Answer { turn, prompt } = &self.mode {
            pos.answer = Some(DeferredReply {
                turn: turn.clone(),
                prompt: prompt.clone(),
                text: self.text.clone(),
            });
        }
    }

    fn insert(&mut self, text: &str) {
        if self.text.len() + text.len() > 4096 {
            self.warning = tr(
                "4096 byte limit. Nothing inserted.",
                "超过 4096 字节上限，未插入。",
            );
            return;
        }
        self.text.insert_str(self.caret, text);
        self.caret = editor::boundary(&self.text, self.caret + text.len());
        self.warning = "";
    }
}

fn cancellable(q: &QueueEntry) -> bool {
    matches!(q.state.as_str(), "queued" | "claimed" | "blocked")
}

impl Panel {
    pub(super) fn render(
        &mut self,
        frame: &mut Frame,
        state: &Snapshot,
        notice: &str,
        profile: &str,
    ) -> bool {
        let w = frame.width;
        if w < 48 || frame.height < 12 {
            frame.rows.clear();
            frame.keys = tr(" Enlarge terminal   Esc back ", " 请放大终端   Esc 返回 ").into();
            self.last = false;
            return false;
        }
        if self.width != w {
            self.offset = 0;
            self.width = w;
        }
        let mut header = Vec::new();
        let mut detail = Vec::new();
        let mut footer = Vec::new();
        let inline = matches!(self.mode, Mode::Answer { .. });
        match self.mode {
            Mode::Queue(index) => {
                header.push(ui_format!(
                    "─  Platform queue · {} messages",
                    "─  平台队列 · {} 条",
                    state.queue.len()
                ));
                header.push(
                    tr(
                        "  Cancelling an entry does not interrupt this turn.",
                        "  撤回排队消息不会中断当前任务。",
                    )
                    .into(),
                );
                let count = state.queue.len().min(5);
                let start = (index + 1).saturating_sub(count);
                for (i, q) in state.queue.iter().enumerate().skip(start).take(count) {
                    let mark = if i == index { ">" } else { " " };
                    let text = Self::entry(state, i)
                        .and_then(|item| item.text.as_deref())
                        .unwrap_or(tr("Text unavailable", "正文不可用"));
                    header.push(visible(
                        &format!("{mark} {:02}  {}   {text}", i + 1, q.state.as_str()),
                        w,
                    ));
                }
                header.push(tr("─  Selected message · Original text", "─  所选消息 · 原文").into());
                frame.keys = tr(" j/k select ", " j/k 选择 ").into();
                if let Some(entry) = Self::entry(state, index) {
                    if let Some(text) = &entry.text {
                        for line in text.split('\n') {
                            wrap(&mut detail, line, w);
                        }
                    }
                    if entry.state.as_str() == "queued" {
                        frame.keys.push_str(tr(" e edit ", " e 编辑 "));
                    }
                    if cancellable(entry) {
                        frame.keys.push_str(tr(" x cancel ", " x 撤回 "));
                    }
                }
                if review::interruptible(state) {
                    frame.keys.push_str(tr(" s review stop ", " s 查看中断 "));
                }
                frame.keys.push_str(tr(" Esc draft ", " Esc 返回 "));
            }
            Mode::Answer { .. } => {
                let Some(q) = question(state) else {
                    return false;
                };
                header.push(ui_format!(
                    "─  Agent question #{:.8}",
                    "─  Agent 提问 #{:.8}",
                    q.input_id.as_str()
                ));
                for line in q.prompt.as_str().split('\n') {
                    wrap(&mut detail, line, w);
                }
                if let Some(format) = &q.reply_format {
                    let hint = match format {
                        ReplyFormat::Select { options } => {
                            for (i, value) in options.iter().enumerate() {
                                wrap(&mut detail, &format!("{}. {}", i + 1, value), w);
                            }
                            tr("Reply with the option number.", "请回复选项编号。")
                        }
                        ReplyFormat::Confirm => tr(
                            "Reply yes or no. No tool permission granted.",
                            "回复 yes 或 no，不授予工具权限。",
                        ),
                        ReplyFormat::Editor => tr(
                            "Multiline reply. No credentials.",
                            "支持多行回复，请勿输入凭证。",
                        ),
                        ReplyFormat::Input => {
                            tr("One line. No credentials.", "单行回复，请勿输入凭证。")
                        }
                    };
                    footer.push(hint.into());
                } else {
                    footer.push(ui_format!(
                        "─  Reply only · Draft kept · Questions: {} · One answer per line",
                        "─  仅回复问题 · 普通草稿已保留 · 每题一行，共 {} 行",
                        q.question_count.unwrap_or(1)
                    ));
                }
                frame.keys = tr(
                    " Enter reply   Ctrl+J newline   Esc later ",
                    " Enter 回复问题   Ctrl+J 换行   Esc 稍后回答 ",
                )
                .into();
            }
            Mode::Edit(_) => {
                header.push(
                    tr(
                        "─  Edit queued text · Ordinary draft kept",
                        "─  编辑排队消息 · 普通草稿已保留",
                    )
                    .into(),
                );
                frame.keys = tr(
                    " Enter save   Ctrl+J newline   Esc discard ",
                    " Enter 保存   Ctrl+J 换行   Esc 放弃更改 ",
                )
                .into();
            }
        }
        if !self.warning.is_empty() {
            footer.push(self.warning.into());
        }
        if !notice.is_empty() {
            footer.push(visible(notice, w));
        }
        if !matches!(self.mode, Mode::Queue(_)) {
            let height = if inline {
                4
            } else {
                frame.height.saturating_sub(4)
            };
            let mut draft = editor::rows(&self.text, self.caret, w, height).0;
            if inline && w >= 117 && frame.height >= 32 && draft.len() < 3 {
                draft.insert(0, String::new());
                draft.resize(3, String::new());
            }
            footer.extend(draft);
            if inline {
                footer.push(super::view::rule(profile, w));
            }
        }
        self.page = frame
            .height
            .saturating_sub(header.len() + footer.len() + 1)
            .max(1);
        self.offset = self.offset.min(detail.len().saturating_sub(1));
        self.last = self.offset + self.page >= detail.len();
        if self.offset > 0 || !self.last {
            header.push(format!(
                "  PgUp / PgDn   {}–{} / {}",
                self.offset + 1,
                (self.offset + self.page).min(detail.len()),
                detail.len()
            ));
        }
        if !self.last {
            frame.keys = tr(
                " PgDn review next page   Esc back ",
                " PgDn 核对下一页   Esc 返回 ",
            )
            .into();
        }
        header.extend(detail.into_iter().skip(self.offset).take(self.page));
        if inline {
            let space = frame.height.saturating_sub(header.len() + footer.len());
            frame.rows.drain(..frame.rows.len().saturating_sub(space));
        } else {
            frame.rows.clear();
        }
        frame.rows.extend(header);
        if inline {
            frame
                .rows
                .resize(frame.height.saturating_sub(footer.len()), String::new());
        }
        frame.rows.extend(footer);
        self.last && frame.rows.len() <= frame.height
    }
}
