//! Keyboard-only workbench. The active view exists only after verification.
mod actions;
mod git;
mod handoff;
mod history;
mod inbox;
mod inputs;
mod live;
mod navigation;
mod readings;
mod review;
mod screen;
mod settings;

use crate::{Connections, Error, Target, directory::Directory, prompt::Prompts, wire::Wire};
use crossterm::event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers};
use screen::{Frame, Screen};
use std::{
    io::{self, IsTerminal},
    time::Duration,
};

enum Panel {
    Services,
    Confirm,
    Home,
    Menu(navigation::Menu),
    Import(history::Import),
    Create(navigation::Choice),
    Edit(navigation::Change),
    Room(Box<live::Room>),
    Draft(String),
    Attachment(String),
}

struct Desk {
    book: Connections,
    index: usize,
    panel: Panel,
    notice: String,
}

pub(super) fn run() -> Result<(), Error> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(Error::TerminalUsage);
    }
    let book = Directory::open()?.read()?;
    let index = book
        .targets()
        .iter()
        .position(|t| Some(t.name()) == book.selected().map(Target::name))
        .unwrap_or_default();
    let mut desk = Desk {
        book,
        index,
        panel: Panel::Services,
        notice: String::new(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut prompts = Prompts::open()?;
            let mut screen = Screen::open()?;
            let outcome = desk.drive(&screen, &mut prompts).await;
            finish(outcome, screen.restore())
        })
}

impl Desk {
    fn target(&self) -> Result<&Target, Error> {
        self.book.targets().get(self.index).ok_or(Error::Conflict)
    }

    fn view(&mut self) -> Result<&mut crate::View, Error> {
        let wire = Wire::new(self.target()?);
        self.book.view(&wire.server, &wire.user, "", "")
    }

    async fn connect(&mut self, prompts: &mut Prompts) -> Result<(), Error> {
        let target = self.target()?;
        let wire = Wire::new(target);
        let name = target.name().to_owned();
        self.book.select(&name, &target.identity())?;
        let mut session = self.book.session(&wire.server, &wire.user)?;
        if let Some(token) = session.token() {
            wire.request("auth/target", None, None, 204).await?;
            match wire.request("auth/target", None, Some(token), 204).await {
                Err(Error::Denied) => session.clear(),
                other => return other.map(|_| ()),
            }
        }
        wire.login(&mut self.book, prompts).await
    }

    fn render(&mut self, summary: &str) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        let mut confirm = false;
        match &self.panel {
            Panel::Services => {
                frame.title = "Connections".into();
                frame.rows.push(self.notice.clone());
                let offset = (self.index + 2).saturating_sub(frame.height);
                for (i, t) in self.book.targets().iter().enumerate().skip(offset) {
                    let marker = if i == self.index { ">" } else { " " };
                    frame.rows.push(format!(
                        "{marker} {}   {} @ {}",
                        t.name(),
                        t.account(),
                        t.address()
                    ));
                }
                if self.book.targets().is_empty() {
                    frame
                        .rows
                        .push("Register a service with yiwo connection add".into());
                }
                frame.keys = " j/k move   Enter choose   q quit ".into();
            }
            Panel::Confirm => {
                frame.title = "Verify service and account".into();
                let target = self.target()?;
                for line in [target.name(), &target.identity()] {
                    for chunk in line.as_bytes().chunks(frame.width.max(1)) {
                        frame.rows.push(String::from_utf8_lossy(chunk).into_owned());
                    }
                }
                confirm = frame.rows.len() <= frame.height && frame.width >= 20;
                frame.keys = if confirm {
                    " y confirm   Esc back "
                } else {
                    " Enlarge terminal "
                }
                .into();
            }
            Panel::Import(_)
            | Panel::Menu(_)
            | Panel::Edit(_)
            | Panel::Create(_)
            | Panel::Room(_) => confirm = self.navigation(&mut frame),
            Panel::Home => {
                let target = self.target()?;
                frame.title = format!("{}   /   Online", target.name());
                frame.rows.push(target.identity());
                let view = self.view()?;
                frame.rows.push(format!("Draft     {}", view.draft));
                frame
                    .rows
                    .push(format!("Selected  {}", view.attachments.join(", ")));
                frame.rows.push(summary.into());
                frame.keys =
                    " p projects   l sessions   d draft   a attachment   o settings   n notifications   s switch   q disconnect "
                        .into();
            }
            Panel::Draft(text) | Panel::Attachment(text) => {
                frame.title = if matches!(self.panel, Panel::Draft(_)) {
                    "Draft"
                } else {
                    "Local selection only"
                }
                .into();
                frame.rows.push(format!("> {text}"));
                frame.keys = " Enter save   Esc discard ".into();
            }
        }
        frame.draw()?;
        // A key queued during preview generation or page navigation cannot
        // authorize this transfer. Keep processing other keys normally.
        if confirm && matches!(&self.panel,Panel::Room(room) if room.reviewing_transfer()) {
            confirm = !event::poll(Duration::ZERO)?;
        }
        Ok(confirm)
    }

    async fn drive(&mut self, screen: &Screen, prompts: &mut Prompts) -> Result<(), Error> {
        let mut summary = String::new();
        let mut next = std::time::Instant::now();
        'drive: loop {
            if matches!(self.panel, Panel::Home) {
                if summary.is_empty() || std::time::Instant::now() >= next {
                    summary = match tokio::time::timeout(Duration::from_millis(600), self.summary())
                        .await
                    {
                        Ok(Ok(line)) => line,
                        Ok(Err(Error::Denied)) => {
                            self.panel = Panel::Services;
                            self.notice = "Check your login.".into();
                            continue;
                        }
                        _ => "Notifications unavailable".into(),
                    };
                    next = std::time::Instant::now() + Duration::from_secs(6);
                }
            } else {
                summary.clear();
            }
            let confirm = self.render(&summary)?;
            prompts.check().await?;
            loop {
                if matches!(self.panel, Panel::Home) && std::time::Instant::now() >= next {
                    continue 'drive;
                }
                if self.due() && self.live(None, false, prompts).await? {
                    continue 'drive;
                }
                if event::poll(Duration::ZERO)? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(24)).await;
                prompts.check().await?;
            }
            let event = event::read()?;
            if let Event::Key(k) = &event {
                if k.kind == KeyEventKind::Release {
                    continue;
                }
                if k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL)
                    || self.quitting() && k.code == Key::Char('q')
                {
                    return Ok(());
                }
            }
            if matches!(self.panel, Panel::Home)
                && matches!(&event,Event::Key(k) if k.code==Key::Char('n') && k.modifiers.is_empty())
            {
                summary.clear();
                match self.inbox(prompts).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => (),
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(error) => {
                        self.panel = Panel::Services;
                        self.notice = format!("Notifications unavailable. {error}");
                    }
                }
                continue;
            }
            if matches!(self.panel, Panel::Home)
                && matches!(&event,Event::Key(k) if k.code==Key::Char('o') && k.modifiers.is_empty())
            {
                match self.policy(screen, prompts).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => (),
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(error) => {
                        self.panel = Panel::Services;
                        self.notice = format!("Settings unavailable. {error}");
                    }
                }
                continue;
            }
            if matches!(&event,Event::Key(k) if k.code==Key::Char('g') && k.modifiers.is_empty())
                && let Panel::Menu(menu) = &self.panel
                && let Some((project_id, workspace_id)) = menu.review_target()
            {
                match self
                    .git_controls(
                        crate::git::Target {
                            project_id,
                            workspace_id,
                        },
                        prompts,
                    )
                    .await
                {
                    Ok(true) => return Ok(()),
                    Ok(false) => (),
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(e) => {
                        self.notice = format!(
                            "Git unavailable. Verify access and repository state before retrying. {e}"
                        );
                        self.panel = Panel::Services;
                    }
                }
                continue;
            }
            if matches!(&event,Event::Key(k) if k.code==Key::Char('v') && k.modifiers.is_empty())
                && let Some(scope) = self.review_scope()
            {
                match self.review_files(scope, prompts).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => {
                        if matches!(self.panel, Panel::Room(_)) {
                            self.live(None, false, prompts).await?;
                        }
                    }
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(e) => {
                        self.notice =
                            format!("File review unavailable. Reconnect to verify access. {e}");
                        self.panel = Panel::Services;
                    }
                }
                continue;
            }
            if matches!(self.panel, Panel::Room(_)) {
                self.live(Some(event), confirm, prompts).await?;
                continue;
            }
            let key = match event {
                Event::Key(k) => k.code,
                Event::Paste(s) => {
                    if let Panel::Draft(text) | Panel::Attachment(text) = &mut self.panel
                        && text.len() + s.len() <= 8192
                    {
                        text.push_str(&s);
                    }
                    continue;
                }
                _ => continue,
            };
            match (&mut self.panel, key) {
                (Panel::Draft(text) | Panel::Attachment(text), Key::Char(c))
                    if text.len() + c.len_utf8() <= 8192 =>
                {
                    text.push(c)
                }
                (Panel::Draft(text) | Panel::Attachment(text), Key::Backspace) => {
                    text.pop();
                }
                (Panel::Draft(text), Key::Enter) => {
                    let value = std::mem::take(text);
                    self.view()?.draft = value;
                    self.panel = Panel::Home;
                }
                (Panel::Attachment(text), Key::Enter) => {
                    let value = std::mem::take(text);
                    self.view()?.attachments =
                        (!value.is_empty()).then_some(value).into_iter().collect();
                    self.panel = Panel::Home;
                }
                (Panel::Draft(_) | Panel::Attachment(_), Key::Esc) => self.panel = Panel::Home,
                (Panel::Draft(_) | Panel::Attachment(_), _) => (),
                (_, Key::Char('q')) => return Ok(()),
                (Panel::Services, Key::Char('j') | Key::Down)
                    if self.index + 1 < self.book.targets().len() =>
                {
                    self.index += 1
                }
                (Panel::Services, Key::Char('k') | Key::Up) => {
                    self.index = self.index.saturating_sub(1)
                }
                (Panel::Services, Key::Enter) if !self.book.targets().is_empty() => {
                    self.panel = Panel::Confirm
                }
                (Panel::Confirm, Key::Char('y')) if confirm => {
                    screen.prompt()?;
                    self.panel = Panel::Services;
                    match self.connect(prompts).await {
                        Ok(()) => self.panel = Panel::Home,
                        Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                            return Err(e.into());
                        }
                        Err(e) => self.notice = format!("Cannot connect. {e}"),
                    }
                    prompts.check().await?;
                }
                (Panel::Confirm, Key::Esc) | (Panel::Home, Key::Char('s')) => {
                    self.panel = Panel::Services;
                    self.notice.clear();
                }
                (Panel::Import(_) | Panel::Menu(_) | Panel::Edit(_) | Panel::Create(_), _)
                | (Panel::Home, Key::Char('p' | 'l')) => {
                    if let Err(error) = self.navigate(key, confirm, prompts).await {
                        if matches!(&error,Error::Io(e) if e.kind()==io::ErrorKind::Interrupted) {
                            return Err(error);
                        }
                        self.panel = Panel::Services;
                        self.notice =
                            format!("Check sessions and profiles before retrying. {error}");
                    }
                }
                (Panel::Home, Key::Char('d')) => {
                    self.panel = Panel::Draft(self.view()?.draft.clone())
                }
                (Panel::Home, Key::Char('a')) => self.panel = Panel::Attachment(String::new()),
                _ => (),
            }
        }
    }
}

fn finish(outcome: Result<(), Error>, cleanup: Result<(), Error>) -> Result<(), Error> {
    if let Err(error) = cleanup {
        return match outcome {
            Err(primary) => Err(Error::TerminalCleanup(Box::new(primary), Box::new(error))),
            Ok(()) => Err(error),
        };
    }
    match outcome {
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
        other => other,
    }
}

#[test]
fn terminal_combined_failures() {
    use std::error::Error as _;
    for kind in [io::ErrorKind::Interrupted, io::ErrorKind::BrokenPipe] {
        let primary = io::Error::new(kind, "private");
        let error = finish(
            Err(primary.into()),
            Err(Error::Io(io::Error::other("private"))),
        )
        .unwrap_err();
        assert!(error.to_string().contains("terminal restore failed"));
        assert!(!format!("{error:?}").contains("private"));
        assert_eq!(
            error.source().unwrap().to_string(),
            "client I/O unavailable"
        );
    }
}
