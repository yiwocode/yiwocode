//! A private, server-bound coding session. Only the editor consumes text.
//! An active turn never changes an editing key into a queue or approval action.
mod capabilities;
mod clipboard;
mod composer;
mod editor;
mod export;
pub(super) mod history;
mod markdown;
mod offline;
mod recovery;
mod review;
mod thinking;
mod tool_reader;
mod view;
mod work;

use super::{
    Control, Error, Event, Frame, Intent, Key, KeyModifiers, Lookup, Prompts, Room, Snapshot, Wire,
    command_id, tr,
};
use crate::connections::Delivery;
use crate::tui::palette::Flags;
use crate::tui::screen::wrap;
use crate::tui::{Agent, valid_rpi_target};
use crate::turns::Readback;
use crossterm::event::KeyEventKind;
use review::{Kind, Review};

pub(super) fn profile(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()).is_some()
}

fn acp(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Acp)
}

fn codex(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Codex)
}

fn codex_choice(draft: &str) -> Option<(yiwocode_protocol::native::turn::Choice, &str)> {
    use yiwocode_protocol::native::{local::Local, turn::Choice};
    let arg = draft.trim_start().strip_prefix('/')?;
    Some((Choice::Local(Local::parse("codex", Some(arg))?), draft))
}

fn pi(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Pi)
}
fn grok(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Grok)
}
fn agy(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Agy)
}
fn claude(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Claude)
}

fn frozen(state: &Snapshot) -> bool {
    (acp(state) || grok(state) || agy(state) || pi(state) || claude(state))
        && state
            .active_turn
            .as_ref()
            .is_some_and(|turn| turn.state.as_str() == "unknown")
}

fn has_tool_output(state: &Snapshot) -> bool {
    !matches!(
        Agent::for_profile(state.binding.profile_id.as_str()),
        Some(Agent::Acp)
    )
}

fn project_only(state: &Snapshot) -> bool {
    claude(state)
}

fn plain_input(state: &Snapshot) -> bool {
    grok(state) || agy(state) || acp(state)
}

fn rpi(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Rpi)
}

pub(super) fn transcript(state: &Snapshot) -> bool {
    enabled(state)
        || ((acp(state) || rpi(state))
            && state.state.as_str() == "archived"
            && !state.shared
            && state.binding.host.is_some()
            && state.binding.root.is_some()
            && state.binding.model.is_some()
            && state.binding.effort.is_some())
}

pub(super) fn archived_acp(state: &Snapshot) -> bool {
    state.state.as_str() == "archived" && acp(state) && transcript(state)
}

pub(super) fn transferable(state: &Snapshot) -> bool {
    enabled(state)
        && (rpi(state) || claude(state))
        && state.active_turn.is_none()
        && state.handoff.is_none()
}
pub(super) fn enabled(state: &Snapshot) -> bool {
    let b = &state.binding;
    let (Some(provider), Some(model), Some(effort)) = (&b.provider, &b.model, &b.effort) else {
        return false;
    };
    if state.shared || state.state.as_str() != "active" || b.host.is_none() || b.root.is_none() {
        return false;
    }
    match Agent::for_profile(b.profile_id.as_str()) {
        Some(Agent::Codex) => provider.as_str() == "codex",
        Some(Agent::Acp) => {
            provider.as_str() == "acp"
                && (1..=9_007_199_254_740_991).contains(&b.profile_revision)
                && crate::tui::valid_acp_target(model.as_str(), effort.as_str())
        }
        Some(Agent::Grok) => {
            provider.as_str() == "grok"
                && b.profile_revision == 1
                && crate::tui::valid_grok_target(model.as_str(), effort.as_str())
        }
        Some(Agent::Agy) => {
            provider.as_str() == "agy"
                && (b.profile_revision == 1 || (1 << 52..1 << 53).contains(&b.profile_revision))
                && crate::tui::valid_agy_target(model.as_str(), effort.as_str())
        }
        Some(Agent::Claude) => {
            provider.as_str() == "claude"
                && b.profile_revision == 1
                && crate::tui::valid_claude_target(model.as_str(), effort.as_str())
        }
        Some(Agent::Pi) => {
            provider.as_str() == "pi"
                && (1..=9_007_199_254_740_991).contains(&b.profile_revision)
                && valid_rpi_target(model.as_str(), effort.as_str())
        }
        Some(Agent::Rpi) => {
            provider.as_str() == "rpi"
                && (1..=9_007_199_254_740_991).contains(&b.profile_revision)
                && valid_rpi_target(model.as_str(), effort.as_str())
        }
        None => false,
    }
}

#[derive(Clone, Copy)]
struct Branch {
    clear: bool,
    position: Option<u32>,
    consume_draft: bool,
}

#[derive(Default)]
enum Focus {
    #[default]
    Draft,
    Fork(u64, Branch),
    Menu,
    Composer(composer::Panel),
    Review(Review),
    Copy(clipboard::Selection),
    Tool(tool_reader::Reader),
    Work(work::Panel),
    Stale,
}

#[derive(Default)]
pub(super) struct Editor {
    pub(super) branch: Option<String>,
    capabilities: capabilities::Menu,
    thinking: thinking::Viewport,
    focus: Focus,
    waiting_to_send: bool,
    receipt_notice: Option<String>,
    refusal: Option<(u64, String)>,
    size_hint: Option<&'static str>,
    context_visible: bool,
    start: usize,
    shown: usize,
    editor_start: usize,
    caret_row: usize,
    cached: Option<(usize, bool)>,
    rows: view::Rows,
}

enum Command {
    Stay,
    Back,
    Send,
    Reviewed,
    PreviewFork(Branch),
    Fork(Branch),
    Compact,
    Transfer,
    Open(char),
    ReviewStop,
    Interrupt(String),
    Copy(clipboard::Block),
    Export(yiwocode_protocol::native::export::Format),
    Respond(Control),
    Apply(Control, String),
    Refresh,
}

#[test]
fn refusal_expires_at_next_revision_without_erasing_later_notices() {
    let mut editor = Editor::default();
    let mut notice = String::from("Refused");
    editor.refusal = Some((2, notice.clone()));
    editor.expire_refusal(2, &mut notice);
    assert_eq!(notice, "Refused");
    editor.expire_refusal(3, &mut notice);
    assert!(notice.is_empty());
    editor.refusal = Some((3, String::from("Refused")));
    notice.push_str("New notice");
    editor.expire_refusal(4, &mut notice);
    assert_eq!(notice, "New notice");
}

impl Editor {
    pub(super) fn open_menu(&mut self) {
        self.focus = Focus::Menu;
    }

    pub(super) fn menu(&self) -> bool {
        matches!(self.focus, Focus::Menu)
    }
    pub(super) fn working(&self) -> bool {
        matches!(self.focus, Focus::Work(_))
    }
    pub(super) fn reviewing(&self) -> bool {
        matches!(self.focus, Focus::Review(_) | Focus::Copy(_))
    }
    pub(super) fn at_editor(&self) -> bool {
        matches!(self.focus, Focus::Draft) && !self.capabilities.details()
    }

    pub(super) fn expire_refusal(&mut self, revision: u64, notice: &mut String) {
        if let Some((at, message)) = &self.refusal
            && *at != revision
        {
            if message == notice {
                notice.clear();
            }
            self.refusal = None;
        }
    }

    pub(super) fn expire_receipt(&mut self, notice: &mut String) {
        if self.receipt_notice.take().as_ref() == Some(notice) {
            notice.clear();
        }
    }

    pub(super) fn refresh(&mut self, before: &Snapshot, after: &Snapshot) {
        if before.state != after.state && archived_acp(after) {
            *self = Self::default();
            return;
        }
        self.cached = None;
        if let Focus::Work(panel) = &self.focus
            && panel.stale(before, after)
        {
            self.focus = Focus::Stale;
        }
        if after.active_turn.is_none() && after.handoff.is_none() {
            self.waiting_to_send = false;
        }
        if self.reviewing()
            && (before.revision != after.revision
                || before.active_turn != after.active_turn
                || before.approvals != after.approvals)
        {
            self.focus = Focus::Stale;
        }
    }

    fn review(&mut self, state: &Snapshot, kind: Kind) {
        if let Some(review) = Review::open(state, kind) {
            self.focus = Focus::Review(review);
        }
    }
}

impl Room {
    pub(super) fn capability_details(&self) -> bool {
        self.coding.capabilities.details()
    }
    pub(in crate::tui) fn editor_active(&self) -> bool {
        self.tools.is_none()
            && self.transfer.is_none()
            && !self.readings.open
            && self.coding.at_editor()
    }

    pub(super) fn composer_open(&self) -> bool {
        matches!(self.coding.focus, Focus::Composer(_))
    }

    pub(in crate::tui) fn tools_expanded(&self) -> bool {
        self.position.expanded
    }

    pub(in crate::tui) fn menu_flags(&self) -> Flags {
        let state = self.snapshot();
        let turn = state.active_turn.as_ref();
        let has = |name| turn.is_some_and(|t| t.live_actions.iter().any(|a| a.as_str() == name));
        Flags {
            approval: review::request(state).is_some(),
            transfer: transferable(state) && self.position.uncertain.is_none(),
            reconcile_transfer: state
                .handoff
                .as_ref()
                .is_some_and(|h| h.state.as_str() == "unknown"),
            question: work::question(state).is_some(),
            interrupt: review::interruptible(state),
            swap: self.saved_drafts() > 0,
            tools: has_tool_output(state),
            fork: self.can_branch(false),
            pi_copy: self.can_copy_pi(),
            clear: self.can_branch(true),
            pi_skill: (pi(state) || rpi(state))
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.coding.capabilities.has("skills.invoke"),
            pi_rename: (pi(state) || rpi(state))
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.coding.capabilities.has("session.name.set"),
            pi_template: (pi(state) || rpi(state))
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.coding.capabilities.has("prompt.template"),
            pi_extension: pi(state)
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && self.coding.capabilities.has("extension.list"),
            pi_report: pi(state)
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && self
                    .coding
                    .capabilities
                    .has("session.summarizeForBugReport"),
            pi_shell: (pi(state) || rpi(state))
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && self.coding.capabilities.has("session.shellCommand"),
            pi_export: (pi(state) || rpi(state))
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && self.coding.capabilities.has("session.export"),
            pi_tree: (pi(state) || rpi(state)) && self.coding.capabilities.has("session.tree"),
            pi_effort: (pi(state) || rpi(state))
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && (self.coding.capabilities.has("reasoning")
                    || self.coding.capabilities.cycle().len() > 1
                    || self.position.context.turn_model.is_some()),
            pi_idle: pi(state)
                && turn.is_none()
                && self.position.delivery.is_none()
                && self.coding.capabilities.has("turn.start"),
            compact: self.coding.capabilities.has("session.compact.start")
                && turn.is_none()
                && self.position.delivery.is_none(),
            subagent: (pi(state) || codex(state))
                && self.coding.capabilities.has("agent.delegate")
                && turn.is_none()
                && self.position.delivery.is_none(),
            project_only: project_only(state)
                || (rpi(state) && !self.coding.capabilities.has("input.file")),
            plain_native: grok(state) || agy(state) || acp(state),
            queue: !state.queue.is_empty(),
            active: turn.is_some() && !frozen(state),
            platform: turn.is_some_and(|t| t.platform_queue),
            steer: has("turn.steer"),
            follow_up: has("turn.follow_up"),
            changed: self.position.delivery.is_some() && !frozen(state),
        }
    }

    pub(in crate::tui) fn caret_row(&self) -> usize {
        self.coding.caret_row
    }

    pub(in crate::tui) fn editor_start(&self) -> usize {
        self.coding.editor_start
    }

    // Preserve a reading anchor, or the tail of the latest answer. Do not
    // mistake padding or composer metadata for conversation rows.
    pub(in crate::tui) fn action_history(&self, space: usize) -> Vec<String> {
        let rows = &self.coding.rows;
        let reading = if self.position.expanded {
            &self.position.tools_reading
        } else {
            &self.position.reading
        };
        let start = if reading.is_some() {
            self.coding.start
        } else {
            rows.len().saturating_sub(space)
        };
        rows.iter()
            .skip(start)
            .take(space)
            .map(|line| line.text.clone())
            .collect()
    }

    pub(in crate::tui) fn open_menu(&mut self) {
        self.coding.open_menu();
    }

    fn saved_drafts(&self) -> usize {
        self.position.drafts.as_ref().map_or(0, |d| d.saved.len())
    }

    fn copy_preview(&mut self) {
        if let Some(selection) = clipboard::Selection::visible(&self.coding) {
            self.coding.focus = Focus::Copy(selection);
        } else {
            self.coding.focus = Focus::Draft;
            self.notice = tr(
                "No complete, safe code block in view. Select text manually.",
                "当前没有可复制的完整安全代码块，请手动选择文本。",
            )
            .into();
        }
    }

    fn toggle_tools(&mut self) {
        self.position.expanded = !self.position.expanded;
        if self.position.expanded && self.position.tools_reading.is_none() {
            self.position
                .tools_reading
                .clone_from(&self.position.reading);
        } else if !self.position.expanded {
            self.position
                .reading
                .clone_from(&self.position.tools_reading);
        }
    }

    pub(super) fn thinking_focused(&self) -> bool {
        self.coding.thinking.focused
    }

    fn edit_coding(&mut self, event: Event, confirmed: bool) -> Command {
        let state = self.replay.snapshot();
        let editor = &mut self.coding;
        if matches!(&event, Event::Paste(_))
            || matches!(&event, Event::Key(k) if k.kind != KeyEventKind::Release)
        {
            editor.size_hint = None;
        }
        if let Focus::Work(panel) = &mut editor.focus {
            return panel.input(event, confirmed, state, &mut self.position);
        }
        let key = match event {
            Event::Paste(text) if matches!(editor.focus, Focus::Draft) => {
                self.insert_coding(&text);
                return Command::Stay;
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            _ => return Command::Stay,
        };
        let press = key.kind == KeyEventKind::Press;
        let ordinary = key.modifiers.is_empty();
        if matches!(editor.focus, Focus::Draft)
            && ordinary
            && editor.thinking.input(key.code, self.readings.thinking())
        {
            return Command::Stay;
        }
        if !matches!(editor.focus, Focus::Draft) && !(ordinary && press) {
            return Command::Stay;
        }
        match &mut editor.focus {
            Focus::Composer(_) | Focus::Work(_) => return Command::Stay,
            Focus::Fork(revision, branch) => match key.code {
                Key::Esc => return Command::Back,
                Key::Up | Key::Down if branch.position.is_some() => {
                    let choices = editor.capabilities.branch_points();
                    if let Some(index) = choices.iter().position(|p| Some(*p) == branch.position) {
                        let next = if key.code == Key::Up {
                            index.saturating_sub(1)
                        } else {
                            index + 1
                        };
                        if let Some(position) = choices.get(next) {
                            branch.position = Some(*position);
                        }
                    }
                    return Command::Stay;
                }
                Key::Char('y')
                    if confirmed
                        && state.revision == *revision
                        && state.active_turn.is_none()
                        && editor
                            .capabilities
                            .branch_available(*branch, pi(state) || rpi(state)) =>
                {
                    return Command::Fork(*branch);
                }
                _ => return Command::Stay,
            },
            Focus::Review(r) => return r.input(key.code, confirmed, state),
            Focus::Copy(s) => return s.input(key.code, confirmed),
            Focus::Tool(reader) => return reader.input(key.code, &self.activity.history),
            Focus::Stale => {
                if key.code == Key::Esc {
                    return Command::Back;
                }
            }
            Focus::Menu => match key.code {
                Key::Esc | Key::Tab | Key::F(2) => return Command::Back,
                Key::Char('T')
                    if (pi(state) || rpi(state)) && editor.capabilities.has("session.tree") =>
                {
                    editor.capabilities.inspect("tree");
                    return Command::Back;
                }
                Key::Char('z') => {
                    editor.capabilities.open();
                    return Command::Back;
                }
                Key::Char('u') => {
                    self.readings.open = true;
                    return Command::Back;
                }
                Key::Char('y') => self.copy_preview(),
                Key::Char('x')
                    if (transferable(state)
                        || state
                            .handoff
                            .as_ref()
                            .is_some_and(|h| h.state.as_str() == "unknown"))
                        && self.position.uncertain.is_none() =>
                {
                    return Command::Transfer;
                }
                Key::Char('a') => editor.review(state, Kind::Approve),
                Key::Char('s') => editor.review(state, Kind::Interrupt),
                Key::Char('q') => self.open_queue(),
                Key::Char('p') => self.open_question(),
                Key::Char('i') if state.active_turn.is_none() => {
                    self.position.delivery = None;
                    self.notice.clear();
                    return Command::Back;
                }
                Key::Char('r') => return Command::Refresh,
                Key::Char(c @ ('m' | '@' | 'h' | 'f')) => return Command::Open(c),
                Key::Char(c @ ('K' | 'P' | 'N' | 'X' | 'J' | 'G' | 'Z'))
                    if (pi(state) || rpi(state))
                        && state.active_turn.is_none()
                        && self.position.delivery.is_none() =>
                {
                    let (feature, prefix) = if c == 'Z' {
                        ("extension.list", "/extension ")
                    } else if c == 'G' {
                        ("session.summarizeForBugReport", "/bug-summary ")
                    } else if c == 'J' {
                        ("session.shellCommand", "/bash ")
                    } else if c == 'X' {
                        ("session.export", "/export ")
                    } else if c == 'N' {
                        ("session.name.set", "/rename ")
                    } else if c == 'K' {
                        ("skills.invoke", "/skill ")
                    } else {
                        ("prompt.template", "/template ")
                    };
                    if editor.capabilities.has(feature) && !self.draft.starts_with(prefix) {
                        let separator =
                            if self.draft.is_empty() || matches!(c, 'N' | 'X' | 'J' | 'G' | 'Z') {
                                ""
                            } else {
                                " "
                            };
                        let next = format!("{prefix}{separator}{}", self.draft);
                        if next.len() <= 8192 {
                            self.draft = next;
                            self.position.caret = Some(prefix.len());
                        } else {
                            self.notice = tr("Draft limit reached", "已达草稿长度上限").into();
                        }
                    }
                    return Command::Back;
                }
                Key::Char('g')
                    if (pi(state) || codex(state))
                        && editor.capabilities.has("agent.delegate")
                        && state.active_turn.is_none()
                        && self.position.delivery.is_none() =>
                {
                    if !self.draft.starts_with("/subagent ") {
                        self.position.caret = Some(0);
                        self.insert_coding("/subagent ");
                        self.position.caret = None;
                    }
                    return Command::Back;
                }
                Key::Char('C') if self.can_copy_pi() => {
                    return Command::PreviewFork(Branch {
                        clear: false,
                        position: None,
                        consume_draft: false,
                    });
                }
                Key::Char('b') if self.can_branch(false) => {
                    return Command::PreviewFork(Branch {
                        clear: false,
                        position: self.coding.capabilities.branch_points().first().copied(),
                        consume_draft: false,
                    });
                }
                Key::Char('B') if self.can_branch(true) => {
                    return Command::PreviewFork(Branch {
                        clear: true,
                        position: None,
                        consume_draft: false,
                    });
                }
                Key::Char('c') => return Command::Compact,
                Key::Char('d') => {
                    if let Some(drafts) = &mut self.position.drafts
                        && let Some((text, context)) = drafts.saved.pop_front()
                    {
                        self.position.delivery = None;
                        let previous = std::mem::replace(&mut self.draft, text);
                        self.position.caret = None;
                        let prior = std::mem::replace(&mut self.position.context, context);
                        if !previous.is_empty() || prior.active() {
                            drafts.saved.push_back((previous, prior));
                        }
                    }
                    return Command::Back;
                }
                Key::Char('n') => {
                    self.insert_coding("\n");
                    return Command::Back;
                }
                Key::Char('o') if has_tool_output(state) => {
                    self.toggle_tools();
                    return Command::Back;
                }
                Key::Enter if state.active_turn.is_none() && confirmed => return Command::Send,
                _ => (),
            },
            Focus::Draft if key.modifiers == KeyModifiers::CONTROL && press => match key.code {
                Key::Char('y') => self.copy_preview(),
                Key::Char('j') => self.insert_coding("\n"),
                Key::Char('s') => return Command::Send,
                Key::Char('r') => return Command::Refresh,
                Key::Char('o') if has_tool_output(state) => {
                    self.toggle_tools();
                }
                _ => (),
            },
            Focus::Draft => match key.code {
                Key::F(2)
                    if ordinary && press && has_tool_output(state) && self.position.expanded =>
                {
                    if self.position.tools_reading.is_none()
                        && state.active_turn.is_some()
                        && let Some(top) = editor.rows.get(editor.start)
                    {
                        self.position.tools_reading = Some(top.anchor(state.through_seq));
                    }
                    editor.focus =
                        Focus::Tool(tool_reader::Reader::open(editor, &self.activity.history));
                }
                Key::Tab | Key::F(2) if ordinary && press => editor.open_menu(),
                Key::PageUp | Key::PageDown => {
                    self.scroll_output(key.code, state.through_seq);
                }
                Key::End if self.position.expanded => {
                    self.position.reading = None;
                    self.position.tools_reading = None;
                }
                Key::Esc if self.position.expanded => {
                    self.position.tools_reading = None;
                    self.position.expanded = false;
                }
                Key::End | Key::Esc if self.position.reading.is_some() => {
                    self.position.reading = None;
                    self.position.tools_reading = None;
                }
                Key::Enter if ordinary && press => return Command::Send,
                Key::Left
                | Key::Right
                | Key::Up
                | Key::Down
                | Key::Home
                | Key::End
                | Key::Delete
                | Key::Backspace
                    if ordinary =>
                {
                    self.move_or_delete(key.code)
                }
                Key::Char('@')
                    if press
                        && (ordinary || key.modifiers == KeyModifiers::SHIFT)
                        && !(claude(self.snapshot())
                            && matches!(
                                self.draft.split_whitespace().next(),
                                Some("/skill" | "/init" | "/code-review")
                            ))
                        && self.draft[..self.caret()]
                            .chars()
                            .next_back()
                            .is_none_or(char::is_whitespace) =>
                {
                    return Command::Open('@');
                }
                Key::Char(c)
                    if !c.is_control() && (ordinary || key.modifiers == KeyModifiers::SHIFT) =>
                {
                    self.insert_coding(c.encode_utf8(&mut [0; 4]))
                }
                _ => (),
            },
        }
        Command::Stay
    }

    pub(super) async fn coding_input(
        &mut self,
        wire: &Wire,
        token: &str,
        event: Event,
        confirmed: bool,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let action = if let Some(action) = self.slash_key(&event) {
            action
        } else if self.composer_open() {
            match self
                .composer_input(event, confirmed, wire, token, prompts)
                .await
            {
                Ok(action) => action,
                Err(e) => return self.composer_error(e),
            }
        } else {
            self.edit_coding(event, confirmed)
        };
        let reviewed = matches!(action, Command::Reviewed);
        let action = self.slash_submit(if reviewed { Command::Send } else { action });
        if matches!(action, Command::Stay) {
            return Ok(());
        }
        if !matches!(action, Command::Apply(..)) {
            self.coding.focus = Focus::Draft;
        }
        let action = if matches!(action, Command::Send) && self.position.delivery.is_some() {
            let Some(command) = self.delivery_command() else {
                return Ok(());
            };
            command
        } else {
            action
        };
        if let Some(pending) = &self.position.pi_delivery
            && !matches!(&action, Command::Apply(Control::Steer(turn) | Control::FollowUp(turn), _)
                if pending.admitted && !pending.missing && *turn == pending.turn && self.position.earlier_pi.len() < 63)
            && matches!(
                action,
                Command::Send | Command::Apply(Control::Steer(_) | Control::FollowUp(_), _)
            )
        {
            self.notice = tr(
                "Waiting for the Pi receipt. Ctrl+R checks without resending.",
                "等待 Pi 回执。Ctrl+R 核对，不重发。",
            )
            .into();
            return Ok(());
        }
        let state = self.snapshot();
        let intent = match &action {
            Command::Stay | Command::Back | Command::Reviewed => return Ok(()),
            Command::Transfer => {
                let room = crate::inputs::Room { wire, token, state };
                match crate::tui::handoff::Panel::native(&room, prompts).await {
                    Ok(panel) => self.transfer = Some(panel),
                    Err(Error::Status(422)) => {
                        self.notice = tr(
                            "Target unavailable. Check host login and model, then try again.",
                            "目标不可用，请核对主机登录和模型后重试。",
                        )
                        .into();
                    }
                    Err(e) => return Err(e),
                }
                return Ok(());
            }
            Command::PreviewFork(branch) => {
                self.coding.focus = Focus::Fork(state.revision, *branch);
                return Ok(());
            }
            Command::Fork(branch) => {
                return self.create_fork(wire, token, prompts, *branch).await;
            }
            Command::ReviewStop => {
                self.coding.review(self.replay.snapshot(), Kind::Interrupt);
                return Ok(());
            }
            Command::Open(key) => {
                // If opening fails, keep receiving picker keystrokes here.
                // A queued path or Enter must never reach the message editor.
                self.coding.focus = Focus::Composer(composer::Panel::Unavailable);
                return match self.open_composer(*key, wire, token, prompts).await {
                    Ok(()) => Ok(()),
                    Err(e) => self.composer_error(e),
                };
            }
            Command::Export(format) => {
                prompts.check().await?;
                return self.export_branch(wire, token, *format).await;
            }
            Command::Copy(code) => {
                // Recheck authorization and binding before exporting any content.
                prompts.check().await?;
                self.refresh(wire, token, super::Refresh::Required).await?;
                if !self.still_visible(code) {
                    self.notice = tr(
                        "Code changed or no longer available. Nothing copied.",
                        "代码已变更或不可用，未复制。",
                    )
                    .into();
                    return Ok(());
                }
                self.notice = match clipboard::write(&code.code) {
                    Ok(()) => tr(
                        "Copy requested. If OSC 52 is disabled, select text manually.",
                        "已请求复制。若终端不支持 OSC 52，请手动选择。",
                    ),
                    Err(_) => tr(
                        "Clipboard unavailable. Select text manually.",
                        "剪贴板不可用，请手动选择文本。",
                    ),
                }
                .into();
                return Ok(());
            }
            Command::Refresh => {
                self.coding.capabilities.invalidate();
                return self.recheck(wire, token).await;
            }
            Command::Compact
            | Command::Send
            | Command::Apply(..)
            | Command::Respond(_)
            | Command::Interrupt(_)
                if self.position.uncertain.is_some() =>
            {
                self.notice = tr(
                    "Receipt unknown. Ctrl+R to check. Nothing resent.",
                    "回执未知，Ctrl+R 核对。没有重发。",
                )
                .into();
                return Ok(());
            }
            Command::Compact if !self.menu_flags().compact => {
                self.notice = tr(
                    "Command unavailable. Check /status. Nothing sent.",
                    "命令不可用。请查看 /status。未发送。",
                )
                .into();
                return Ok(());
            }
            Command::Send | Command::Compact
                if state.active_turn.is_some() || state.handoff.is_some() =>
            {
                self.coding.waiting_to_send = true;
                return Ok(());
            }
            Command::Compact => Intent::Compact,
            Command::Send if self.draft.trim().is_empty() => {
                self.notice = tr("Type a message before sending.", "请先输入消息。").into();
                return Ok(());
            }
            Command::Send
                if self.position.context.active() && !reviewed && !self.coding.context_visible =>
            {
                self.notice.clear();
                self.coding.focus = Focus::Composer(composer::Panel::Review {
                    start: 0,
                    page: 1,
                    end: false,
                    width: 0,
                });
                return Ok(());
            }
            // Reserve one slot for a refusal, even if another draft is typed meanwhile.
            Command::Send if self.saved_drafts() >= 16 => {
                self.notice = tr(
                    "Drafts full. Clear a draft and press Tab then d to free a slot.",
                    "草稿已满。请清空一份草稿，然后按 Tab 再按 d 腾出位置。",
                )
                .into();
                return Ok(());
            }
            Command::Send => Intent::Send(&self.draft, &self.settings),
            Command::Interrupt(turn) => Intent::Interrupt(turn),
            Command::Respond(control) => Intent::Control(control, ""),
            Command::Apply(control, value) => Intent::Control(control, value),
        };
        let lookup = Lookup {
            session_id: self.id().into(),
            request_id: command_id()?,
        };
        let revision = state.revision;
        let child = matches!(action, Command::Send)
            && (pi(state) || codex(state))
            && self.draft.starts_with("/subagent ");
        if child && self.position.context.reasoning.is_some() {
            self.notice = tr(
                "Subagent needs session default. Tab, search effort, choose Session default. Nothing sent.",
                "子任务需使用会话默认值。按 Tab，搜索推理强度并选择会话默认值。未发送。",
            )
            .into();
            return Ok(());
        }
        if child && self.position.context.active() {
            self.notice = tr(
                "Remove project inputs or the subagent command. Nothing sent.",
                "请移除项目输入或子任务命令。尚未发送。",
            )
            .into();
            return Ok(());
        }
        let output = if matches!(action, Command::Send) && codex(state) {
            codex_choice(&self.draft)
        } else if matches!(action, Command::Send)
            && (claude(state)
                || (grok(state)
                    && self.draft.trim_start().starts_with("/tools ")
                    && self.coding.capabilities.has("tools.select"))
                || (grok(state)
                    && self.draft.trim_start().starts_with("/append ")
                    && self.coding.capabilities.has("prompt.append"))
                || ((agy(state) || grok(state))
                    && ((self.draft.trim_start().starts_with("/json ")
                        && self.coding.capabilities.has("output.structured"))
                        || (self.draft.trim_start().starts_with("/mode ")
                            && self.coding.capabilities.has("permission.mode"))))
                || (pi(state) || rpi(state))
                    && (self.draft.trim_start().starts_with("/rename ")
                        || self.draft.trim_start().starts_with("/extension ")
                        || self.draft.trim_start().starts_with("/bug-summary ")
                        || self.draft.trim_start().starts_with("/bash ")
                        || self.coding.capabilities.navigation(&self.draft).is_some()))
        {
            self.coding.capabilities.choice(&self.draft)
        } else {
            None
        };
        let submission = if let Some((choice, prompt)) = output {
            let payload = match &choice {
                yiwocode_protocol::native::turn::Choice::Local(op) => op.payload(),
                _ => {
                    serde_json::json!({"content":[{"type":"text","text":prompt}],"overrides":choice})
                }
            };
            match lookup.command(revision, Intent::Composed(&payload)) {
                Err(Error::ScriptUsage) => {
                    self.notice =
                        tr("Shorten the task. Nothing sent.", "请缩短任务。未发送。").into();
                    return Ok(());
                }
                other => other?,
            }
        } else if let Some(resource) = self.coding.capabilities.resource(&self.draft)
            && matches!(action, Command::Send)
            && (pi(state) || rpi(state))
        {
            let payload = serde_json::json!({"content":[{"type":"text","text":self.draft}],"overrides":{"resource":resource}});
            match lookup.command(revision, Intent::Composed(&payload)) {
                Err(Error::ScriptUsage) => {
                    self.notice =
                        tr("Shorten the task. Nothing sent.", "请缩短任务。未发送。").into();
                    return Ok(());
                }
                other => other?,
            }
        } else if child {
            let payload = serde_json::json!({"content":[{"type":"text","text":self.draft}],"overrides":{"subagent":true}});
            match lookup.command(revision, Intent::Composed(&payload)) {
                Err(Error::ScriptUsage) => {
                    self.notice =
                        tr("Shorten the task. Nothing sent.", "请缩短任务。未发送。").into();
                    return Ok(());
                }
                other => other?,
            }
        } else if matches!(action, Command::Send) && self.position.context.active() {
            match self.prepare(wire, token, &lookup, prompts).await {
                Ok(Some(submission)) => submission,
                Ok(None) => return Ok(()),
                Err(e) => return self.composer_error(e),
            }
        } else {
            match lookup.command(revision, intent) {
                Err(Error::ScriptUsage) => {
                    self.coding.size_hint = Some(tr(
                        "Check message contents and size. Nothing sent.",
                        "请检查消息内容和长度。未发送。",
                    ));
                    return Ok(());
                }
                other => other?,
            }
        };
        prompts.check().await?;
        self.recovery_notice = Some(ui_format!(
            "Check request {} before retrying.",
            "请先核对请求 {}，再决定是否重试。",
            lookup.request_id
        ));
        let result = wire.submit_turn(token, &lookup, submission).await;
        // A lost POST and an admission receipt both require the original
        // request to survive disconnect until the native outcome is known.
        if self.hold_pi(&action, &lookup.request_id, revision, &result) {
            self.check_pi_delivery(wire, token, true).await?;
            return Ok(());
        }
        let accepted = match result {
            Ok(outcome) => outcome,
            Err(Error::PreviewExpired(_)) => {
                self.notice = if self.coding.capabilities.resource(&self.draft).is_some() {
                    self.coding.capabilities.resource_expired();
                    tr(
                        "Host resource changed. Check version before resending.",
                        "主机资源已变更。请核对版本后再发送。",
                    )
                } else {
                    tr(
                        "Preview expired. No turn started. Tab /manage to check or remove files.",
                        "预览已过期，未发起本轮。Tab /manage 核对或移除文件。",
                    )
                }
                .into();
                return self.refresh_after_write(wire, token).await;
            }
            Err(Error::Status(400)) if self.coding.capabilities.resource(&self.draft).is_some() => {
                self.coding.capabilities.resource_refused();
                self.notice = tr(
                    "Check arguments. Expanded prompt must have text and fit in 64 KiB.",
                    "请核对参数。展开后需有正文且不超过 64 KiB。",
                )
                .into();
                return self.refresh_after_write(wire, token).await;
            }
            Err(Error::Status(422))
                if (pi(self.snapshot()) || codex(self.snapshot()))
                    && matches!(action, Command::Send)
                    && self.position.context.turn_model.is_some() =>
            {
                self.coding.capabilities.invalidate();
                self.notice = tr(
                    "Not sent. Tab → model to reselect or use the session default.",
                    "未发送。Tab → model 重选或恢复会话默认值。",
                )
                .into();
                return self.refresh_after_write(wire, token).await;
            }
            Err(Error::Status(422))
                if (pi(self.snapshot()) || codex(self.snapshot()))
                    && matches!(action, Command::Send) =>
            {
                self.coding.capabilities.invalidate();
                self.notice = tr(
                    "Not sent. Check the original service, login and model. Recheck /status.",
                    "未发送。请核对原服务、登录和模型后复查 /status。",
                )
                .into();
                return self.refresh_after_write(wire, token).await;
            }
            Err(
                error @ (Error::Conflict | Error::RateLimited | Error::Status(400 | 413 | 422)),
            ) => {
                self.notice = if grok(self.snapshot())
                    && matches!(action, Command::Send)
                    && matches!(error, Error::Conflict | Error::Status(422))
                {
                    self.coding.capabilities.invalidate();
                    tr(
                        "Not sent. Check /status. New login? Start a new session.",
                        "未发送。请检查 /status。更换登录后请新建会话。",
                    )
                } else if matches!(error, Error::Status(422))
                    && agy(self.snapshot())
                    && matches!(action, Command::Send)
                {
                    self.coding.capabilities.invalidate();
                    tr(
                        "Not sent. Check AGY login, model and role. Tab → /status to recheck.",
                        "未发送。请检查 AGY 登录、模型和角色，再用 Tab → /status 复查。",
                    )
                } else {
                    tr(
                        "Request refused or changed. Review the current session.",
                        "请求被拒绝或已失效。请核对当前会话。",
                    )
                }
                .into();
                let refusal = self.notice.clone();
                self.refresh_after_write(wire, token).await?;
                if self.notice == refusal {
                    self.coding.refusal = Some((self.snapshot().revision, refusal));
                }
                return Ok(());
            }
            Err(e @ (Error::Denied | Error::Status(404))) => return Err(e),
            Err(_) => {
                // A lost reply is never a reason for a second POST.
                let control = match &action {
                    Command::Interrupt(t) => Some(("turn.interrupt", Some(t.clone()))),
                    Command::Apply(c, _) | Command::Respond(c) => Some((c.operation(), c.target())),
                    _ => None,
                };
                let pending = crate::connections::UncertainTurn {
                    control,
                    request: lookup.request_id.clone(),
                    revision,
                    message: matches!(
                        action,
                        Command::Send
                            | Command::Apply(
                                Control::Add(_) | Control::Steer(_) | Control::FollowUp(_),
                                _
                            )
                    )
                    .then(|| (self.draft.clone(), self.position.context.clone())),
                };
                match wire
                    .receipt(token, &lookup)
                    .await
                    .and_then(|receipt| pending.observed(receipt))
                {
                    Ok(Some(o)) => o,
                    Err(Error::Denied) => return Err(Error::Denied),
                    _ => {
                        self.position.uncertain = Some(Box::new(pending));
                        self.coding.focus = Focus::Draft;
                        self.notice = tr(
                            "Receipt unknown. Ctrl+R to check. Nothing resent.",
                            "回执未知，Ctrl+R 核对。没有重发。",
                        )
                        .into();
                        return Ok(());
                    }
                }
            }
        };
        match action {
            Command::Send => {
                let message = self.take_message();
                self.notice.clear();
                self.record_submission(accepted, lookup.request_id, message);
                self.position.reading = None;
                self.position.tools_reading = None;
                self.position.expanded = false;
            }
            // The refreshed lifecycle shows Stopping, Interrupted or the
            // actual terminal outcome. An acknowledgement cannot tell us which.
            Command::Interrupt(_) => self.notice.clear(),
            Command::Respond(_) | Command::Apply(..)
                if matches!(accepted.state, "failed" | "interrupted") =>
            {
                self.coding.focus = Focus::Draft;
                if let Command::Apply(Control::Add(_) | Control::Steer(_) | Control::FollowUp(_), _) =
                    action
                    && let Some((_, mode)) = &mut self.position.delivery
                {
                    *mode = Delivery::Changed;
                }
                self.notice = tr(
                    "Request failed or was cancelled. Check history.",
                    "请求已失败或取消，请核对历史。",
                )
                .into();
            }
            Command::Apply(control, _) => self.applied(control),
            Command::Compact => {
                if self.draft.trim() == "/compact" {
                    self.draft.clear();
                    self.position.caret = None;
                }
                self.notice = tr(
                    "Service accepted /compact. Check the native result.",
                    "服务已受理 /compact 请求。请核对结果。",
                )
                .into()
            }
            _ => {
                self.notice = tr(
                    "Decision received. Check the tool result.",
                    "决定已受理。请核对工具结果。",
                )
                .into();
                self.coding.receipt_notice = Some(self.notice.clone());
            }
        };
        self.refresh_after_write(wire, token).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;
    use serde_json::json;
    use yiwocode_protocol::events::{Replay, Stream};

    #[test]
    fn claude_text_only_commands_keep_typed_at_for_correction() {
        for prefix in ["/skill doctor ", "/init project ", "/code-review text x "] {
            let mut room = room_with(1, "", |s| {
                s["binding"]["profileId"] = json!("claude");
                s["binding"]["provider"] = json!("claude");
            });
            room.insert_coding(prefix);
            let event = Event::Key(KeyEvent::new(Key::Char('@'), KeyModifiers::NONE));
            assert!(matches!(room.edit_coding(event, false), Command::Stay));
            assert_eq!(room.draft, format!("{prefix}@"));
        }
    }

    #[test]
    fn claude_review_hint_requires_available_resumed_command() {
        for draft in ["/code-review", "/code-review text x"] {
            let mut room = room_with(1, "", |s| {
                s["binding"]["profileId"] = json!("claude");
                s["binding"]["provider"] = json!("claude");
            });
            room.insert_coding(draft);
            let hint = room.slash_hint().unwrap_or_default();
            assert!(
                hint.contains("/status") && !hint.contains("Claude message"),
                "{hint}"
            );
        }
    }

    pub(super) fn room(through: u64, reply: &str) -> Room {
        room_with(through, reply, |_| {})
    }

    pub(super) fn room_with(
        through: u64,
        reply: &str,
        edit: impl FnOnce(&mut serde_json::Value),
    ) -> Room {
        let mut state = json!({
            "serverId":"server","sessionId":"session","epoch":"epoch","throughSeq":through,
            "state":"active","revision":1,
            "binding":{"bindingId":"b","profileId":"codex","profileRevision":1,
                       "provider":"codex","model":"model","effort":"low","host":"host","root":"root"},
            "activeTurn":null,"approvals":[],"handoff":null,"openItems":[],
            "recentItems":[{"turnId":"turn","itemId":"answer","kind":"message","role":"assistant","text":reply}],
            "inputs":[],"queue":[],"dispatches":[]
        });
        edit(&mut state);
        let stream = Stream {
            server_id: "server",
            session_id: "session",
            epoch: "epoch",
        };
        Room {
            commit: Default::default(),
            title: String::new(),
            invalidated: false,
            replay: Replay::from_snapshot(1, stream, state.to_string().as_bytes(), 0).unwrap(),
            editing: true,
            readings: Default::default(),
            activity: Default::default(),
            tools: None,
            inputs: None,
            transfer: None,
            actions: None,
            position: Default::default(),
            coding: Editor::default(),
            notice: String::new(),
            recovery_notice: None,
            draft: String::new(),
            settings: Default::default(),
            preview: None,
            offline: false,
            drain_input: false,
            next: std::time::Instant::now(),
        }
    }

    #[test]
    fn private_acp_reopen_preserves_text_and_routes_letters_to_input() {
        let build = |state: &str| {
            room_with(1, "ok", |v| {
                v["state"] = json!(state);
                v["binding"] = json!({"bindingId":"b","profileId":"acp","profileRevision":1,
                "provider":"acp","model":"local/demo","effort":"default","host":"host","root":"root"});
            })
        };
        let mut active = build("active");
        let mut archived = build("archived");
        let mut editor = Editor::default();
        editor.open_menu();
        editor.refresh(active.snapshot(), archived.snapshot());
        assert!(editor.at_editor());
        let mut position = active.position.clone();
        position.scope = Some(active.scope());
        position.drafts = Some(Box::new(crate::connections::SessionDrafts {
            epoch: active.scope().epoch,
            binding: active.scope().binding,
            submitted: Some(crate::connections::SubmittedDraft {
                request: "uncertain".into(),
                turn: "earlier".into(),
                text: "check receipt".into(),
                context: Default::default(),
            }),
            saved: [("refused".into(), Default::default())].into(),
        }));
        archived.resume("draft v", position);
        let held = archived.position.drafts.as_ref().unwrap();
        assert_eq!(held.submitted.as_ref().unwrap().text, "check receipt");
        assert_eq!(held.saved[0].0, "refused");
        assert_eq!(archived.draft, "draft v");
        assert!(archived.read_only());
        active.editing = false;
        active.resume(&archived.draft, archived.position);
        active.restore_editor();
        assert!(active.editing && active.drain_input);
        assert!(!active.can_review_files() && !active.can_switch());
        assert_eq!(active.draft, "draft v");
        assert_eq!(
            active.position.drafts.as_ref().unwrap().saved[0].0,
            "refused"
        );
    }

    #[test]
    fn lost_receipt_cannot_become_unsent_after_a_transfer() {
        let mut room = room_with(4, "current", |v| {
            v["binding"] = json!({"bindingId":"new","profileId":"rpi","profileRevision":1,
                "provider":"rpi","model":"local/demo-1","effort":"off","host":"host","root":"root"});
        });
        let mut prior = room.scope();
        prior.profile = "claude".into();
        prior.binding = "prior".into();
        let mut position = crate::connections::Position {
            scope: Some(prior),
            uncertain: Some(Box::new(crate::connections::UncertainTurn {
                control: None,
                request: "original".into(),
                revision: 3,
                message: Some(("maybe sent".into(), Default::default())),
            })),
            ..Default::default()
        };
        room.resume("maybe sent", position.clone());
        assert!(!room.menu_flags().swap);
        position.drafts = Some(Box::new(crate::connections::SessionDrafts {
            epoch: room.scope().epoch,
            binding: "prior".into(),
            submitted: None,
            saved: [
                ("maybe sent".into(), Default::default()),
                ("keep".into(), Default::default()),
            ]
            .into(),
        }));
        room.resume("edited", position);
        assert!(room.draft.is_empty());
        let held = &room.position.drafts.as_ref().unwrap().saved;
        assert_eq!(
            held.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(),
            ["edited", "keep"]
        );
    }

    #[test]
    fn native_switch_holds_only_text_for_a_deliberate_swap() {
        let mut after = room_with(4, "current", |v| {
            v["binding"] = json!({"bindingId":"new","profileId":"rpi","profileRevision":1,
                "provider":"rpi","model":"local/demo-1","effort":"off","host":"host","root":"root"});
        });
        let mut old = after.scope();
        old.profile = "claude".into();
        old.binding = "prior".into();
        let mut position = crate::connections::Position {
            scope: Some(old),
            ..Default::default()
        };
        position.delivery = Some(("turn".into(), crate::connections::Delivery::Queue));
        after.notice = "Transfer received   Request old".into();
        after.resume("keep", position.clone());
        assert!(after.notice.is_empty());
        assert!(after.draft.is_empty());
        assert!(after.position.delivery.is_none());
        assert!(after.menu_flags().swap);
        let (text, ctx) = after
            .position
            .drafts
            .as_ref()
            .unwrap()
            .saved
            .front()
            .unwrap();
        assert_eq!(text, "keep");
        assert!(!ctx.active());
        after.position = Default::default();
        // Another device can complete both legs between two snapshots.
        position.scope.as_mut().unwrap().profile = "rpi".into();
        after.resume("round trip", position.clone());
        assert!(after.draft.is_empty());
        assert!(after.menu_flags().swap);
        after.position = Default::default();
        position.scope.as_mut().unwrap().draft_reset = 3;
        after.resume("before loss", position.clone());
        assert!(!after.menu_flags().swap);
        position.scope.as_mut().unwrap().draft_reset = 0;
        position.scope.as_mut().unwrap().root = Some("different".into());
        after.resume("private", position);
        assert!(!after.menu_flags().swap);
    }

    pub(super) fn render(room: &mut Room, width: usize, height: usize) -> Frame {
        let mut frame = Frame {
            width,
            height,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        assert!(!room.render_coding(&mut frame));
        frame
    }

    fn key(room: &mut Room, key: Key) {
        let input = Event::Key(KeyEvent::new(key, KeyModifiers::NONE));
        assert!(matches!(room.edit_coding(input, false), Command::Stay));
    }

    #[test]
    fn pi_and_rpi_expand_historical_tools() {
        for name in ["pi", "rpi"] {
            let mut session = room_with(1, "ok", |state| {
                state["binding"]["profileId"] = json!(name);
                state["binding"]["provider"] = json!(name);
                state["binding"]["model"] = json!("local/model");
                state["binding"]["effort"] = json!("low");
            });
            let event = Event::Key(KeyEvent::new(Key::Char('o'), KeyModifiers::CONTROL));
            assert!(matches!(session.edit_coding(event, false), Command::Stay));
            assert!(session.tools_expanded());
            assert!(session.menu_flags().tools);
        }
    }

    #[test]
    fn agy_text_input_keeps_tool_history_accessible() {
        let mut session = room_with(1, "ok", |state| {
            state["binding"]["profileId"] = json!("agy");
            state["binding"]["provider"] = json!("agy");
            state["binding"]["model"] = json!("gemini-4-neon-low");
            state["binding"]["effort"] = json!("default");
        });
        assert!(enabled(session.snapshot()));
        let flags = session.menu_flags();
        assert!(flags.plain_native && flags.tools);
        let event = Event::Key(KeyEvent::new(Key::Char('o'), KeyModifiers::CONTROL));
        assert!(matches!(session.edit_coding(event, false), Command::Stay));
        assert!(session.tools_expanded());
        key(&mut session, Key::Tab);
        let input = Event::Key(KeyEvent::new(Key::Char('o'), KeyModifiers::NONE));
        assert!(matches!(session.edit_coding(input, false), Command::Back));
        assert!(!session.tools_expanded());
    }

    #[test]
    fn cancelled_pi_input_preserves_the_newer_edit_after_reopening() {
        for newer in ["", "later"] {
            let mut session = room_with(1, "", |state| {
                state["binding"]["profileId"] = json!("pi");
                state["binding"]["provider"] = json!("pi");
                state["binding"]["model"] = json!("local/test");
                state["binding"]["effort"] = json!("low");
            });
            session.insert_coding("kept");
            assert!(session.hold_pi(
                &Command::Apply(Control::Steer("turn".into()), "kept".into()),
                "req",
                1,
                &Err(Error::Protocol)
            ));
            session.insert_coding(newer);
            for status in ["claimed", "attempting", "unknown", "closed"] {
                assert!(!session.settle_pi(status));
                assert_eq!(session.draft, newer);
            }
            let encoded = serde_json::to_vec(&session.position.pi_delivery).unwrap();
            session.position.pi_delivery = serde_json::from_slice(&encoded).unwrap();
            assert!(session.settle_pi("cancelled"));
            assert!(!session.settle_pi("cancelled"));
            if newer.is_empty() {
                assert_eq!(session.draft, "kept");
                assert_eq!(session.position.delivery.unwrap().1, Delivery::Changed);
            } else {
                assert_eq!(session.draft, newer);
                assert_eq!(session.position.drafts.unwrap().saved[0].0, "kept");
            }
        }
    }

    #[test]
    fn multiple_admitted_pi_inputs_are_reconciled_independently() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
        });
        for (i, text) in ["first", "next"].iter().enumerate() {
            session.insert_coding(text);
            let command = Command::Apply(Control::Steer("turn".into()), text.to_string());
            let result = Ok(crate::turns::Outcome {
                operation: "turn.steer".into(),
                turn: "turn".into(),
                revision: i as u64 + 2,
                state: "claimed",
                attempt: None,
            });
            assert!(session.hold_pi(&command, text, i as u64 + 1, &result));
        }
        assert!(session.settle_pi("completed"));
        assert_eq!(
            session.position.pi_delivery.as_ref().unwrap().request,
            "first"
        );
        assert!(session.settle_pi("cancelled"));
        assert_eq!(session.draft, "first");
        assert!(session.position.pi_delivery.is_none());
    }

    #[test]
    fn failed_pi_follow_up_after_lost_reply_is_not_a_sendable_draft() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
        });
        session.insert_coding("sent");
        let command = Command::Apply(Control::FollowUp("turn".into()), "sent".into());
        assert!(!session.hold_pi(&command, "req", 7, &Err(Error::Conflict)));
        assert_eq!(session.draft, "sent");
        assert!(session.hold_pi(&command, "req", 7, &Err(Error::Protocol)));
        let pending = session.position.pi_delivery.as_ref().unwrap();
        assert!(pending.follow_up);
        assert_eq!(pending.turn, "turn");
        assert_eq!(pending.request, "req");
        assert_eq!(pending.revision, 8);
        assert!(session.draft.is_empty());
        session.insert_coding("new");
        assert!(session.settle_pi("failed"));
        assert_eq!(session.draft, "new");
        assert_eq!(session.saved_drafts(), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn missing_pi_receipt_needs_explicit_release_without_resending() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
        });
        session.insert_coding("old");
        let command = Command::Apply(Control::FollowUp("turn".into()), "old".into());
        assert!(session.hold_pi(&command, "request", 6, &Err(Error::Protocol)));
        session.insert_coding("new");
        session.review_missing_pi();
        assert!(!session.composer_open());
        session.position.pi_delivery.as_mut().unwrap().missing = true;
        session.review_missing_pi();
        assert!(session.composer_open());
        let target =
            crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
        let wire = Wire::new(&target);
        let mut prompts = Prompts::open().unwrap();
        for confirmed in [false, true] {
            let key = Event::Key(KeyEvent::new(Key::Char('x'), KeyModifiers::NONE));
            session
                .coding_input(&wire, "", key, confirmed, &mut prompts)
                .await
                .unwrap();
            assert_eq!(session.position.pi_delivery.is_none(), confirmed);
            assert_eq!(session.draft, "new");
        }
        assert_eq!(session.saved_drafts(), 1);
        assert!(!session.composer_open());
        let enter = Event::Key(KeyEvent::new(Key::Enter, KeyModifiers::NONE));
        assert!(matches!(session.edit_coding(enter, true), Command::Send));
    }

    #[test]
    fn pi_model_opens_turn_settings_instead_of_claude_inspection() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
            state["activeTurn"] = json!(null);
        });
        session.coding.capabilities.enable("model.set");
        session.insert_coding("/model");
        for width in [80, 120] {
            let frame = render(&mut session, width, 24);
            assert!(frame.keys.contains("Enter settings"));
        }
        assert!(matches!(
            session.slash_submit(Command::Send),
            Command::Open('h')
        ));
    }

    #[test]
    fn corrected_delegation_clears_the_refusal() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
            state["activeTurn"] = json!(null);
        });
        session.coding.capabilities.enable("agent.delegate");
        session.insert_coding("/subagent \u{feff}");
        assert!(matches!(session.slash_submit(Command::Send), Command::Stay));
        assert!(!session.notice.is_empty());
        let edit = Event::Paste("检查".into());
        assert!(session.slash_key(&edit).is_none());
        session.edit_coding(edit, true);
        assert!(session.notice.is_empty());
        assert!(matches!(session.slash_submit(Command::Send), Command::Send));
    }

    #[test]
    fn pi_delegation_only_prepares_the_current_draft() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
            state["activeTurn"] = json!(null);
        });
        session.insert_coding("Count these items");
        assert!(!session.menu_flags().subagent);
        session.coding.capabilities.enable("agent.delegate");
        assert!(session.menu_flags().subagent);
        for _ in 0..2 {
            session.open_menu();
            let key = Event::Key(KeyEvent::new(Key::Char('g'), KeyModifiers::NONE));
            assert!(matches!(session.edit_coding(key, true), Command::Back));
            assert_eq!(session.draft, "/subagent Count these items");
        }
    }

    #[test]
    fn claude_invalid_history_title_retains_the_draft_and_explains_characters() {
        let mut session = room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("claude");
            state["binding"]["provider"] = json!("claude");
            state["binding"]["model"] = json!("claude-sonnet-4-6");
            state["binding"]["effort"] = json!("default");
        });
        for draft in [
            "/native-title Atlas Harbor?",
            "/native-title",
            "/native-title  Atlas",
        ] {
            session.draft = draft.into();
            assert!(matches!(session.slash_submit(Command::Send), Command::Stay));
            assert_eq!(session.draft, draft);
            assert!(session.notice.contains("80") && session.notice.contains('_'));
        }
    }

    #[test]
    fn claude_unknown_keeps_drafts_without_delivery_actions() {
        let mut session = room_with(1, "partial", |state| {
            state["binding"]["profileId"] = json!("claude");
            state["binding"]["provider"] = json!("claude");
            state["binding"]["model"] = json!("claude-sonnet-4-6");
            state["binding"]["effort"] = json!("default");
            state["activeTurn"] = json!({"turnId":"turn","state":"unknown"});
        });
        session.insert_coding("saved");
        session.position.delivery = Some(("turn".into(), Delivery::Changed));
        assert!(!session.menu_flags().active);
        assert!(!session.menu_flags().subagent);
        assert!(!session.menu_flags().changed);
        assert!(!session.can_submit_draft());
        let frame = render(&mut session, 77, 20);
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.contains("Claude Code history") || row.contains("Claude Code 历史"))
        );
        assert!(!frame.keys.contains("delivery"));
        assert!(frame.rows.iter().any(|row| row.contains("Tab → Ctrl+N")));
        assert_eq!(session.draft, "saved");
    }

    #[test]
    fn pi_unknown_keeps_drafts_without_delivery_actions() {
        let mut session = room_with(1, "partial", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
            state["activeTurn"] = json!({"turnId":"turn","state":"unknown"});
        });
        session.insert_coding("saved");
        session.position.delivery = Some(("turn".into(), Delivery::Changed));
        assert!(!session.menu_flags().active);
        assert!(!session.menu_flags().subagent);
        assert!(!session.menu_flags().changed);
        assert!(!session.can_submit_draft());
        let frame = render(&mut session, 77, 20);
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.contains("Pi history") || row.contains("Pi 历史"))
        );
        assert!(!frame.keys.contains("delivery"));
        assert_eq!(session.draft, "saved");
    }

    #[test]
    fn grok_closed_history_keeps_a_draft_without_send() {
        let mut session = room_with(1, "partial", |state| {
            state["binding"]["profileId"] = json!("grok");
            state["binding"]["provider"] = json!("grok");
            state["binding"]["model"] = json!("grok-4.7");
            state["binding"]["effort"] = json!("default");
        });
        assert!(!session.can_submit_draft());
        assert!(!render(&mut session, 80, 24).keys.contains("send"));
        session.coding.capabilities.enable("toolEvents");
        session.insert_coding("saved");
        assert!(!session.can_submit_draft());
        let frame = render(&mut session, 80, 24);
        assert!(!frame.keys.contains("send"));
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.contains("new session") || row.contains("新建会话"))
        );
        assert_eq!(session.draft, "saved");
        session.coding.capabilities.enable("turn.start");
        assert!(session.can_submit_draft());
    }

    #[test]
    fn grok_unknown_keeps_drafts_without_delivery_actions() {
        let mut session = room_with(1, "partial", |state| {
            state["binding"]["profileId"] = json!("grok");
            state["binding"]["provider"] = json!("grok");
            state["binding"]["model"] = json!("grok-4.7");
            state["binding"]["effort"] = json!("default");
            state["activeTurn"] = json!({"turnId":"turn","state":"unknown"});
        });
        session.insert_coding("saved");
        session.position.delivery = Some(("turn".into(), Delivery::Changed));
        assert!(!session.menu_flags().active);
        assert!(!session.menu_flags().changed);
        assert!(!session.can_submit_draft());
        let frame = render(&mut session, 77, 20);
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.contains("Grok history") || row.contains("Grok 历史"))
        );
        assert!(!frame.keys.contains("delivery"));
        assert_eq!(session.draft, "saved");
    }

    #[test]
    fn agy_unknown_keeps_drafts_without_delivery_actions() {
        let mut session = room_with(1, "partial", |state| {
            state["binding"]["profileId"] = json!("agy");
            state["binding"]["provider"] = json!("agy");
            state["binding"]["model"] = json!("gemini-4-neon-low");
            state["binding"]["effort"] = json!("default");
            state["activeTurn"] = json!({"turnId":"turn","state":"unknown"});
        });
        session.insert_coding("saved");
        session.position.delivery = Some(("turn".into(), Delivery::Changed));
        assert!(!session.menu_flags().active);
        assert!(!session.menu_flags().changed);
        assert!(!session.can_submit_draft());
        let frame = render(&mut session, 77, 20);
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.contains("AGY history") || row.contains("AGY 历史"))
        );
        assert!(!frame.keys.contains("delivery"));
        assert_eq!(session.draft, "saved");
    }

    #[test]
    fn explicit_delivery_binds_to_the_same_turn_and_never_falls_back() {
        let active = |id: &str, offered: bool| {
            room_with(2, "", |state| {
                state["activeTurn"] = json!({"turnId":id,"state":"running","platformQueue":true,
                "liveActions":if offered { vec!["turn.steer","turn.follow_up"] } else {vec![]}});
            })
        };
        for (mode, operation, target) in [
            (Delivery::Queue, "queue.add", "b"),
            (Delivery::Steer, "turn.steer", "first"),
            (Delivery::FollowUp, "turn.follow_up", "first"),
        ] {
            let mut original = active("first", true);
            original.position.scope = Some(original.scope());
            original.insert_coding("next");
            original.choose_delivery(mode);
            assert!(
                matches!(original.delivery_command(),Some(Command::Apply(control,value)) if control.operation()==operation && control.reference()==target && value=="next")
            );
            original.position.context.reasoning = Some("low".into());
            assert!(original.delivery_command().is_none());
            original.position.context.reasoning = None;
            for mut changed in [active("second", true), room(3, "done")] {
                changed.resume(&original.draft, original.position.clone());
                assert!(changed.delivery_command().is_none());
                assert_eq!(changed.draft, "next");
                assert_eq!(changed.position.delivery.unwrap().1, Delivery::Changed);
            }
            if mode != Delivery::Queue {
                let mut unavailable = active("first", false);
                unavailable.resume(&original.draft, original.position.clone());
                assert!(unavailable.delivery_command().is_none());
            }
        }
    }

    #[test]
    fn a_replaced_question_discards_the_pending_reply_and_blocks_buffered_keys() {
        let question = |id: &str| {
            room_with(2, "", |state| {
                state["activeTurn"] = json!({"turnId":"turn","state":"waiting_input"});
                state["inputs"] = json!([{"turnId":"turn","inputId":id,"questionCount":2,"prompt":"Which? Why?"}]);
            })
        };
        let mut room = question("prompt");
        room.insert_coding("ordinary");
        room.open_question();
        room.edit_coding(Event::Paste("first".into()), true);
        let enter = Event::Key(KeyEvent::new(Key::Enter, KeyModifiers::NONE));
        let mut frame = Frame {
            width: 77,
            height: 20,
            title: String::new(),
            rows: Vec::new(),
            keys: String::new(),
        };
        assert!(room.render_coding(&mut frame));
        assert!(matches!(
            room.edit_coding(enter.clone(), true),
            Command::Stay
        ));
        room.edit_coding(
            Event::Paste(
                "
second"
                    .into(),
            ),
            true,
        );
        assert!(matches!(
            room.edit_coding(enter.clone(), false),
            Command::Stay
        ));
        let repeated = Event::Key(KeyEvent::new_with_kind(
            Key::Enter,
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ));
        assert!(matches!(room.edit_coding(repeated, true), Command::Stay));
        assert!(
            matches!(room.edit_coding(enter.clone(),true),Command::Apply(Control::Input{prompt,..},reply) if prompt=="prompt" && reply=="first
second")
        );
        let next = question("new");
        room.coding.refresh(room.replay.snapshot(), next.snapshot());
        room.replay = next.replay;
        room.check_work();
        assert!(room.position.answer.is_none());
        assert!(matches!(room.coding.focus, Focus::Stale));
        assert!(matches!(room.edit_coding(enter, true), Command::Stay));
        assert_eq!(room.draft, "ordinary");
    }

    #[test]
    fn editing_and_paste_preserve_whole_graphemes_and_interior_caret() {
        let mut room = room(1, "");
        room.edit_coding(Event::Paste("中文\ne\u{301}👩‍💻q".into()), false);
        key(&mut room, Key::Left);
        key(&mut room, Key::Backspace);
        assert_eq!(room.draft, "中文\ne\u{301}q");
        key(&mut room, Key::Left);
        key(&mut room, Key::Delete);
        key(&mut room, Key::Up);
        key(&mut room, Key::Right);
        assert!(matches!(
            room.edit_coding(Event::Paste("/i\nj".into()), false),
            Command::Stay
        ));
        assert_eq!(room.draft, "中/i\nj文\nq");
        let frame = render(&mut room, 77, 20);
        assert!(frame.rows.iter().any(|s| s == "> j▏文"));
    }

    #[test]
    fn reading_anchor_survives_resize_new_output_and_session_return() {
        let text = (0..64)
            .map(|n| format!("line {n} {}\n", "字".repeat(33)))
            .collect::<String>();
        let mut original = room(5, &text);
        render(&mut original, 77, 20);
        key(&mut original, Key::PageUp);
        let before = render(&mut original, 77, 20);
        let prefix = before.rows[0].split('字').next().unwrap();
        assert!(prefix.starts_with("line "));
        original.position.scope = Some(original.scope());
        original.insert_coding("abc");
        key(&mut original, Key::Left);
        let mut resumed = room(8, &format!("{text}latest"));
        resumed.resume(&original.draft, original.position);
        let after = render(&mut resumed, 38, 18);
        assert!(
            after.rows[0].starts_with(prefix),
            "{:?} vs {:?}",
            after.rows[0],
            prefix
        );
        assert!(after.rows.iter().any(|s| s.contains(tr("3 new", "3 条新"))));
        assert!(after.rows.iter().any(|s| s == "> ab▏c"));
        let tools = KeyEvent::new(Key::Char('o'), KeyModifiers::CONTROL);
        assert!(matches!(
            resumed.edit_coding(Event::Key(tools), false),
            Command::Stay
        ));
        render(&mut resumed, 38, 18);
        key(&mut resumed, Key::PageUp);
        assert!(resumed.position.tools_reading.is_some());
        key(&mut resumed, Key::Esc);
        assert_eq!(render(&mut resumed, 38, 18).rows, after.rows);
        key(&mut resumed, Key::PageUp);
        let back = render(&mut resumed, 38, 18);
        assert_ne!(back.rows[0], after.rows[0]);
        assert_eq!(resumed.position.reading.as_ref().unwrap().through, 5);
        key(&mut resumed, Key::End);
        assert!(resumed.position.reading.is_none());
        assert!(
            render(&mut resumed, 77, 20)
                .rows
                .iter()
                .any(|s| s == "latest")
        );
    }

    #[test]
    fn compact_menu_keeps_the_answer_or_the_current_reading_anchor() {
        let mut room = room(7, &format!("{}Latest answer", "Older row\n".repeat(45)));
        room.activity.history.entries.push(history::Entry::Outcome {
            rate_limited: false,
            context_overflow: false,
            permission_denied: false,
            turn: "turn".into(),
            kind: "turn.completed".into(),
            usage: Some("input 20389 tokens native ".repeat(17)),
        });
        room.insert_coding("再检查一下空缓存的情况。");
        let frame = render(&mut room, 77, 20);
        assert!(frame.rows[room.caret_row()].contains("再检查"));
        assert!(room.action_history(8).iter().any(|s| s == "Latest answer"));
        key(&mut room, Key::PageUp);
        let reading = render(&mut room, 77, 20);
        assert_eq!(room.action_history(8), reading.rows[..8]);
    }

    #[test]
    fn long_session_title_keeps_id_and_destination_on_the_first_line() {
        use unicode_width::UnicodeWidthStr;
        let mut room = room(1, "answer");
        room.title = "中文标题".repeat(30);
        for (width, height) in [(117, 32), (77, 20)] {
            let heading = render(&mut room, width, height).title;
            assert!(heading.contains("#sessio"));
            assert!(heading.ends_with("host / root"));
            assert!(heading.width() + "YiwoCode   /   ".width() <= width);
        }
    }

    #[test]
    fn long_draft_keeps_the_caret_visible_and_menu_newline_inserts_at_it() {
        let mut room = room(1, "answer");
        room.insert_coding(&"早安👋🏽\r\n".repeat(20));
        render(&mut room, 77, 20);
        for _ in 0..10 {
            key(&mut room, Key::Up);
        }
        key(&mut room, Key::Right);
        for (width, height) in [(117, 32), (77, 20), (9, 4)] {
            let frame = render(&mut room, width, height);
            assert_eq!(frame.rows[room.caret_row()], "> 早▏安👋🏽");
            assert!(frame.rows.len() <= height);
            if width >= 77 {
                for hint in ["Enter", "Ctrl+J", "Tab", "Ctrl+P", "PgUp", "Esc"] {
                    assert!(
                        frame.keys.contains(hint),
                        "{hint} missing from {}",
                        frame.keys
                    );
                }
            }
        }
        let at = room.position.caret;
        room.open_menu();
        assert!(matches!(
            room.edit_coding(Event::Paste("n\r".into()), true),
            Command::Stay
        ));
        assert_eq!(room.position.caret, at);
        let newline = KeyEvent::new(Key::Char('n'), KeyModifiers::NONE);
        assert!(matches!(
            room.edit_coding(Event::Key(newline), false),
            Command::Back
        ));
        assert!(room.draft.contains("早\n安👋🏽"));
    }

    #[test]
    fn draft_stays_at_the_bottom_and_oversized_paste_is_atomic() {
        let mut room = room(1, "answer");
        let wide = render(&mut room, 117, 32);
        assert_eq!(room.editor_start(), 27);
        assert_eq!(room.caret_row(), 29);
        assert!(wide.rows[room.caret_row()].contains('/'));
        room.insert_coding("a👩‍💻b");
        key(&mut room, Key::Left);
        let compact = render(&mut room, 77, 20);
        assert_eq!(room.editor_start(), 17);
        assert_eq!(room.caret_row(), 18);
        assert_eq!(compact.rows[room.caret_row()], "> a👩‍💻▏b");
        assert!(matches!(
            room.edit_coding(Event::Paste("q".repeat(8192)), false),
            Command::Stay
        ));
        key(&mut room, Key::Char('i'));
        assert_eq!(room.draft, "a👩‍💻ib");
    }

    #[test]
    fn old_anchor_cannot_restore_text_outside_the_current_window_or_scope() {
        let mut prior = room(5, "first");
        render(&mut prior, 77, 20);
        key(&mut prior, Key::PageUp);
        prior.position.scope = Some(prior.scope());
        prior.insert_coding("private");
        let mut current = room(7, &"second\n".repeat(8300));
        current.resume(&prior.draft, prior.position.clone());
        let frame = render(&mut current, 77, 20);
        assert!(frame.rows.iter().all(|s| !s.contains("first")));
        assert!(
            frame
                .rows
                .iter()
                .any(|s| s.contains(tr("unavailable", "不可用")))
        );
        assert!(current.coding.rows.len() <= 8192);
        let mut changed = room(8, "");
        prior.position.scope.as_mut().unwrap().epoch = "other".into();
        changed.resume(&prior.draft, prior.position);
        assert!(changed.draft.is_empty() && changed.position.reading.is_none());
    }

    #[test]
    fn markdown_and_expanded_output_share_the_current_editor() {
        let mut room = room(11, "## Result\n- **Fixed**\n```rust\nfn example() {}\n```");
        room.insert_coding("abc");
        key(&mut room, Key::Left);
        let lines = render(&mut room, 77, 20).rows;
        assert!(lines.iter().any(|row| row == "Result"));
        assert!(lines.iter().any(|row| row == "• Fixed"));
        let toggle = KeyEvent::new(Key::Char('o'), KeyModifiers::CONTROL);
        room.edit_coding(Event::Key(toggle), false);
        let frame = render(&mut room, 77, 20);
        assert!(frame.rows.iter().any(|row| row.contains("fn example() {}")));
        assert_eq!(frame.rows[room.caret_row()], "> ab▏c");
    }

    #[test]
    fn readings_are_reachable_from_coding_without_changing_the_draft() {
        let mut room = room(1, "");
        room.insert_coding("draft");
        room.open_menu();
        let input = Event::Key(KeyEvent::new(Key::Char('u'), KeyModifiers::NONE));
        room.edit_coding(input, false);
        assert!(room.readings.open);
        assert!(!room.editor_active());
        assert_eq!(room.draft, "draft");
    }

    #[test]
    fn only_a_fresh_key_can_copy_a_complete_visible_code_block() {
        let mut room = room(
            7,
            "\u{1b} unsafe preamble\n~~~rs\nfn demo() { /* 世界 */ }\n~~~\n```sh\npartial",
        );
        room.insert_coding("draft");
        render(&mut room, 77, 20);
        assert!(
            room.coding
                .rows
                .iter()
                .any(|r| r.tone == crate::tui::screen::Tone::Code)
        );
        let preview = Event::Key(KeyEvent::new(Key::Char('y'), KeyModifiers::CONTROL));
        room.edit_coding(preview, false);
        assert!(matches!(room.coding.focus, Focus::Copy(_)));
        let enter = KeyEvent::new(Key::Enter, KeyModifiers::NONE);
        let repeat = KeyEvent {
            kind: KeyEventKind::Repeat,
            ..enter
        };
        for (input, ready) in [
            (Event::Key(enter), false),
            (Event::Key(repeat), true),
            (Event::Paste("\r".into()), true),
        ] {
            assert!(matches!(room.edit_coding(input, ready), Command::Stay));
        }
        let Command::Copy(code) = room.edit_coding(Event::Key(enter), true) else {
            panic!("expected a copy request")
        };
        assert_eq!(&*code.code, "fn demo() { /* 世界 */ }\n");
        assert!(room.still_visible(&code));
        assert!(!self::room(8, "redacted").still_visible(&code));
        assert_eq!(room.draft, "draft");
    }

    #[test]
    fn unsafe_incomplete_and_oversized_blocks_cannot_request_a_clipboard_write() {
        for block in [
            "```sh\npartial".to_owned(),
            "```\n\x1b]52;c;eA==\x07\n```".into(),
            "```\na\u{202e}b\n```".into(),
            format!("```\n{}\n```", "z".repeat(32769)),
        ] {
            let mut room = room(1, &block);
            let frame = render(&mut room, 77, 20);
            assert!(
                !frame
                    .rows
                    .iter()
                    .any(|r| r.contains(['\x07', '\x1b', '\u{202e}']))
            );
            let preview = Event::Key(KeyEvent::new(Key::Char('y'), KeyModifiers::CONTROL));
            room.edit_coding(preview, false);
            assert!(room.editor_active());
        }
    }

    #[test]
    fn expanded_tool_reading_survives_new_output_and_earlier_pages() {
        let output = (0..75).map(|n| format!("step {n}\n")).collect::<String>();
        let mut room = room(16, "answer");
        room.insert_coding("draft");
        key(&mut room, Key::Left);
        let tool = |seq, text| history::Entry::Tool {
            turn: "turn".into(),
            id: format!("tool-{seq}"),
            seq,
            name: Some("Command".into()),
            text,
            truncated: false,
            result: None,
        };
        room.activity.history.entries = vec![tool(8, output.clone())];
        render(&mut room, 77, 20);
        room.toggle_tools();
        render(&mut room, 77, 20);
        key(&mut room, Key::PageUp);
        let before = render(&mut room, 77, 20);
        assert!(before.rows[0].contains("step"));
        room.activity.history.entries =
            vec![tool(3, "older".into()), tool(8, format!("{output}more\n"))];
        room.coding.cached = None;
        let after = render(&mut room, 77, 20);
        assert_eq!(before.rows[0], after.rows[0]);
        assert_eq!(after.rows[room.caret_row()], "> draf▏t");
        room.toggle_tools();
        let folded = render(&mut room, 77, 20);
        assert!(!folded.rows.contains(&before.rows[0]));
        assert!(folded.rows[0].contains("Command"));
        assert!(
            folded
                .rows
                .iter()
                .any(|r| r.contains(tr("Reading", "回看中")))
        );
        room.toggle_tools();
        assert_eq!(render(&mut room, 77, 20).rows[0], before.rows[0]);
        key(&mut room, Key::End);
        let latest = render(&mut room, 77, 20);
        assert!(latest.rows.iter().any(|r| r.contains("more")));
    }

    #[test]
    fn scrolling_after_expanding_keeps_message_anchor_when_folding() {
        let text = (0..65).map(|n| format!("body {n}\n")).collect::<String>();
        let mut room = room(15, &text);
        room.insert_coding("draft");
        key(&mut room, Key::Left);
        render(&mut room, 77, 20);
        room.toggle_tools();
        for _ in 0..2 {
            render(&mut room, 77, 20);
            key(&mut room, Key::PageUp);
        }
        let before = render(&mut room, 77, 20);
        assert!(before.rows[0].starts_with("body"));
        room.toggle_tools();
        let after = render(&mut room, 77, 20);
        assert_eq!(before.rows[0], after.rows[0]);
        assert!(
            after
                .rows
                .iter()
                .any(|r| r.contains(tr("Reading", "回看中")))
        );
        assert_eq!(after.rows[room.caret_row()], "> draf▏t");
    }

    #[test]
    fn live_additions_do_not_repeat_previous_tool_receipts() {
        use history::Entry;
        let mut room = room_with(8, "First answer", |state| {
            let list = state["recentItems"].as_array_mut().unwrap();
            for (id, role, text) in [
                ("follow", "user", "Later request"),
                ("reply", "assistant", "Next answer"),
            ] {
                list.push(
                    json!({"turnId":"turn","itemId":id,"kind":"message","role":role,"text":text}),
                );
            }
        });
        let tool = |seq, name: &str| Entry::Tool {
            turn: "turn".into(),
            id: format!("tool-{seq}"),
            seq,
            name: Some(name.into()),
            result: Some("Completed".into()),
            text: String::new(),
            truncated: false,
        };
        room.activity.history.entries = vec![
            tool(1, "First receipt"),
            Entry::Message {
                turn: "turn".into(),
                id: "follow".into(),
                sender: Some((true, "You".into())),
                text: "Later request".into(),
            },
            tool(5, "Next receipt"),
        ];
        let text = render(&mut room, 100, 40).rows.join("\n");
        assert_eq!(text.matches("First receipt").count(), 1, "{text}");
        assert_eq!(text.matches("Next receipt").count(), 1, "{text}");
        assert!(text.find("First receipt") < text.find("Later request"));
        assert!(text.find("Next receipt") > text.find("Later request"));
    }

    #[test]
    fn expanded_f2_reads_long_tool_lines_without_editing_the_draft() {
        let mut room = room(4, "Answer");
        room.activity.history.entries.push(history::Entry::Tool {
            turn: "turn".into(),
            id: "tool".into(),
            seq: 1,
            name: Some("Inspect".into()),
            result: None,
            text: format!("short\n{}END\x1b]52;c;never\x07", "界".repeat(60)),
            truncated: false,
        });
        room.insert_coding("draft");
        key(&mut room, Key::Left);
        room.toggle_tools();
        render(&mut room, 77, 20);
        key(&mut room, Key::PageUp);
        let before = render(&mut room, 77, 20);
        key(&mut room, Key::F(2));
        let panel = render(&mut room, 77, 20);
        assert!(panel.title.contains(tr("Read only", "只读")));
        assert!(matches!(
            room.edit_coding(Event::Paste("test\r".into()), true),
            Command::Stay
        ));
        key(&mut room, Key::Enter);
        key(&mut room, Key::Right);
        let panel = render(&mut room, 77, 20);
        assert!(panel.rows.iter().any(|s| s.contains("END")));
        assert!(!panel.rows.iter().any(|s| s.contains(['\x1b', '\x07'])));
        assert!(matches!(
            room.edit_coding(
                Event::Key(KeyEvent::new(Key::Esc, KeyModifiers::NONE)),
                false
            ),
            Command::Back
        ));
        room.coding.focus = Focus::Draft;
        assert_eq!(render(&mut room, 77, 20).rows, before.rows);
    }
}
