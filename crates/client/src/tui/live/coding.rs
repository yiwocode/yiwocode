//! A private, server-bound coding session. Only the editor consumes text.
//! An active turn never changes an editing key into a queue or approval action.
mod clipboard;
mod composer;
mod editor;
pub(super) mod history;
mod markdown;
mod recovery;
mod review;
mod tool_reader;
mod view;

use super::{
    Control, Error, Event, Frame, Intent, Key, KeyModifiers, Lookup, Prompts, Room, Snapshot, Wire,
    command_id, tr,
};
use crate::tui::screen::wrap;
use crate::tui::{Agent, valid_rpi_target};
use crate::turns::Readback;
use crossterm::event::KeyEventKind;
use review::{Kind, Review};

pub(super) fn profile(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()).is_some()
}

fn rpi(state: &Snapshot) -> bool {
    Agent::for_profile(state.binding.profile_id.as_str()) == Some(Agent::Rpi)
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
        Some(Agent::Rpi) => {
            provider.as_str() == "rpi"
                && b.profile_revision == 1
                && valid_rpi_target(model.as_str(), effort.as_str())
        }
        None => false,
    }
}

#[derive(Default)]
enum Focus {
    #[default]
    Draft,
    Menu,
    Composer(composer::Panel),
    Review(Review),
    Copy(clipboard::Selection),
    Tool(tool_reader::Reader),
    Stale,
}

#[derive(Default)]
pub(super) struct Editor {
    focus: Focus,
    waiting_to_send: bool,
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
    Compact,
    Open(char),
    Interrupt(String),
    Copy(clipboard::Block),
    Respond(Control),
    Refresh,
}

impl Editor {
    pub(super) fn open_menu(&mut self) {
        self.focus = Focus::Menu;
    }

    pub(super) fn menu(&self) -> bool {
        matches!(self.focus, Focus::Menu)
    }
    pub(super) fn reviewing(&self) -> bool {
        matches!(self.focus, Focus::Review(_) | Focus::Copy(_))
    }
    pub(super) fn at_editor(&self) -> bool {
        matches!(self.focus, Focus::Draft)
    }

    pub(super) fn refresh(&mut self, before: &Snapshot, after: &Snapshot) {
        self.cached = None;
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
    pub(in crate::tui) fn editor_active(&self) -> bool {
        !self.readings.open && self.coding.at_editor()
    }

    pub(super) fn composer_open(&self) -> bool {
        matches!(self.coding.focus, Focus::Composer(_))
    }

    pub(in crate::tui) fn tools_expanded(&self) -> bool {
        self.position.expanded
    }

    pub(in crate::tui) fn menu_flags(&self) -> (bool, bool, bool, bool) {
        let state = self.snapshot();
        (
            review::request(state).is_some(),
            review::interruptible(state),
            self.saved_drafts() > 0,
            !rpi(state),
        )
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

    fn edit_coding(&mut self, event: Event, confirmed: bool) -> Command {
        let state = self.replay.snapshot();
        let editor = &mut self.coding;
        if matches!(&event, Event::Paste(_))
            || matches!(&event, Event::Key(k) if k.kind != KeyEventKind::Release)
        {
            editor.size_hint = None;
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
        if let Focus::Review(r) = &mut editor.focus
            && ordinary
            && matches!(key.code, Key::Up | Key::Down | Key::Char('j' | 'k'))
        {
            return r.input(key.code, false, state);
        }
        if !matches!(editor.focus, Focus::Draft) && !(ordinary && press) {
            return Command::Stay;
        }
        match &mut editor.focus {
            Focus::Composer(_) => return Command::Stay,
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
                Key::Char('u') => {
                    self.readings.open = true;
                    return Command::Back;
                }
                Key::Char('y') => self.copy_preview(),
                Key::Char('a') => editor.review(state, Kind::Approve),
                Key::Char('s') => editor.review(state, Kind::Interrupt),
                Key::Char('r') => return Command::Refresh,
                Key::Char(c @ ('m' | '@' | 'h' | 'f')) => return Command::Open(c),
                Key::Char('c') => return Command::Compact,
                Key::Char('d') => {
                    if let Some(drafts) = &mut self.position.drafts
                        && let Some((text, context)) = drafts.saved.pop_front()
                    {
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
                Key::Char('o') if !rpi(state) => {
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
                Key::Char('o') if !rpi(state) => {
                    self.toggle_tools();
                }
                _ => (),
            },
            Focus::Draft => match key.code {
                Key::F(2) if ordinary && press && self.position.expanded => {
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
        let action = if self.composer_open() {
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
        let action = if reviewed { Command::Send } else { action };
        if matches!(action, Command::Stay) {
            return Ok(());
        }
        self.coding.focus = Focus::Draft;
        let state = self.snapshot();
        let intent = match &action {
            Command::Stay | Command::Back | Command::Reviewed => return Ok(()),
            Command::Open(key) => {
                // If opening fails, keep receiving picker keystrokes here.
                // A queued path or Enter must never reach the message editor.
                self.coding.focus = Focus::Composer(composer::Panel::Unavailable);
                return match self.open_composer(*key, wire, token, prompts).await {
                    Ok(()) => Ok(()),
                    Err(e) => self.composer_error(e),
                };
            }
            Command::Copy(code) => {
                // Recheck authorization and binding before exporting any content.
                prompts.check().await?;
                self.refresh(wire, token, true).await?;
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
            Command::Refresh if self.position.uncertain.is_some() => {
                return self.check_unknown(wire, token).await;
            }
            Command::Refresh => {
                self.notice = tr(
                    "Session refreshed. No requests repeated.",
                    "会话已刷新，未重发请求。",
                )
                .into();
                self.refresh(wire, token, true).await?;
                return Ok(());
            }
            Command::Compact | Command::Send if self.position.uncertain.is_some() => {
                self.notice = tr(
                    "Receipt unknown. Ctrl+R to check. Nothing resent.",
                    "回执未知，Ctrl+R 核对。没有重发。",
                )
                .into();
                return Ok(());
            }
            Command::Compact if rpi(state) => {
                self.notice = tr(
                    "RPi does not support /compact. Nothing sent.",
                    "RPi 不支持 /compact。未发送。",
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
            Command::Send if self.draft.trim() == "/compact" => {
                self.notice = tr(
                    "Use Tab /compact to run the command. Nothing sent.",
                    "请使用 Tab /compact 执行原生命令。未发送。",
                )
                .into();
                return Ok(());
            }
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
        };
        let lookup = Lookup {
            session_id: self.id().into(),
            request_id: command_id()?,
        };
        let revision = state.revision;
        let submission = if matches!(action, Command::Send) && self.position.context.active() {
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
        let accepted = match wire.submit_turn(token, &lookup, submission).await {
            Ok(outcome) => outcome,
            Err(Error::PreviewExpired(_)) => {
                self.notice = tr(
                    "Preview expired. No turn started. Tab /manage to check or remove files.",
                    "预览已过期，未发起本轮。Tab /manage 核对或移除文件。",
                )
                .into();
                return self.refresh_after_write(wire, token).await;
            }
            Err(Error::Conflict | Error::RateLimited | Error::Status(400 | 413 | 422)) => {
                self.notice = tr(
                    "Request refused or changed. Review the current session.",
                    "请求被拒绝或已失效。请核对当前会话。",
                )
                .into();
                return self.refresh_after_write(wire, token).await;
            }
            Err(e @ (Error::Denied | Error::Status(404))) => return Err(e),
            Err(error) => {
                // A lost reply is never a reason for a second POST. Read only
                // the original command, with the same session and request ID.
                let observed = match wire.receipt(token, &lookup).await {
                    Ok(Readback::Turn(o))
                        if matches!(&action,Command::Send|Command::Compact if o.operation=="turn.start" && o.revision==revision+1 && o.state!="unknown")
                            || matches!(&action,Command::Interrupt(turn) if o.operation=="turn.interrupt" && o.turn==*turn) =>
                    {
                        o
                    }
                    Ok(Readback::Control(o, _)) if matches!(&action,Command::Respond(Control::Approval{turn,..}) if o.operation=="approval.respond" && o.turn==*turn) => {
                        o
                    }
                    Err(Error::Denied) => return Err(Error::Denied),
                    _ if matches!(action, Command::Send | Command::Compact) => {
                        self.position.uncertain =
                            Some(Box::new(crate::connections::UncertainTurn {
                                request: lookup.request_id,
                                revision,
                                message: matches!(action, Command::Send)
                                    .then(|| (self.draft.clone(), self.position.context.clone())),
                            }));
                        self.notice = tr(
                            "Receipt unknown. Ctrl+R to check. Nothing resent.",
                            "回执未知，Ctrl+R 核对。没有重发。",
                        )
                        .into();
                        return Ok(());
                    }
                    _ => return Err(error),
                };
                if observed.revision != revision + 1 {
                    return Err(Error::Protocol);
                }
                observed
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
            Command::Compact => {
                self.notice = tr(
                    "Service accepted /compact. Check the Codex result.",
                    "服务已受理 /compact 请求。请核对结果。",
                )
                .into()
            }
            _ => {
                self.notice = tr(
                    "Decision received. Check the tool result.",
                    "决定已受理。请核对工具结果。",
                )
                .into()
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

    pub(super) fn room(through: u64, reply: &str) -> Room {
        let state = json!({
            "serverId":"server","sessionId":"session","epoch":"epoch","throughSeq":through,
            "state":"active","revision":1,
            "binding":{"bindingId":"b","profileId":"codex","profileRevision":1,
                       "provider":"codex","model":"model","effort":"low","host":"host","root":"root"},
            "activeTurn":null,"approvals":[],"handoff":null,"openItems":[],
            "recentItems":[{"turnId":"turn","itemId":"answer","kind":"message","role":"assistant","text":reply}],
            "inputs":[],"queue":[],"dispatches":[]
        });
        let stream = Stream {
            server_id: "server",
            session_id: "session",
            epoch: "epoch",
        };
        Room {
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
            next: std::time::Instant::now(),
        }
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
