//! Keyboard navigation above the live editor. No picker action dispatches a turn.
use super::{
    Desk, Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Panel, Prompts, Wire,
    live::Room,
    navigation,
    palette::{Action, Palette},
    review,
    switcher::{Choice, Switcher},
    tr,
};
use crate::tui::event;
use crossterm::event::KeyEvent;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub(super) enum Overlay {
    Actions(Palette),
    Sessions(Box<Switcher>),
}

impl Desk {
    pub(super) fn overlay(&self, event: &Event) -> Option<Overlay> {
        let Event::Key(key) = event else { return None };
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let editor = match &self.panel {
            Panel::Room(room) if room.coding() && room.editor_active() => Some(room),
            Panel::Home => None,
            Panel::Room(room) if room.can_switch() => None,
            _ => return None,
        };
        match (key.code, key.modifiers) {
            (Key::F(2), KeyModifiers::NONE) if editor.is_some_and(|r| r.tools_expanded()) => None,
            (Key::Char('p'), KeyModifiers::CONTROL) | (Key::F(2), KeyModifiers::NONE)
                if !matches!(self.panel, Panel::Home) || key.code == Key::Char('p') =>
            {
                Some(Overlay::Sessions(Box::default()))
            }
            (Key::Tab, KeyModifiers::NONE) if editor.is_some_and(|r| !r.completes_on_tab()) => {
                Some(Overlay::Actions(Palette::for_turn(
                    editor.is_some_and(|r| r.menu_flags().active),
                )))
            }
            _ => None,
        }
    }

    fn render_overlay(&mut self, overlay: &mut Overlay) -> Result<(), Error> {
        let mut frame = Frame::new()?;
        if let Overlay::Actions(menu) = overlay
            && menu.full_screen()
            && let Panel::Room(room) = &self.panel
        {
            frame.title = tr("Find actions and shortcuts", "查找操作与快捷键").into();
            menu.render(&mut frame, room.menu_flags());
            return Ok(frame.draw_setup()?);
        }
        let height = frame.height;
        let mut footer = Vec::new();
        let mut earlier = Vec::new();
        if let Panel::Room(room) = &mut self.panel
            && room.coding()
        {
            room.render(&mut frame);
            if let Overlay::Sessions(list) = overlay {
                let phase = room
                    .snapshot()
                    .active_turn
                    .as_ref()
                    .map(|turn| turn.state.as_str());
                list.sync_current(phase, room.caught_up());
            }
            let start = room.editor_start().min(frame.rows.len());
            if start >= 6 {
                footer = frame.rows.split_off(start);
                frame.height = start;
                for row in &mut footer {
                    if row.starts_with("> ") {
                        row.replace_range(..2, "  ");
                    }
                }
            }
            earlier = std::mem::take(&mut frame.rows);
        } else {
            frame.title = tr("Sessions", "会话").into();
        }
        match overlay {
            Overlay::Actions(menu) => {
                let Panel::Room(room) = &self.panel else {
                    return Err(Error::Conflict);
                };
                menu.render(&mut frame, room.menu_flags());
                earlier = room.action_history(frame.height.saturating_sub(frame.rows.len()));
            }
            Overlay::Sessions(list) => list.render(&mut frame),
        }
        frame.rows.truncate(frame.height);
        let space = frame.height.saturating_sub(frame.rows.len());
        earlier.resize(space, String::new());
        frame.rows.splice(0..0, earlier);
        let end = frame.height;
        frame.rows.extend(footer);
        frame.height = height;
        frame.draw_focused(space..end)?;
        Ok(())
    }

    async fn refresh_picker(
        &mut self,
        list: &mut Switcher,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let (current, require_editable) = if let Panel::Room(room) = &mut self.panel {
            room.save(&mut session);
            (room.id(), room.coding())
        } else {
            ("", false)
        };
        let token = Zeroizing::new(session.token().ok_or(Error::Denied)?.to_owned());
        let result = list
            .refresh(
                &wire,
                &token,
                prompts,
                &mut session,
                current,
                require_editable,
            )
            .await;
        // Once a catalog invalidates the current editor it cannot save the
        // draft again, even if access is restored before the next snapshot.
        if matches!(result, Err(Error::Missing)) {
            self.panel = Panel::Home;
            self.notice = tr(
                "Session access changed. Choose another session.",
                "会话权限已变更，请选择其他会话。",
            )
            .into();
            return Err(Error::Missing);
        }
        result
    }

    pub(super) async fn switch_to(&mut self, sid: &str) -> Result<(), Error> {
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let mut next = match Room::open(&wire, token, sid).await {
            Ok(room) => room,
            Err(error) => {
                if matches!(
                    error,
                    Error::Denied | Error::Missing | Error::Status(403 | 404)
                ) {
                    session.forget_session(sid);
                }
                return Err(error);
            }
        };
        let position = session.position(sid).clone();
        next.resume(&session.view("", sid).draft, position);
        next.save(&mut session);
        self.panel = Panel::Room(next);
        Ok(())
    }

    async fn new_session(&mut self, prompts: &mut Prompts) -> Result<(), Error> {
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let back = if let Panel::Room(room) = &mut self.panel {
            room.save(&mut session);
            Some(room.id().to_owned())
        } else {
            None
        };
        self.panel = wire
            .open_panel(
                navigation::Action::Projects,
                session.token().ok_or(Error::Denied)?,
                prompts,
            )
            .await?;
        self.return_to = back;
        Ok(())
    }

    pub(super) async fn workbench(
        &mut self,
        mut overlay: Overlay,
        screen: &super::Screen,
        preferences: &mut crate::presentation::Preferences,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        // Never move a highlighted action under the user as the turn changes.
        let mut original = match &self.panel {
            Panel::Room(room) => Some(room.action_target()),
            _ => None,
        };
        let mut next = Instant::now();
        loop {
            if let Overlay::Actions(menu) = &mut overlay
                && let Panel::Room(room) = &self.panel
                && original.as_ref() != Some(&room.action_target())
            {
                menu.invalidate();
            }
            if let Overlay::Sessions(list) = &mut overlay
                && Instant::now() >= next
            {
                if let Err(error) = self.refresh_picker(list, prompts).await {
                    if let Panel::Room(room) = &mut self.panel
                        && room.lose_connection(&error)
                    {
                        return Ok(false);
                    }
                    return Err(error);
                }
                next = Instant::now() + Duration::from_secs(2);
            }
            self.render_overlay(&mut overlay)?;
            loop {
                prompts.check().await?;
                if let Overlay::Actions(menu) = &mut overlay
                    && let Panel::Room(room) = &mut self.panel
                    && let Some((_, flags)) = &original
                    && original.as_ref() == Some(&room.action_target())
                    && room.poll_capabilities()
                {
                    menu.discovered(*flags, room.menu_flags());
                    original = Some(room.action_target());
                    break;
                }
                if self.due() && self.live(None, false, prompts).await? {
                    // Close the picker before a menu action can become text.
                    let actions = matches!(overlay, Overlay::Actions(_));
                    if !matches!(&self.panel, Panel::Room(room) if !room.offline && (!actions || room.coding()))
                    {
                        return Ok(false);
                    }
                    break;
                }
                if matches!(overlay, Overlay::Sessions(_)) && Instant::now() >= next {
                    break;
                }
                if !event::poll(Duration::ZERO)? {
                    tokio::time::sleep(Duration::from_millis(24)).await;
                    continue;
                }
                let event = event::read()?;
                if let Event::Key(k) = &event
                    && k.kind == KeyEventKind::Press
                {
                    if k.modifiers == KeyModifiers::CONTROL && k.code == Key::Char('c') {
                        return Ok(true);
                    }
                    if k.code == Key::Esc {
                        return Ok(false);
                    }
                }
                match &mut overlay {
                    Overlay::Sessions(list) => match list.input(&event) {
                        Choice::Stay => (),
                        Choice::Cancel => return Ok(false),
                        Choice::New => {
                            self.new_session(prompts).await?;
                            return Ok(false);
                        }
                        Choice::Open(sid) => {
                            self.switch_to(&sid).await?;
                            return Ok(false);
                        }
                    },
                    Overlay::Actions(menu) => {
                        let Panel::Room(room) = &mut self.panel else {
                            return Err(Error::Conflict);
                        };
                        match menu.input(&event, room.menu_flags()) {
                            None | Some(Action::Help | Action::Delivery | Action::All) => (),
                            Some(Action::Choose(mode)) => {
                                room.choose_delivery(mode);
                                let wire = Wire::new(self.target()?);
                                let Panel::Room(room) = &mut self.panel else {
                                    return Err(Error::Conflict);
                                };
                                room.save(&mut self.book.session(&wire.server, &wire.user)?);
                                return Ok(false);
                            }
                            Some(management @ (Action::Profiles | Action::Members)) => {
                                let wire = Wire::new(self.target()?);
                                let mut session = self.book.session(&wire.server, &wire.user)?;
                                let Panel::Room(room) = &mut self.panel else {
                                    return Err(Error::Conflict);
                                };
                                room.save(&mut session);
                                let token = session.token().ok_or(Error::Denied)?;
                                let summary = wire.session_summary(token, room.id()).await?;
                                let project =
                                    crate::projects::for_session(&wire, token, prompts, &summary)
                                        .await?;
                                if management == Action::Members {
                                    let quit = self
                                        .administer(
                                            crate::administration::Directory::Members(project.id),
                                            screen,
                                            prompts,
                                        )
                                        .await?;
                                    if !quit && matches!(self.panel, Panel::Room(_)) {
                                        self.live(None, false, prompts).await?;
                                    }
                                    return Ok(quit);
                                }
                                if !summary.editable() {
                                    return Err(Error::Denied);
                                }
                                let agent = summary
                                    .profile_id
                                    .as_deref()
                                    .and_then(super::Agent::for_profile)
                                    .ok_or(Error::Conflict)?;
                                let workspace = wire
                                    .workspace(token, &project, &summary.workspace_id)
                                    .await?;
                                let mut form = super::setup::Setup::open(
                                    &wire, token, project, workspace, agent,
                                )
                                .await?;
                                form.choosing = true;
                                self.return_to = Some(room.id().to_owned());
                                self.panel = Panel::Setup(Box::new(form));
                                return Ok(false);
                            }
                            Some(
                                management @ (Action::Preferences
                                | Action::Policy
                                | Action::Devices
                                | Action::Audit),
                            ) => {
                                use crate::administration::Directory;
                                let quit = match management {
                                    Action::Preferences => {
                                        self.preferences(preferences, prompts).await?
                                    }
                                    Action::Policy => self.policy(screen, prompts).await?,
                                    Action::Devices => {
                                        self.administer(
                                            Directory::Devices("self".into()),
                                            screen,
                                            prompts,
                                        )
                                        .await?
                                    }
                                    _ => self.administer(Directory::Audit, screen, prompts).await?,
                                };
                                if !quit && matches!(self.panel, Panel::Room(_)) {
                                    self.live(None, false, prompts).await?;
                                }
                                return Ok(quit);
                            }
                            Some(Action::Inbox) => {
                                let quit = self.inbox(prompts).await?;
                                if !quit {
                                    self.live(None, false, prompts).await?;
                                }
                                return Ok(quit);
                            }
                            Some(Action::Switch) => {
                                overlay = Overlay::Sessions(Box::default());
                            }
                            Some(Action::Worktrees) => match self.worktrees(prompts).await {
                                Err(Error::Conflict | Error::Missing | Error::Status(404))
                                    if matches!(self.panel, Panel::Room(_)) =>
                                {
                                    self.live(None, false, prompts).await?;
                                    if let Panel::Room(room) = &mut self.panel {
                                        room.worktree_changed();
                                    }
                                    return Ok(false);
                                }
                                outcome => return outcome,
                            },
                            Some(Action::New) => {
                                self.new_session(prompts).await?;
                                return Ok(false);
                            }
                            Some(op @ (Action::Files | Action::Diff)) => {
                                let scope = review::Scope::Session(room.id().to_owned());
                                let quit = self
                                    .review_workspace(scope, op == Action::Diff, prompts)
                                    .await?;
                                if !quit {
                                    self.live(None, false, prompts).await?;
                                }
                                return Ok(quit);
                            }
                            Some(Action::Editor(c)) => {
                                if c != '/' {
                                    room.open_menu();
                                }
                                let key = KeyEvent::new(Key::Char(c), KeyModifiers::NONE);
                                self.live(Some(Event::Key(key)), false, prompts).await?;
                                return Ok(false);
                            }
                        }
                    }
                }
                break;
            }
        }
    }
}
