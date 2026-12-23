//! A private, server-bound coding session. Only the editor consumes text.
//! An active turn never changes an editing key into a queue or approval action.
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
    scroll: usize,
    tools: bool,
    cached: Option<(usize, bool)>,
    rows: Vec<String>,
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
    pub(super) fn menu(&self) -> bool {
        matches!(self.focus, Focus::Menu)
    }
    pub(super) fn reviewing(&self) -> bool {
        matches!(self.focus, Focus::Review(_))
    }
    pub(super) fn at_editor(&self) -> bool {
        matches!(self.focus, Focus::Draft) && self.scroll == 0 && !self.tools
    }

    pub(super) fn refresh(&mut self, before: &Snapshot, after: &Snapshot) {
        self.cached = None;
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
                self.insert(&text);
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
                        if !previous.is_empty() {
                            drafts.saved.push_back(previous);
                        }
                    }
                    return Command::Back;
                }
                Key::Char('n') => {
                    self.insert("\n");
                    return Command::Back;
                }
                Key::Char('o') if !rpi(state) => {
                    editor.tools = !editor.tools;
                    editor.scroll = 0;
                    return Command::Back;
                }
                Key::Enter if state.active_turn.is_none() && confirmed => return Command::Send,
                _ => (),
            },
            Focus::Draft if key.modifiers == KeyModifiers::CONTROL && press => match key.code {
                Key::Char('j') => self.insert("\n"),
                Key::Char('s') => return Command::Send,
                Key::Char('r') => return Command::Refresh,
                Key::Char('o') if !rpi(state) => {
                    editor.tools = !editor.tools;
                    editor.scroll = 0;
                }
                _ => (),
            },
            Focus::Draft => match key.code {
                Key::Tab | Key::F(2) if ordinary && press => editor.focus = Focus::Menu,
                Key::PageUp => editor.scroll = editor.scroll.saturating_add(5),
                Key::PageDown => editor.scroll = editor.scroll.saturating_sub(5),
                Key::End => editor.scroll = 0,
                Key::Esc => {
                    editor.scroll = 0;
                    editor.tools = false;
                }
                Key::Enter if ordinary && press => return Command::Send,
                Key::Backspace => {
                    self.draft.pop();
                }
                Key::Char(c)
                    if !c.is_control() && (ordinary || key.modifiers == KeyModifiers::SHIFT) =>
                {
                    self.insert(c.encode_utf8(&mut [0; 4]))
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
                self.notice = tr(
                    "Draft kept. Wait for this turn to finish.",
                    "草稿已保留。请等待本轮结束。",
                )
                .into();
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
                self.coding.scroll = 0;
                self.coding.tools = false;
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
