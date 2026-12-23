//! A private, server-bound coding session. Only the editor consumes text.
//! An active turn never changes an editing key into a queue or approval action.
mod editor;
pub(super) mod history;
mod review;
mod view;

use super::{
    Control, Error, Event, Frame, Intent, Key, KeyModifiers, Lookup, Prompts, Room, Snapshot, Wire,
    command_id, tr,
};
use crate::connections::{SessionDrafts, SubmittedDraft};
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
    Review(Review),
    Stale,
}

#[derive(Default)]
pub(super) struct Editor {
    focus: Focus,
    waiting_to_send: bool,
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
    Interrupt(String),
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
        matches!(self.focus, Focus::Review(_))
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
        self.coding.at_editor()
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

    pub(in crate::tui) fn open_menu(&mut self) {
        self.coding.open_menu();
    }

    fn saved_drafts(&self) -> usize {
        self.position.drafts.as_ref().map_or(0, |d| d.saved.len())
    }

    pub(super) fn check_submission(&mut self) {
        let Some(drafts) = &mut self.position.drafts else {
            return;
        };
        let state = self.replay.snapshot();
        if !enabled(state)
            || !rpi(state)
            || state.epoch.as_str() != drafts.epoch
            || state.binding.binding_id.as_str() != drafts.binding
        {
            self.position.drafts = None;
            return;
        }
        let Some(submitted) = drafts.submitted.take() else {
            return;
        };
        if let Some(active) = &state.active_turn
            && active.turn_id.as_str() == submitted.turn
        {
            if active.state.as_str() == "accepted" {
                drafts.submitted = Some(submitted);
            }
        } else if self.activity.history.refused(&submitted) {
            if self.draft.is_empty() {
                self.draft = submitted.text;
                self.position.caret = None;
            } else {
                drafts.saved.push_front(submitted.text);
            }
            self.notice = tr(
                "RPi did not receive your text. Check the host model and session history.",
                "上一条消息未发送给 RPi。请检查主机上的模型与会话历史。",
            )
            .into();
        }
    }

    fn edit_coding(&mut self, event: Event, confirmed: bool) -> Command {
        let state = self.replay.snapshot();
        let editor = &mut self.coding;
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
            Focus::Review(r) => return r.input(key.code, confirmed, state),
            Focus::Stale => {
                if key.code == Key::Esc {
                    return Command::Back;
                }
            }
            Focus::Menu => match key.code {
                Key::Esc | Key::Tab | Key::F(2) => return Command::Back,
                Key::Char('a') => editor.review(state, Kind::Approve),
                Key::Char('s') => editor.review(state, Kind::Interrupt),
                Key::Char('r') => return Command::Refresh,
                Key::Char('d') if rpi(state) => {
                    if let Some(drafts) = &mut self.position.drafts
                        && let Some(text) = drafts.saved.pop_front()
                    {
                        let previous = std::mem::replace(&mut self.draft, text);
                        self.position.caret = None;
                        if !previous.is_empty() {
                            drafts.saved.push_back(previous);
                        }
                    }
                    return Command::Back;
                }
                Key::Char('n') => {
                    self.insert_coding("\n");
                    return Command::Back;
                }
                Key::Char('o') if !rpi(state) => {
                    self.position.expanded = !self.position.expanded;
                    self.position.tools_reading = None;
                    return Command::Back;
                }
                Key::Enter if state.active_turn.is_none() && confirmed => return Command::Send,
                _ => (),
            },
            Focus::Draft if key.modifiers == KeyModifiers::CONTROL && press => match key.code {
                Key::Char('j') => self.insert_coding("\n"),
                Key::Char('s') => return Command::Send,
                Key::Char('r') => return Command::Refresh,
                Key::Char('o') if !rpi(state) => {
                    self.position.expanded = !self.position.expanded;
                    self.position.tools_reading = None;
                }
                _ => (),
            },
            Focus::Draft => match key.code {
                Key::Tab | Key::F(2) if ordinary && press => editor.open_menu(),
                Key::PageUp | Key::PageDown => {
                    self.scroll_output(key.code, state.through_seq);
                }
                Key::End if self.position.expanded => self.position.tools_reading = None,
                Key::Esc if self.position.expanded => {
                    self.position.tools_reading = None;
                    self.position.expanded = false;
                }
                Key::End if self.position.reading.is_some() => self.position.reading = None,
                Key::Esc => self.position.reading = None,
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
        let action = self.edit_coding(event, confirmed);
        if matches!(action, Command::Stay) {
            return Ok(());
        }
        self.coding.focus = Focus::Draft;
        let state = self.snapshot();
        let intent = match &action {
            Command::Stay | Command::Back => return Ok(()),
            Command::Refresh => {
                self.notice = tr(
                    "Session refreshed. No requests repeated.",
                    "会话已刷新，未重发请求。",
                )
                .into();
                self.refresh(wire, token, true).await?;
                return Ok(());
            }
            Command::Send if state.active_turn.is_some() || state.handoff.is_some() => {
                self.coding.waiting_to_send = true;
                return Ok(());
            }
            Command::Send if self.draft.trim().is_empty() => return Ok(()),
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
        let submission = match lookup.command(revision, intent) {
            Err(Error::ScriptUsage) => {
                self.notice = tr(
                    "Check message contents and size. Nothing sent.",
                    "请检查消息内容和长度。未发送。",
                )
                .into();
                return Ok(());
            }
            other => other?,
        };
        prompts.check().await?;
        self.recovery_notice = Some(ui_format!(
            "Check request {} before retrying.",
            "请先核对请求 {}，再决定是否重试。",
            lookup.request_id
        ));
        let accepted = match wire.submit_turn(token, &lookup, submission).await {
            Ok(outcome) => outcome,
            Err(Error::Conflict | Error::Status(400 | 422)) => {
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
                        if matches!(&action,Command::Send if o.operation=="turn.start")
                            || matches!(&action,Command::Interrupt(turn) if o.operation=="turn.interrupt" && o.turn==*turn) =>
                    {
                        o
                    }
                    Ok(Readback::Control(o, _)) if matches!(&action,Command::Respond(Control::Approval{turn,..}) if o.operation=="approval.respond" && o.turn==*turn) => {
                        o
                    }
                    _ => return Err(error),
                };
                if observed.revision != revision + 1 {
                    return Err(Error::Protocol);
                }
                observed
            }
        };
        self.notice = match action {
            Command::Send => {
                let state = self.replay.snapshot();
                if rpi(state)
                    && matches!(accepted.state, "accepted" | "failed")
                    && accepted.attempt.is_none()
                {
                    let drafts = self.position.drafts.get_or_insert_with(|| {
                        Box::new(SessionDrafts {
                            epoch: state.epoch.as_str().into(),
                            binding: state.binding.binding_id.as_str().into(),
                            submitted: None,
                            saved: Default::default(),
                        })
                    });
                    drafts.submitted = Some(SubmittedDraft {
                        turn: accepted.turn,
                        request: lookup.request_id,
                        text: std::mem::take(&mut self.draft),
                    });
                } else {
                    self.draft.clear();
                }
                self.position.caret = None;
                self.position.reading = None;
                self.position.tools_reading = None;
                self.position.expanded = false;
                String::new()
            }
            // The refreshed lifecycle shows Stopping, Interrupted or the
            // actual terminal outcome. An acknowledgement cannot tell us which.
            Command::Interrupt(_) => String::new(),
            _ => tr(
                "Decision received. Check the tool result.",
                "决定已受理。请核对工具结果。",
            )
            .into(),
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

    fn room(through: u64, reply: &str) -> Room {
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

    fn render(room: &mut Room, width: usize, height: usize) -> Frame {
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
        prior.position.scope = Some(("other".into(), "b".into()));
        changed.resume(&prior.draft, prior.position);
        assert!(changed.draft.is_empty() && changed.position.reading.is_none());
    }
}
