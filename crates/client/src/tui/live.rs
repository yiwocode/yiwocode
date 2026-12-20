//! Refresh a bounded, authorized projection atomically. Activity lines are
//! descriptive. Only the validated snapshot controls writes and revision.
use super::history::Settings;
use super::{Desk, Error, Frame, Key, Panel, Prompts, Wire, navigation::command_id};
use crate::profiles::{Overrides, Parameters};
use crate::turns::{Intent, Lookup};
use crossterm::event::{Event, KeyModifiers};
use serde_json::Value;
use std::time::{Duration, Instant};
use yiwocode_protocol::events::{
    Replay,
    snapshot::{Attribution, Snapshot},
};

const WINDOW: u64 = 64;

pub(super) struct Room {
    replay: Replay,
    activity: Vec<String>,
    tools: Option<Settings>,
    editing: bool,
    notice: String,
    pending: Option<String>,
    draft: String,
    settings: Overrides,
    preview: Option<Parameters>,
    next: Instant,
}

fn source(origin: Option<&Attribution>) -> String {
    let actor = origin
        .and_then(|o| o.actor.as_ref())
        .map(|a| format!("{}/{}", a.actor_id.as_str(), a.client_kind.as_str()));
    let profile = origin
        .and_then(|o| o.execution.as_ref())
        .map(|e| format!("{}@{}", e.profile_id.as_str(), e.profile_revision));
    format!(
        "{}  {}",
        actor.as_deref().unwrap_or("restricted"),
        profile.as_deref().unwrap_or("restricted")
    )
}

fn activity(state: &Snapshot, page: Value) -> Result<Vec<String>, Error> {
    let after = state.through_seq.saturating_sub(WINDOW);
    let events = page["items"].as_array().ok_or(Error::Protocol)?;
    if page["sessionId"] != state.session_id.as_str()
        || page["serverId"] != state.server_id.as_str()
        || page["epoch"] != state.epoch.as_str()
        || page["throughSeq"] != state.through_seq
        || page["highSeq"]
            .as_u64()
            .is_none_or(|n| n < state.through_seq)
        || events.len() as u64 != state.through_seq - after
    {
        return Err(Error::Protocol);
    }
    let mut rows = vec![];
    for (i, event) in events.iter().enumerate() {
        let seq = after + i as u64 + 1;
        if event["version"] != 1
            || event["kind"] != "event"
            || event["sessionId"] != state.session_id.as_str()
            || event["seq"] != seq
        {
            return Err(Error::Protocol);
        }
        let kind = event["type"].as_str().ok_or(Error::Protocol)?;
        let body = &event["payload"];
        let detail = match kind {
            "tool.started" => body["name"].as_str().ok_or(Error::Protocol)?,
            "tool.delta" => body["text"].as_str().ok_or(Error::Protocol)?,
            "agent.spawned" => body["agentId"].as_str().ok_or(Error::Protocol)?,
            "agent.completed" => body["state"].as_str().ok_or(Error::Protocol)?,
            "turn.completed" | "turn.interrupted" | "turn.failed" | "turn.cancelling"
            | "tool.completed" | "tool.failed" | "dispatch.unknown" => "",
            _ => continue,
        };
        rows.push(format!("#{seq} {kind} {detail}"));
    }
    Ok(rows)
}

impl Room {
    pub(super) fn id(&self) -> &str {
        self.replay.snapshot().session_id.as_str()
    }
    pub(super) fn resume(&mut self, draft: &str) {
        self.draft = draft.to_owned();
    }

    pub(super) async fn open(wire: &Wire, token: &str, id: &str) -> Result<Box<Self>, Error> {
        let replay = wire.snapshot(token, id).await?;
        let state = replay.snapshot();
        let mut room = Box::new(Self {
            activity: Self::recent(wire, token, state).await?,
            replay,
            tools: None,
            editing: false,
            notice: String::new(),
            pending: None,
            draft: String::new(),
            settings: Overrides::default(),
            preview: None,
            next: Instant::now(),
        });
        room.schedule();
        Ok(room)
    }

    async fn recent(wire: &Wire, token: &str, state: &Snapshot) -> Result<Vec<String>, Error> {
        if state.through_seq == 0 {
            return Ok(vec![]);
        }
        let after = state.through_seq.saturating_sub(WINDOW);
        let path = format!(
            "sessions/{}/events?epoch={}&afterSeq={after}&limit={}",
            state.session_id.as_str(),
            state.epoch.as_str(),
            state.through_seq - after
        );
        let raw = wire.request(&path, None, Some(token), 200).await?;
        activity(state, yiwocode_protocol::http::decode(1, &raw)?)
    }

    fn schedule(&mut self) {
        self.next = Instant::now()
            + Duration::from_millis(if self.replay.snapshot().active_turn.is_some() {
                110
            } else {
                600
            });
    }

    async fn refresh(&mut self, wire: &Wire, token: &str, force: bool) -> Result<bool, Error> {
        let previous = self.replay.snapshot();
        let replay = wire.snapshot(token, self.id()).await?;
        let state = replay.snapshot();
        if previous.epoch == state.epoch
            && (state.through_seq < previous.through_seq || state.revision < previous.revision)
        {
            return Err(Error::Conflict);
        }
        // Never route a partially typed member ID to room shortcuts on a
        // background update. Keep the original confirmation revisions.
        if self.tools.is_some()
            && (state.shared
                || state.epoch != previous.epoch
                || state.binding.binding_id != previous.binding.binding_id)
        {
            return Err(Error::Conflict);
        }
        let changed = force
            || previous.shared != state.shared
            || previous.state != state.state
            || previous.epoch != state.epoch
            || previous.through_seq != state.through_seq
            || previous.revision != state.revision;
        if changed {
            let rows = Self::recent(wire, token, state).await?;
            self.activity = rows;
            self.replay = replay;
            if self.read_only() {
                self.editing = false;
                self.preview = None;
                self.settings = Overrides::default();
            }
        }
        self.schedule();
        Ok(changed)
    }

    fn read_only(&self) -> bool {
        let state = self.replay.snapshot();
        state.shared
            || state.state.as_str() == "archived"
            || state.binding.profile_id.as_str() == "rpi-history"
    }

    pub(super) fn render(&self, frame: &mut Frame) -> bool {
        if let Some(tools) = &self.tools {
            return tools.render(frame, self.id());
        }
        let state = self.replay.snapshot();
        frame.title = format!(
            "Session  {}  /  {}  /  Through {}",
            self.id(),
            state.binding.profile_id.as_str(),
            state.through_seq
        );
        let mut footer = vec![];
        if let Some(turn) = &state.active_turn {
            footer.push(format!(
                "{}  {}  {}",
                turn.state.as_str(),
                turn.turn_id.as_str(),
                source(turn.attribution.as_ref())
            ));
        }
        if !self.notice.is_empty() {
            footer.push(self.notice.clone());
        }
        if let Some(p) = &self.preview {
            let scope = if self.settings.changed() {
                "Only this turn"
            } else {
                "Session defaults"
            };
            let impact = if p.restart_required { " (restart)" } else { "" };
            footer.push(format!("{scope}: {} / {}{impact}", p.model, p.reasoning));
        }
        if self.read_only() {
            let label = if state.shared {
                "Shared view"
            } else if state.state.as_str() == "archived" {
                "Archived"
            } else {
                "Imported history"
            };
            footer.push(format!("{label}   Read only"));
            let manage = if state.shared { "" } else { "a settings   " };
            frame.keys = format!(" {manage}r reconnect   Esc home   q disconnect ");
        } else if self.editing {
            let mut lines: Vec<_> = self
                .draft
                .rsplit('\n')
                .take(4)
                .map(|s| format!("> {s}"))
                .collect();
            lines.reverse();
            footer.extend(lines);
            frame.keys = " Enter newline   Ctrl-S send   Esc keep draft ".into();
        } else {
            let extras = if self.configurable() {
                " m model   h reasoning   0 defaults"
            } else {
                ""
            };
            frame.keys = format!(
                " e edit   i interrupt   r reconnect   a settings {extras}   Esc home   q disconnect "
            );
        }
        let available = frame.height.saturating_sub(footer.len());
        // Keep the most recent message lines and their source as a unit.
        // Reserve space for activity without orphaning a message body.
        let mut rows = Vec::new();
        let limit = available - self.activity.len().min(available / 2);
        for item in state.recent_items.iter().chain(&state.open_items).rev() {
            let remaining = limit - rows.len();
            if remaining < 2 {
                break;
            }
            rows.extend(
                item.text
                    .rsplit('\n')
                    .take(remaining - 1)
                    .map(|s| format!("  {s}")),
            );
            let role = item.role.as_ref().map_or("message", |r| r.as_str());
            rows.push(format!(
                "{role}   {}   {}",
                source(item.attribution.as_ref()),
                item.item_id.as_str()
            ));
        }
        let activity = self.activity.len().min(available - rows.len());
        frame.rows.extend(rows.into_iter().rev());
        frame
            .rows
            .extend_from_slice(&self.activity[self.activity.len() - activity..]);
        frame.rows.extend(footer);
        false
    }

    fn insert(&mut self, text: &str) {
        if self.draft.len() + text.len() <= 8192 {
            self.draft.push_str(text);
        } else {
            self.notice = "Draft limit reached".into();
        }
    }

    async fn submit(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let state = self.replay.snapshot();
        let intent = match (&state.active_turn, self.editing) {
            (None, true) if !self.draft.trim().is_empty() => {
                Intent::Send(&self.draft, &self.settings)
            }
            (Some(turn), false) => Intent::Interrupt(turn.turn_id.as_str()),
            _ => return Ok(()),
        };
        let lookup = Lookup {
            session_id: self.id().into(),
            request_id: command_id()?,
        };
        let submission = match lookup.command(state.revision, intent) {
            Err(Error::ScriptUsage) if self.editing => {
                self.notice = "Cannot send this message. Check size and contents.".into();
                return Ok(());
            }
            other => other?,
        };
        prompts.check().await?;
        self.pending = Some(lookup.request_id.clone());
        let outcome = wire.submit_turn(token, &lookup, submission).await?;
        self.pending = None;
        self.notice = format!("{} accepted   {}", outcome.operation, lookup.request_id);
        if self.editing {
            self.draft.clear();
            self.preview = None;
            self.settings = Overrides::default();
            self.editing = false;
        }
        self.refresh(wire, token, true).await?;
        Ok(())
    }

    fn configurable(&self) -> bool {
        let profile = self.replay.snapshot().binding.profile_id.as_str();
        profile == "mock" || profile.starts_with("mock-")
    }

    async fn configure(&mut self, wire: &Wire, token: &str, key: char) -> Result<(), Error> {
        let mut next = std::mem::take(&mut self.settings);
        match key {
            'm' => {
                next.model = match next.model.as_deref() {
                    None => Some("compact".into()),
                    Some("compact") => Some("deterministic".into()),
                    _ => None,
                }
            }
            'h' => {
                next.reasoning = match next.reasoning.as_deref() {
                    None => Some("high".into()),
                    Some("high") => Some("low".into()),
                    _ => None,
                }
            }
            _ => next = Overrides::default(),
        }
        self.preview = Some(wire.preview(token, self.id(), &next).await?);
        self.settings = next;
        Ok(())
    }

    async fn input(
        &mut self,
        wire: &Wire,
        token: &str,
        event: Event,
        confirmed: bool,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let key = match event {
            Event::Key(k) => k,
            Event::Paste(s) if self.editing => {
                self.insert(&s);
                return Ok(());
            }
            _ => return Ok(()),
        };
        if let Some(tools) = &mut self.tools {
            if key.code == Key::Esc && tools.at_list() {
                self.tools = None;
            } else if let Some(change) = tools.input(key.code, confirmed) {
                let revision = tools.revision(&change);
                prompts.check().await?;
                wire.change_session(token, self.id(), &change, revision, &command_id()?)
                    .await?;
                self.refresh(wire, token, true).await?;
                self.tools = None;
                self.notice = format!("{} confirmed", change.name());
            }
            return Ok(());
        }
        if self.editing {
            match key.code {
                Key::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.submit(wire, token, prompts).await?
                }
                Key::Enter => self.insert("\n"),
                Key::Backspace => {
                    self.draft.pop();
                }
                Key::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
                Key::Esc => self.editing = false,
                _ => (),
            }
        } else {
            match key.code {
                Key::Char('a') if !self.replay.snapshot().shared => {
                    let access = wire.members(token, self.id()).await?;
                    self.tools = Some(Settings::new(access, self.replay.snapshot()));
                }
                _ if self.read_only() && key.code != Key::Char('r') => (),
                Key::Char(c @ ('m' | 'h' | '0')) if self.configurable() => {
                    self.configure(wire, token, c).await?
                }
                Key::Char('e') => self.editing = true,
                Key::Char('i') => self.submit(wire, token, prompts).await?,
                Key::Char('r') => {
                    wire.request("auth/target", None, None, 204).await?;
                    wire.request("auth/target", None, Some(token), 204).await?;
                    self.refresh(wire, token, true).await?;
                    self.notice = "Reconnected".into();
                }
                _ => (),
            }
        }
        Ok(())
    }
}

impl Desk {
    pub(super) fn due(&self) -> bool {
        matches!(&self.panel,Panel::Room(room) if Instant::now()>=room.next)
    }

    pub(super) async fn live(
        &mut self,
        event: Option<Event>,
        confirmed: bool,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let Panel::Room(room) = &mut self.panel else {
            return Err(Error::Conflict);
        };
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let result = match event {
            None => room.refresh(&wire, token, false).await,
            Some(Event::Key(k)) if !room.editing && room.tools.is_none() && k.code == Key::Esc => {
                self.panel = Panel::Home;
                return Ok(true);
            }
            Some(e) => room
                .input(&wire, token, e, confirmed, prompts)
                .await
                .map(|_| true),
        };
        session.view("", room.id()).draft.clone_from(&room.draft);
        match result {
            Ok(redraw) => Ok(redraw),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::Interrupted => Err(e.into()),
            Err(error) => {
                self.notice = format!("Reconnect and check history before retrying. {error}");
                if let Some(id) = &room.pending {
                    self.notice = format!("Check request {id} before retrying. {error}");
                }
                self.panel = Panel::Services;
                Ok(true)
            }
        }
    }

    pub(super) fn quitting(&self) -> bool {
        matches!(&self.panel,Panel::Room(room) if !room.editing && !room.tools.as_ref().is_some_and(Settings::typing))
    }
}
