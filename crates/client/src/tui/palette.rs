//! Search only operations that the current room can actually open.
use super::{Event, Frame, Key, KeyEventKind, KeyModifiers, screen::clean, tr};
use crate::connections::Delivery;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Action {
    Choose(Delivery),
    All,
    Delivery,
    Inbox,
    Preferences,
    Profiles,
    Policy,
    Devices,
    Members,
    Audit,
    Switch,
    New,
    Worktrees,
    Help,
    Files,
    Diff,
    Editor(char),
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Flags {
    pub approval: bool,
    pub transfer: bool,
    pub reconcile_transfer: bool,
    pub interrupt: bool,
    pub swap: bool,
    pub tools: bool,
    pub plain_native: bool,
    pub project_only: bool,
    pub compact: bool,
    pub fork: bool,
    pub clear: bool,
    pub subagent: bool,
    pub question: bool,
    pub queue: bool,
    pub active: bool,
    pub platform: bool,
    pub steer: bool,
    pub follow_up: bool,
    pub changed: bool,
}

#[derive(Default)]
pub(super) struct Palette {
    delivery: bool,
    stale: bool,
    filter: String,
    search: bool,
    index: usize,
    help: bool,
}

struct Item {
    action: Action,
    label: &'static str,
    shortcut: &'static str,
}

impl Action {
    fn keyword(self) -> &'static str {
        match self {
            Self::Switch => "sessions",
            Self::Delivery => "delivery",
            Self::Preferences => "settings preferences language theme color appearance thinking",
            Self::Profiles => "profiles defaults agents models",
            Self::Policy => "server settings policy limits",
            Self::Devices => "devices revoke",
            Self::Members => "members access",
            Self::Audit => "audit",
            Self::Inbox => "notifications inbox",
            Self::Editor('p') => "reply question",
            Self::Editor('q') => "queue",
            Self::New => "new",
            Self::Worktrees => "worktrees",
            Self::Help => "help",
            Self::Files => "files",
            Self::Diff => "diff",
            Self::Editor('f') => "attach",
            Self::Editor('m') => "manage",
            Self::Editor('@') => "reference",
            Self::Editor('h') => "reasoning",
            Self::Editor('g') => "subagent",
            Self::Editor('z') => "status capabilities",
            Self::Editor('c') => "compact",
            Self::Editor('b') => "fork private branch",
            Self::Editor('B') => "clear fresh branch",
            Self::Editor('n') => "newline",
            Self::Editor('a') => "approval",
            Self::Editor('s') => "interrupt",
            Self::Editor('o') => "tools",
            Self::Editor('r') => "refresh",
            Self::Editor('y') => "copy",
            Self::Editor('x') => "transfer switch provider handoff",
            Self::Editor('u') => "readings",
            Self::Editor('d') => "drafts",
            _ => "",
        }
    }
}

fn actions(flags: Flags, delivery: bool) -> Vec<Item> {
    let Flags {
        approval,
        interrupt,
        swap,
        tools,
        ..
    } = flags;
    use Action::*;
    let mut items = Vec::new();
    let mut push = |action, shortcut, label| {
        items.push(Item {
            action,
            shortcut,
            label,
        })
    };
    if delivery {
        use crate::connections::Delivery as Mode;
        if flags.platform {
            push(
                Choose(Mode::Queue),
                "",
                tr(
                    "Queue       Platform sends after this turn",
                    "排队       本轮结束后由平台发送",
                ),
            );
        }
        if flags.steer {
            push(
                Choose(Mode::Steer),
                "",
                tr(
                    "Steer       Guide the agent during this turn",
                    "引导       Steer     在允许的执行间隙补充要求",
                ),
            );
        }
        if flags.follow_up {
            push(
                Choose(Mode::FollowUp),
                "",
                tr(
                    "Follow-up   Agent handles after its current work",
                    "后续输入   Follow-up 当前任务结束后由 Agent 处理",
                ),
            );
        }
    } else if flags.active {
        push(Delivery, "", tr("Choose delivery", "选择发送方式"));
    } else if flags.changed {
        push(
            Editor('i'),
            "i",
            tr("Use Enter to send as a new turn", "改用 Enter 发送新一轮"),
        );
    }
    if flags.question {
        push(Editor('p'), "p", tr("Reply to question", "回复问题"));
    }
    if approval {
        push(Editor('a'), "a", tr("Review approval", "处理原生审批"));
    }
    if flags.queue {
        push(
            Editor('q'),
            "q",
            tr("Review queue · Edit or cancel", "查看队列 · 编辑或撤回"),
        );
    }
    if interrupt {
        push(Editor('s'), "s", tr("Review interruption", "核对中断目标"));
    }
    if delivery {
        push(All, "Tab", tr("All actions", "全部操作"));
        return items;
    }
    push(Switch, "Ctrl+P", tr("Switch session", "切换会话"));
    if flags.transfer {
        push(Editor('x'), "x", tr("Switch provider", "切换提供方"));
    } else if flags.reconcile_transfer {
        push(
            Editor('x'),
            "x",
            tr("Check uncertain transfer", "核对结果未知的交接"),
        );
    }
    push(Inbox, "b", tr("Notifications and requests", "通知与待办"));
    push(New, "Ctrl+N", tr("New session", "新建会话"));
    push(Worktrees, "t", tr("Worktrees and branches", "工作树与分支"));
    push(
        Diff,
        "",
        tr("Review changes · Git diff", "审阅变更 · Git 差异"),
    );
    push(Files, "v", tr("Review files", "审阅文件"));
    push(
        Editor('z'),
        "",
        tr("/status · Session capabilities", "/status · 会话能力"),
    );
    if flags.subagent {
        push(
            Editor('g'),
            "",
            tr(
                "Pi /subagent · Delegate this draft",
                "Pi /subagent · 委派这份草稿",
            ),
        );
    }
    if !flags.plain_native {
        push(
            Editor('@'),
            "@",
            tr("Reference project files", "引用项目文件"),
        );
        push(Editor('m'), "", tr("Manage attachments", "管理附件"));
        if !flags.project_only {
            push(Editor('f'), "", tr("Attach device file", "添加设备文件"));
            push(
                Editor('h'),
                "",
                tr("Model · Reasoning this turn", "模型 · 本轮推理强度"),
            );
        }
    }
    push(Editor('n'), "", tr("Insert newline", "插入换行"));
    if swap {
        push(Editor('d'), "d", tr("Swap drafts", "切换草稿"));
    }
    if tools {
        push(
            Editor('o'),
            "Ctrl+O",
            tr("Tool output and diff", "工具输出与差异"),
        );
    }
    push(
        Editor('u'),
        "u",
        tr("Run details · Usage and context", "运行详情 · 用量与上下文"),
    );
    push(
        Editor('y'),
        "Ctrl+Y",
        tr("Copy visible code", "复制可见代码块"),
    );
    push(Editor('r'), "Ctrl+R", tr("Refresh session", "核对会话状态"));
    push(
        Preferences,
        ",",
        tr("Settings · Appearance and language", "设置 · 外观与语言"),
    );
    push(
        Profiles,
        "",
        tr("Agent profiles · New sessions", "Agent 配置 · 新会话"),
    );
    push(Policy, "", tr("Server policy", "服务端策略"));
    push(Devices, "", tr("My devices", "我的设备"));
    push(Members, "", tr("Project members", "项目成员"));
    push(Audit, "", tr("Audit", "审计"));
    push(Help, "?", tr("Keyboard help", "键盘帮助"));
    if flags.fork {
        push(
            Editor('b'),
            "",
            tr(
                "Native command  /fork · Preview private branch",
                "原生命令  /fork · 预览私有分支",
            ),
        );
        if flags.clear {
            push(
                Editor('B'),
                "",
                tr(
                    "Native command  /clear · Preview a fresh branch",
                    "原生命令  /clear · 预览全新分支",
                ),
            );
        }
    }
    if flags.compact {
        push(
            Editor('c'),
            "",
            tr(
                "Native command  /compact · Compress context",
                "原生命令  /compact · 压缩上下文",
            ),
        );
    }
    items
}

impl Palette {
    pub(super) fn for_turn(active: bool) -> Self {
        Self {
            delivery: active,
            ..Default::default()
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.stale = true;
    }

    #[cfg(test)]
    pub(super) fn new(search: bool) -> Self {
        Self {
            search,
            ..Default::default()
        }
    }

    pub(super) fn full_screen(&self) -> bool {
        self.help
    }

    fn choices(&self, flags: Flags) -> Vec<Item> {
        let filter = self.filter.to_lowercase();
        actions(flags, self.delivery)
            .into_iter()
            .filter(|item| !self.help || item.action != Action::Help)
            .filter(|item| {
                item.label.to_lowercase().contains(&filter)
                    || item.action.keyword().contains(&filter)
            })
            .collect()
    }

    pub(super) fn render(&self, frame: &mut Frame, flags: Flags) {
        if self.stale {
            frame.rows.push(
                tr(
                    "! Turn or actions changed. Draft kept. Esc then Tab to choose again.",
                    "! 轮次或操作已变更。草稿已保留，Esc 后按 Tab 重新选择。",
                )
                .into(),
            );
            frame.keys = tr(" Esc draft ", " Esc 返回草稿 ").into();
            return;
        }
        if self.delivery {
            frame.rows.push(
                tr(
                    "─  Delivery · Choose and return to the draft",
                    "─  这条消息的去向 · 选用后回到草稿",
                )
                .into(),
            );
            if !flags.platform {
                frame.rows.push(
                    tr(
                        "  Platform queue unavailable for this turn",
                        "  本轮暂不支持平台排队",
                    )
                    .into(),
                );
            }
            if !flags.steer || !flags.follow_up {
                frame.rows.push(
                    match (flags.steer, flags.follow_up) {
                        (false, false) => tr(
                            "  Agent does not offer Steer or Follow-up on this turn",
                            "  本轮 Agent 未提供 Steer 或 Follow-up",
                        ),
                        (true, _) => tr(
                            "  Agent does not offer Follow-up on this turn",
                            "  本轮 Agent 未提供 Follow-up",
                        ),
                        _ => tr(
                            "  Agent does not offer Steer on this turn",
                            "  本轮 Agent 未提供 Steer",
                        ),
                    }
                    .into(),
                );
            }
            for (i, item) in self.choices(flags).iter().enumerate() {
                let mark = if i == self.index { ">" } else { " " };
                frame
                    .rows
                    .push(format!("{mark} {:<4} {}", item.shortcut, item.label));
            }
            frame.keys = tr(
                " ↑↓ select   Enter choose   Tab all actions   Esc draft ",
                " ↑↓ 选择   Enter 选用   Tab 全部操作   Esc 返回草稿 ",
            )
            .into();
            return;
        }
        if self.help {
            frame.rows.extend(
                [
                    tr("─  Keyboard help", "─  键盘帮助"),
                    tr(
                        "  Type or paste    Edit the draft, including q and i",
                        "  输入或粘贴    编辑草稿，q 和 i 也是正文",
                    ),
                    tr(
                        "  Enter / Ctrl+S   Send when idle",
                        "  Enter / Ctrl+S   空闲时发送",
                    ),
                    tr(
                        "  Ctrl+J           Newline, also in Tab actions",
                        "  Ctrl+J           换行，也可在 Tab 操作中选择",
                    ),
                    tr(
                        "  ← →  Home End    Move in draft",
                        "  ← →  Home End    移动光标",
                    ),
                    tr(
                        "  PgUp PgDn        Read older output · End latest · Esc draft",
                        "  PgUp PgDn        回看 · End 最新 · Esc 返回草稿",
                    ),
                    tr(
                        "  Ctrl+P / F2      Switch session · Tab filters",
                        "  Ctrl+P / F2      切换会话 · Tab 筛选",
                    ),
                    tr(
                        "  Tab              Actions · / search · , settings · // literal slash",
                        "  Tab              操作 · / 搜索 · , 设置 · // 输入斜杠",
                    ),
                ]
                .map(String::from),
            );
            if flags.tools {
                frame.rows.push(
                    tr(
                        "  Ctrl+O           Tool output",
                        "  Ctrl+O           工具输出",
                    )
                    .into(),
                );
            }
            frame.rows.truncate(frame.height.saturating_sub(3));
            if frame.rows.len() + 4 < frame.height {
                frame.rows.push(String::new());
            }
        }
        let choices = self.choices(flags);
        let available = frame.height.saturating_sub(frame.rows.len() + 1);
        let capacity = if self.help {
            available
        } else {
            // Leave up to eight conversation rows above the inline menu.
            available.min(available.saturating_sub(8).max(2))
        };
        let start = (self.index + 1).saturating_sub(capacity);
        frame.rows.push(ui_format!(
            "─  Session actions   / {}▏",
            "─  会话操作   / {}▏",
            self.filter
        ));
        if choices.len() > capacity
            && let Some(header) = frame.rows.last_mut()
        {
            header.push_str(&format!("   {}/{}", self.index + 1, choices.len()));
        }
        for (i, item) in choices.iter().enumerate().skip(start).take(capacity) {
            let mark = if i == self.index { ">" } else { " " };
            let label = if self.help {
                format!(
                    "{mark} /{:<10} {:<8} {}",
                    item.action
                        .keyword()
                        .split_whitespace()
                        .next()
                        .unwrap_or_default(),
                    item.shortcut,
                    item.label
                )
            } else {
                format!("{mark} {:<8} {}", item.shortcut, item.label)
            };
            frame.rows.push(label);
        }
        if choices.is_empty() {
            frame
                .rows
                .push(tr("  No matching action", "  未找到操作").into())
        }
        frame.keys = if self.help {
            tr(
                " / search   ↑↓ select   Enter open   Esc draft ",
                " / 搜索   ↑↓ 选择   Enter 打开   Esc 返回草稿 ",
            )
        } else {
            tr(
                " / search   ↑↓ select   Enter open   , settings   ? help   Esc draft ",
                " / 搜索   ↑↓ 选择   Enter 打开   , 设置   ? 帮助   Esc 返回草稿 ",
            )
        }
        .into();
    }

    pub(super) fn input(&mut self, event: &Event, flags: Flags) -> Option<Action> {
        let Event::Key(key) = event else { return None };
        if self.stale || key.kind != KeyEventKind::Press {
            return None;
        }
        if key.modifiers == KeyModifiers::CONTROL {
            return match key.code {
                Key::Char('p') => Some(Action::Switch),
                Key::Char('n') => Some(Action::New),
                Key::Char('r') => Some(Action::Editor('r')),
                Key::Char('y') => Some(Action::Editor('y')),
                Key::Char('o') if flags.tools => Some(Action::Editor('o')),
                _ => None,
            };
        }
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        if self.delivery {
            match key.code {
                Key::Tab => {
                    *self = Self::default();
                    return None;
                }
                Key::Char(c)
                    if !self
                        .choices(flags)
                        .iter()
                        .any(|item| item.shortcut.len() == 1 && item.shortcut.starts_with(c)) =>
                {
                    *self = Self::default()
                }
                _ => (),
            }
        }
        let items = self.choices(flags);
        let action = match key.code {
            Key::Up => {
                self.index = self.index.saturating_sub(1);
                return None;
            }
            Key::Down | Key::Tab => {
                self.index = (self.index + 1).min(items.len().saturating_sub(1));
                return None;
            }
            Key::Backspace => {
                if let Some((start, _)) = self.filter.grapheme_indices(true).next_back() {
                    self.filter.truncate(start);
                }
                self.index = 0;
                return None;
            }
            Key::Enter => items.get(self.index)?.action,
            Key::Char('?') => Action::Help,
            Key::Char('/') if self.help => {
                self.filter.clear();
                self.index = 0;
                return None;
            }
            Key::Char('/') if self.filter.is_empty() => {
                if self.search {
                    return Some(Action::Editor('/'));
                }
                self.search = true;
                return None;
            }
            Key::Char(c) if !c.is_control() && self.filter.len() < 128 => {
                if !self.search
                    && let Some(item) = items
                        .iter()
                        .find(|i| i.shortcut.len() == 1 && i.shortcut.starts_with(c))
                {
                    return Some(item.action);
                }
                self.search = true;
                self.index = 0;
                self.filter.push_str(&clean(&c.to_string()));
                return None;
            }
            _ => return None,
        };
        if matches!(action, Action::Delivery | Action::All) {
            *self = Self::for_turn(action == Action::Delivery);
            return None;
        }
        if action == Action::Help {
            self.help = true;
            self.search = true;
            self.index = 0;
            self.filter.clear();
            None
        } else {
            Some(action)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: Key) -> Event {
        Event::Key(crossterm::event::KeyEvent::new(code, KeyModifiers::NONE))
    }
    #[test]
    fn private_branch_actions_require_authorized_idle_state() {
        for (term, letter) in [("fork", 'b'), ("clear", 'B')] {
            let mut palette = Palette::default();
            let flags = Flags {
                fork: true,
                clear: true,
                ..Default::default()
            };
            for ch in format!("/{term}").chars() {
                assert_eq!(palette.input(&key(Key::Char(ch)), flags), None);
            }
            assert!(
                !palette
                    .choices(Flags::default())
                    .iter()
                    .any(|item| item.action == Action::Editor(letter))
            );
            assert_eq!(
                palette.input(&key(Key::Enter), flags),
                Some(Action::Editor(letter))
            );
        }
    }
    #[test]
    fn keyboard_help_can_open_actions_without_inserting_search_text() {
        let mut palette = Palette::default();
        let flags = Flags {
            approval: true,
            interrupt: true,
            swap: true,
            tools: true,
            ..Default::default()
        };
        for c in "?/sessions".chars() {
            assert_eq!(palette.input(&key(Key::Char(c)), flags), None);
        }
        assert!(palette.full_screen());
        assert_eq!(palette.input(&key(Key::Enter), flags), Some(Action::Switch));
    }

    #[test]
    fn composer_actions_are_searchable_by_keyboard() {
        for term in [
            "settings",
            "profiles",
            "devices",
            "members",
            "audit",
            "policy",
            "attach",
            "compact",
            "reasoning",
            "worktree",
        ] {
            let mut palette = Palette::new(true);
            let flags = Flags {
                compact: true,
                tools: true,
                ..Default::default()
            };
            for c in term.chars() {
                assert_eq!(palette.input(&key(Key::Char(c)), flags), None);
            }
            assert!(palette.input(&key(Key::Enter), flags).is_some(), "{term}");
        }
    }

    #[test]
    fn compact_action_list_leaves_transcript_space_and_scrolls_to_last_command() {
        let mut palette = Palette::default();
        let mut frame = Frame {
            width: 77,
            height: 17,
            title: String::new(),
            rows: vec![],
            keys: String::new(),
        };
        let flags = Flags {
            compact: true,
            tools: true,
            ..Default::default()
        };
        let total = palette.choices(flags).len();
        for index in 0..total {
            frame.rows.clear();
            palette.render(&mut frame, flags);
            assert!(frame.rows.len() <= 10);
            assert_eq!(frame.rows.iter().filter(|s| s.starts_with('>')).count(), 1);
            if index + 1 < total {
                assert_eq!(palette.input(&key(Key::Down), flags), None);
            }
        }
        assert!(frame.rows.iter().any(|s| s.contains("/compact")));
        assert_eq!(
            palette.input(&key(Key::Enter), flags),
            Some(Action::Editor('c'))
        );
    }

    #[test]
    fn searching_never_submits_or_approves() {
        let mut palette = Palette::new(true);
        let all = Flags {
            approval: true,
            interrupt: true,
            swap: true,
            tools: true,
            ..Default::default()
        };
        assert_eq!(palette.input(&Event::Paste("a\r".into()), all), None);
        for c in "diff".chars() {
            assert_eq!(palette.input(&key(Key::Char(c)), all), None);
        }
        assert_eq!(palette.input(&key(Key::Enter), all), Some(Action::Diff));
    }
}

#[test]
fn running_actions_explain_unavailable_delivery_options() {
    let mut frame = Frame {
        width: 77,
        height: 16,
        rows: vec![],
        title: String::new(),
        keys: String::new(),
    };
    Palette::for_turn(true).render(
        &mut frame,
        Flags {
            active: true,
            approval: true,
            interrupt: true,
            tools: true,
            ..Default::default()
        },
    );
    assert!(
        frame
            .rows
            .iter()
            .any(|s| s.contains("Steer") && s.contains("Follow-up"))
    );
}
