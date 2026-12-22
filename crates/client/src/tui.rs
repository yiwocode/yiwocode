//! Keyboard-only workbench. The active view exists only after verification.
mod actions;
mod administration;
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

use crate::presentation;
use crate::presentation::text as tr;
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

pub(super) fn run(choice: Option<(&str, &str)>) -> Result<(), Error> {
    launch(choice, false, None)
}

pub(super) fn launch(
    choice: Option<(&str, &str)>,
    confirmed: bool,
    password: Option<zeroize::Zeroizing<String>>,
) -> Result<(), Error> {
    at(choice, confirmed, password, None)
}

pub(super) enum Resource<'a> {
    Project(&'a str),
    Session(&'a str),
}

pub(super) fn open(server: Option<&str>, resource: Resource<'_>) -> Result<(), Error> {
    let book = Directory::open()?.read()?;
    let target = book.selected().ok_or(Error::NoSelection)?;
    if server.is_some_and(|name| name != target.name()) {
        return Err(Error::Conflict);
    }
    at(
        Some((target.name(), &target.identity())),
        true,
        None,
        Some(resource),
    )
}

fn at(
    choice: Option<(&str, &str)>,
    confirmed: bool,
    password: Option<zeroize::Zeroizing<String>>,
    resource: Option<Resource<'_>>,
) -> Result<(), Error> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(Error::TerminalUsage);
    }
    let mut book = Directory::open()?.read()?;
    if let Some((name, identity)) = choice {
        book.select(name, identity)?;
    }
    let index = book
        .targets()
        .iter()
        .position(|t| Some(t.name()) == book.selected().map(Target::name))
        .unwrap_or_default();
    let mut desk = Desk {
        book,
        index,
        panel: if choice.is_some() {
            Panel::Confirm
        } else {
            Panel::Services
        },
        notice: String::new(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut prompts = Prompts::open()?;
            if confirmed {
                let mut wire = Wire::new(desk.target()?);
                wire.login_with(&mut desk.book, &mut prompts, password)
                    .await?;
                desk.panel = if let Some(resource) = resource {
                    let session = desk.book.session(&wire.server, &wire.user)?;
                    wire.open_named(
                        resource,
                        session.token().ok_or(Error::Denied)?,
                        &mut prompts,
                    )
                    .await?
                } else {
                    Panel::Home
                };
            } else if choice.is_some() {
                let mut wire = Wire::new(desk.target()?);
                match wire.restore(&mut desk.book).await {
                    Ok(true) => desk.panel = Panel::Home,
                    Ok(false) => (),
                    Err(error) => {
                        desk.notice = error.localized();
                        desk.panel = Panel::Services;
                    }
                }
            }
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
        let mut wire = Wire::new(target);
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
        wire.login(&mut self.book, prompts).await?;
        if wire.managed {
            let directory = Directory::open()?;
            let mut latest = directory.read()?;
            if latest.selected().is_none() {
                latest.select(&name, &self.target()?.identity())?;
                directory.write(&latest)?;
            }
        }
        Ok(())
    }

    fn render(&mut self, summary: &str) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        let mut confirm = false;
        match &self.panel {
            Panel::Services => {
                frame.title = tr("Connections", "连接").into();
                frame.rows.push(self.notice.clone());
                let offset = (self.index + 2).saturating_sub(frame.height);
                for (i, t) in self.book.targets().iter().enumerate().skip(offset) {
                    let marker = if i == self.index { ">" } else { " " };
                    frame.rows.push(format!(
                        "{marker} {}   {} @ {}",
                        t.name(),
                        t.account(),
                        t.endpoint()
                    ));
                }
                if self.book.targets().is_empty() {
                    frame.rows.push(
                        tr(
                            "Register a service with yiwo connection add",
                            "用 yiwo connection add 登记服务",
                        )
                        .into(),
                    );
                }
                frame.keys = tr(
                    " j/k move   Enter choose   q quit ",
                    " j/k 移动   Enter 选择   q 退出 ",
                )
                .into();
            }
            Panel::Confirm => {
                frame.title = tr("Verify service and account", "核对服务与账号").into();
                let target = self.target()?;
                for line in [target.name(), &target.identity()] {
                    for chunk in line.as_bytes().chunks(frame.width.max(1)) {
                        frame.rows.push(String::from_utf8_lossy(chunk).into_owned());
                    }
                }
                confirm = frame.rows.len() <= frame.height && frame.width >= 20;
                frame.keys = if confirm {
                    tr(" y confirm   Esc back ", " y 确认   Esc 返回 ")
                } else {
                    tr(" Enlarge terminal ", " 请放大终端 ")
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
                frame.title = ui_format!("{}   /   Online", "{}   /   在线", target.name());
                let managed = target.managed();
                frame.rows.push(target.identity());
                let view = self.view()?;
                frame
                    .rows
                    .push(ui_format!("Draft     {}", "草稿     {}", view.draft));
                frame.rows.push(ui_format!(
                    "Selected  {}",
                    "已选     {}",
                    view.attachments.join(", ")
                ));
                frame.rows.push(summary.into());
                frame.rows.push(presentation::current().labels());
                frame.rows.push(
                    if managed {
                        tr(
                            "u accounts   b my devices   i audit   m MFA   X sign out CLI + TUI",
                            "u 账号   b 我的设备   i 审计   m 双因素验证   X 退出共享登录",
                        )
                    } else {
                        tr(
                            "u accounts   b my devices   i audit   m MFA   X end temporary login",
                            "u 账号   b 我的设备   i 审计   m 双因素验证   X 退出临时登录",
                        )
                    }
                    .into(),
                );
                frame.keys =
                    tr(" p projects   l sessions   d draft   a attachment   o settings   n notifications   s switch   q disconnect ", " p 项目   l 会话   d 草稿   a 附件   o 设置   n 通知   s 切换   q 断开 ")
                        .into();
            }
            Panel::Draft(text) | Panel::Attachment(text) => {
                frame.title = if matches!(self.panel, Panel::Draft(_)) {
                    tr("Draft", "草稿")
                } else {
                    tr("Local selection only", "仅在本机选择")
                }
                .into();
                frame.rows.push(format!("> {text}"));
                frame.keys = tr(" Enter save   Esc discard ", " Enter 保存   Esc 放弃 ").into();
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
        // Target order is immutable for the lifetime of this workbench.
        let scope = presentation::Scope::enter();
        let defaults = presentation::current();
        let mut choices = vec![defaults; self.book.targets().len()];
        let mut summary = String::new();
        let mut next = std::time::Instant::now();
        'drive: loop {
            let active = if matches!(self.panel, Panel::Services | Panel::Confirm) {
                defaults
            } else {
                choices.get(self.index).copied().ok_or(Error::Conflict)?
            };
            scope.apply(active);
            if matches!(self.panel, Panel::Home) {
                if summary.is_empty() || std::time::Instant::now() >= next {
                    summary = match self.summary().await {
                        Ok(line) => line,
                        Err(Error::Denied) => {
                            self.panel = Panel::Services;
                            self.notice = tr("Check your login.", "请检查登录状态。").into();
                            continue;
                        }
                        _ => tr("Notifications unavailable", "通知暂不可用").into(),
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
                if matches!(self.panel, Panel::Home)
                    && let Key::F(key @ 2..=4) = k.code
                    && k.kind == KeyEventKind::Press
                    && k.modifiers.is_empty()
                {
                    choices
                        .get_mut(self.index)
                        .ok_or(Error::Conflict)?
                        .cycle(key);
                    summary.clear();
                    continue;
                }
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
                && matches!(&event,Event::Key(k) if k.kind==KeyEventKind::Press && k.code==Key::Char('m') && k.modifiers.is_empty())
            {
                let wire = Wire::new(self.target()?);
                let mut session = self.book.session(&wire.server, &wire.user)?;
                let token = session.token().ok_or(Error::Denied)?;
                screen.prompt()?;
                match crate::auth::manage_factor("manage", &wire, token, prompts).await {
                    Ok(false) => (),
                    Ok(true) => {
                        session.clear();
                        self.panel = Panel::Services;
                        prompts
                            .ask(tr(
                                "Press Enter after saving any codes. ",
                                "保存恢复码后按回车。",
                            ))
                            .await?;
                    }
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(error) => {
                        prompts
                            .ask(tr(
                                "Check MFA status before retrying. Press Enter. ",
                                "重试前请检查双因素验证状态。按回车继续。",
                            ))
                            .await?;
                        self.notice = error.localized();
                        self.panel = Panel::Services;
                    }
                }
                continue;
            }
            if let Event::Key(k) = &event
                && k.kind == KeyEventKind::Press
                && k.modifiers.is_empty()
                && let Some(query) = self.admin_scope(k.code)
            {
                summary.clear();
                self.panel = Panel::Home;
                match self.administer(query, screen, prompts).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => (),
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(error) => {
                        self.panel = Panel::Services;
                        self.notice = ui_format!(
                            "Administration unavailable. {}",
                            "管理暂不可用。{}",
                            error.localized()
                        );
                    }
                }
                continue;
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
                        self.notice = ui_format!(
                            "Notifications unavailable. {}",
                            "通知暂不可用。{}",
                            error.localized()
                        );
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
                        self.notice = ui_format!(
                            "Settings unavailable. {}",
                            "设置暂不可用。{}",
                            error.localized()
                        );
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
                        self.notice = ui_format!(
                            "Git unavailable. Verify access and repository state before retrying. {}",
                            "Git 暂不可用。请核对访问权限和仓库状态后再试。{}",
                            e.localized()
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
                        self.notice = ui_format!(
                            "File review unavailable. Reconnect to verify access. {}",
                            "文件审阅暂不可用。请重连核对访问权限。{}",
                            e.localized()
                        );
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
                (Panel::Home, Key::Char('X')) => {
                    let wire = Wire::new(self.target()?);
                    let result = if wire.managed {
                        let active = self.book.session(&wire.server, &wire.user)?;
                        crate::vault::sign_out(&wire, active.token()).await
                    } else {
                        wire.logout(&mut self.book).await
                    };
                    self.book.session(&wire.server, &wire.user)?.clear();
                    self.notice = match result {
                        Ok(()) if !wire.managed => {
                            tr("Temporary login ended", "临时登录已退出").into()
                        }
                        Ok(()) => tr("Signed out of CLI and TUI", "已退出命令行和工作台").into(),
                        Err(error) => error.localized(),
                    };
                    self.panel = Panel::Services;
                }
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
                        Err(e) => {
                            self.notice =
                                ui_format!("Cannot connect. {}", "无法连接。{}", e.localized())
                        }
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
                        self.notice = ui_format!(
                            "Check sessions and profiles before retrying. {}",
                            "请先检查会话与配置。{}",
                            error.localized()
                        );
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
