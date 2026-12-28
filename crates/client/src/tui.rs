//! Keyboard-only workbench. The active view exists only after verification.
mod actions;
mod administration;
#[cfg(unix)]
mod event;
#[cfg(not(unix))]
use crossterm::event;
mod git;
mod handoff;
mod history;
mod inbox;
mod inputs;
mod live;
mod navigation;
mod palette;
mod preferences;
mod readings;
mod review;
mod screen;
mod settings;
mod setup;
mod site;
mod switcher;
mod workbench;
mod worktrees;

use crate::presentation;
use crate::presentation::text as tr;
use crate::{Connections, Error, Target, directory::Directory, prompt::Prompts, wire::Wire};
use crossterm::event::{Event, KeyCode as Key, KeyEventKind, KeyModifiers};
use screen::{Frame, Screen};
use std::{
    io::{self, IsTerminal},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq)]
enum Agent {
    Codex,
    Rpi,
    Claude,
    Pi,
    Grok,
    Agy,
    Acp,
}

impl Agent {
    fn for_profile(profile: &str) -> Option<Self> {
        match profile {
            "codex" | "codex-1" | "codex-2" => Some(Self::Codex),
            "acp" => Some(Self::Acp),
            "pi" => Some(Self::Pi),
            "grok" => Some(Self::Grok),
            "agy" => Some(Self::Agy),
            "claude" => Some(Self::Claude),
            "rpi" => Some(Self::Rpi),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Rpi => "RPi",
            Self::Acp => "ACP",
            Self::Pi => "Pi",
            Self::Grok => "Grok",
            Self::Agy => "AGY",
            Self::Claude => "Claude Code",
        }
    }
}

fn valid_acp_target(model: &str, effort: &str) -> bool {
    effort == "default" && yiwocode_protocol::native::acp_model(model)
}

fn valid_grok_target(model: &str, effort: &str) -> bool {
    yiwocode_protocol::native::model_id(model) && yiwocode_protocol::native::grok_effort(effort)
}
fn valid_agy_target(model: &str, effort: &str) -> bool {
    yiwocode_protocol::native::model_id(model) && yiwocode_protocol::native::agy_effort(effort)
}
use crate::sessions::{valid_claude_target, valid_rpi_target};

enum Panel {
    Services,
    Restricted,
    AddSite(Box<site::Add>),
    Confirm,
    Home,
    Projects(setup::Projects),
    ReadOnly(crate::projects::Project, Agent),
    Registration(Box<setup::Registration>),
    Setup(Box<setup::Setup>),
    Menu(navigation::Menu),
    Import(history::Import),
    Histories(Box<history::Browser>),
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
    has_projects: Option<bool>,
    return_to: Option<String>,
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
        has_projects: None,
        return_to: None,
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
            #[cfg(unix)]
            let _input = event::open()?;
            let mut screen = Screen::open()?;
            let outcome = desk.drive(&screen, &mut prompts).await;
            let restored = screen.restore();
            let saved = desk.book.save_drafts().await;
            finish(outcome.and(saved), restored)
        })
}

impl Desk {
    fn setup_failure(&mut self, error: Error) -> Result<(), Error> {
        if matches!(&error,Error::Io(e) if e.kind()==io::ErrorKind::Interrupted) {
            return Err(error);
        }
        self.panel = Panel::Home;
        self.notice = ui_format!(
            "Check project access. {}",
            "请核对项目权限。{}",
            error.localized()
        );
        Ok(())
    }

    fn target(&self) -> Result<&Target, Error> {
        self.book.targets().get(self.index).ok_or(Error::Conflict)
    }

    fn view(&mut self) -> Result<&mut crate::View, Error> {
        let wire = Wire::new(self.target()?);
        self.book.view(&wire.server, &wire.user, "", "")
    }

    fn select_target(&mut self) -> Result<Wire, Error> {
        let target = self.target()?;
        let wire = Wire::new(target);
        let name = target.name().to_owned();
        self.book.select(&name, &target.identity())?;
        Ok(wire)
    }

    async fn restore_selected(&mut self) -> Result<bool, Error> {
        let mut wire = self.select_target()?;
        let mut session = self.book.session(&wire.server, &wire.user)?;
        if let Some(token) = session.token() {
            wire.verify_target().await?;
            match wire.request("auth/target", None, Some(token), 204).await {
                Err(Error::Denied) => session.clear(),
                other => return other.map(|_| true),
            }
        }
        wire.restore(&mut self.book).await
    }

    async fn connect(&mut self, prompts: &mut Prompts) -> Result<(), Error> {
        let mut wire = self.select_target()?;
        wire.login(&mut self.book, prompts).await?;
        if wire.managed {
            let directory = Directory::open()?;
            let mut latest = directory.read()?;
            if latest.selected().is_none() {
                let target = self.target()?;
                latest.select(target.name(), &target.identity())?;
                directory.write(&latest)?;
            }
        }
        Ok(())
    }

    fn render(&mut self, summary: &str) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        let mut confirm = false;
        match &self.panel {
            Panel::AddSite(form) => confirm = form.render(&mut frame),
            Panel::Restricted => {
                let target = self.target()?;
                frame.title = tr("Access changed   [Restricted]", "权限已变化   [受限]").into();
                frame.rows.push(format!(
                    "{}   /   {}   ·   {}",
                    target.name(),
                    target.account(),
                    tr("Device online", "设备在线")
                ));
                frame.rows.extend(
                    [
                        tr(
                            "! This session is no longer available.",
                            "! 此会话已无法访问。",
                        ),
                        tr(
                            "  Its contents and drafts have been removed from this view.",
                            "  相关内容和草稿已从当前视图移除。",
                        ),
                        tr(
                            "  You cannot read, send or respond here.",
                            "  无法继续读取、发送或响应请求。",
                        ),
                        "",
                        tr("> Back to available projects", "> 返回可用项目"),
                        tr("  Refresh account access", "  刷新当前账号权限"),
                        tr(
                            "  Other authorized projects are still available.",
                            "  可以继续使用其他已授权项目。",
                        ),
                    ]
                    .map(String::from),
                );
                frame.keys = tr(
                    " Enter projects   r refresh access   q disconnect ",
                    " Enter 返回可用项目   r 刷新权限   q 断开 ",
                )
                .into();
            }
            Panel::Services => {
                frame.title = tr("Connections   [Choose service]", "选择服务   [连接]").into();
                if !self.notice.is_empty() {
                    frame.rows.push(self.notice.clone());
                }
                frame.rows.push(tr("Saved services", "已保存的服务").into());
                let offset = (self.index + frame.rows.len() + 1).saturating_sub(frame.height);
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
                            "Press n to import a trusted connect.json.",
                            "按 n 导入可信的 connect.json。",
                        )
                        .into(),
                    );
                }
                if let Some(target) = self.book.targets().get(self.index) {
                    frame.rows.push(String::new());
                    frame.rows.push(tr("First use", "首次使用").into());
                    frame.rows.push(
                        tr(
                            "  Check the service and account before signing in.",
                            "  登录前请核对服务与账号。",
                        )
                        .into(),
                    );
                    frame.rows.push(
                        tr(
                            "  A valid saved login reconnects automatically.",
                            "  已有有效登录可直接重连。",
                        )
                        .into(),
                    );
                    frame.rows.push(String::new());
                    frame.rows.push(
                        if target.address().ip().is_loopback() {
                            tr(
                                "Local only   /   No public access required",
                                "仅本机   /   无需公网设置",
                            )
                        } else {
                            tr(
                                "Remote   /   Trusted HTTPS service",
                                "远程   /   受信 HTTPS 服务",
                            )
                        }
                        .into(),
                    );
                }
                frame.keys = tr(
                    " j/k move   Enter choose   n new service   u add account   q quit ",
                    " j/k 移动   Enter 选择   n 新服务   u 添加账号   q 退出 ",
                )
                .into();
            }
            Panel::Confirm => {
                frame.title = tr(
                    "Sign in   [Verify service and account]",
                    "登录已有服务   [核对服务与账号]",
                )
                .into();
                let target = self.target()?;
                for line in [target.name(), &target.identity()] {
                    for chunk in line.as_bytes().chunks(frame.width.max(1)) {
                        frame.rows.push(String::from_utf8_lossy(chunk).into_owned());
                    }
                }
                frame.rows.push(String::new());
                frame.rows.push(ui_format!(
                    "  Account   {}",
                    "  账号   {}",
                    target.account()
                ));
                frame.rows.push(
                    tr(
                        "> Sign in securely. Password input is hidden.",
                        "> 安全登录。输入的密码不显示。",
                    )
                    .into(),
                );
                frame.rows.push(String::new());
                frame.rows.push(
                    tr(
                        "  Manage saved logins in My devices.",
                        "  可在「我的设备」中管理已保存的登录。",
                    )
                    .into(),
                );
                frame.rows.push(
                    tr(
                        "  Native tools handle their own credentials on the host.",
                        "  原生工具在执行主机自行处理登录。",
                    )
                    .into(),
                );
                confirm = frame.rows.len() <= frame.height && frame.width >= 20;
                frame.keys = if confirm {
                    tr(
                        " Enter sign in   y confirm   Esc back ",
                        " Enter 登录   y 确认   Esc 返回 ",
                    )
                } else {
                    tr(" Enlarge terminal ", " 请放大终端 ")
                }
                .into();
            }
            Panel::Projects(_)
            | Panel::ReadOnly(..)
            | Panel::Registration(_)
            | Panel::Setup(_)
            | Panel::Histories(_)
            | Panel::Import(_)
            | Panel::Menu(_)
            | Panel::Edit(_)
            | Panel::Create(_)
            | Panel::Room(_) => confirm = self.navigation(&mut frame),
            Panel::Home => {
                let target = self.target()?;
                frame.title = ui_format!("{}   /   Online", "{}   /   在线", target.name());
                let managed = target.managed();
                if !self.notice.is_empty() {
                    frame.rows.push(self.notice.clone());
                }
                frame
                    .rows
                    .push(format!("{}   /   {}", target.name(), target.account()));
                frame.rows.push(target.identity());
                frame.rows.push(String::new());
                let add = tr("[a] Add existing project", "[a] 添加已有项目");
                let browse = tr("[p] Browse projects", "[p] 浏览项目");
                if self.has_projects == Some(false) {
                    frame.title = ui_format!(
                        "Add your first project   /   {} online",
                        "添加第一个项目   /   {} 在线",
                        target.name()
                    );
                    frame.rows.push(
                        tr(
                            "  No projects. Choose an existing directory on the host.",
                            "  暂无项目。请选择主机上允许的已有目录。",
                        )
                        .into(),
                    );
                    frame.rows.push(String::new());
                    frame.rows.push(format!("> {add}"));
                } else {
                    frame.rows.push(format!("> {browse}"));
                    frame.rows.push(format!("  {add}"));
                }
                frame
                    .rows
                    .push(tr("  [/] Find shared projects", "  [/] 查找共享项目").into());
                frame.rows.push(String::new());
                frame.rows.push(
                    tr(
                        "  Only approved members have access. Private sessions stay private.",
                        "  仅对获准成员开放。私有会话仍保持私有。",
                    )
                    .into(),
                );
                frame.rows.push(String::new());
                let view = self.view()?;
                if !view.draft.is_empty() {
                    frame
                        .rows
                        .push(ui_format!("Draft     {}", "草稿     {}", view.draft));
                }
                if !view.attachments.is_empty() {
                    frame.rows.push(ui_format!(
                        "Selected  {}",
                        "已选     {}",
                        view.attachments.join(", ")
                    ));
                }
                frame.rows.push(summary.into());
                if self.has_projects != Some(false) {
                    frame.rows.push(
                        tr(
                            "d draft   A attachment   o settings   n notifications",
                            "d 草稿   A 附件   o 设置   n 通知",
                        )
                        .into(),
                    );
                }
                frame.rows.push(format!(
                    "{}   {}",
                    presentation::current().labels(),
                    tr(", preferences", ", 偏好设置")
                ));
                if self.has_projects != Some(false) {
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
                }
                frame.keys = tr(
                    " p projects  Ctrl+P switch session  l sessions  s switch  ? help  q disconnect ",
                    " p 项目  Ctrl+P 切换会话  l 会话  s 切换  ? 帮助  q 断开 ",
                )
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
        if let Panel::Room(room) = &self.panel
            && room.coding()
            && room.editor_active()
        {
            room.draw_editor(frame)?;
        } else if matches!(
            self.panel,
            Panel::Home
                | Panel::Restricted
                | Panel::Services
                | Panel::AddSite(_)
                | Panel::Confirm
                | Panel::Projects(_)
                | Panel::ReadOnly(..)
                | Panel::Registration(_)
                | Panel::Setup(_)
                | Panel::Histories(_)
        ) || matches!(&self.panel,Panel::Room(room) if room.conversation())
        {
            frame.draw_setup()?;
        } else {
            frame.draw()?;
        }
        // A key queued during preview generation or page navigation cannot
        // authorize this transfer. Keep processing other keys normally.
        if confirm
            && (matches!(&self.panel,Panel::Room(room) if room.reviewing_decision())
                || matches!(
                    self.panel,
                    Panel::Registration(_) | Panel::Setup(_) | Panel::AddSite(_)
                ))
        {
            confirm = !event::poll(Duration::ZERO)?;
        }
        Ok(confirm)
    }

    async fn drive(&mut self, screen: &Screen, prompts: &mut Prompts) -> Result<(), Error> {
        // Existing target positions stay stable. New accounts append their own preferences.
        let scope = presentation::Scope::enter();
        let defaults = presentation::current();
        let mut choices: Vec<_> = self
            .book
            .targets()
            .iter()
            .map(|target| {
                Directory::open()
                    .and_then(|dir| dir.preferences(&Wire::new(target), defaults))
                    .unwrap_or(defaults)
            })
            .collect();
        let mut summary = String::new();
        let mut next = std::time::Instant::now();
        let mut verify = None;
        let mut send_ready = false;
        'drive: loop {
            let active = if matches!(
                self.panel,
                Panel::Services | Panel::AddSite(_) | Panel::Confirm
            ) {
                defaults
            } else {
                choices.get(self.index).copied().ok_or(Error::Conflict)?
            };
            scope.apply(active);
            if matches!(self.panel, Panel::Home | Panel::Room(_)) {
                let wire = Wire::new(self.target()?);
                if wire.managed {
                    let mut session = self.book.session(&wire.server, &wire.user)?;
                    match session.load_drafts(&wire).await {
                        Ok(true) => {
                            // Discard inaccessible checkpoints even if the user
                            // disconnects again without opening the session list.
                            if let Some(token) = session.token()
                                && let Ok(rows) = wire.session_summaries(token, prompts).await
                            {
                                switcher::reconcile(&mut session, &rows);
                            }
                            if let Panel::Room(room) = &mut self.panel {
                                let position = session.position(room.id()).clone();
                                room.resume(&session.view("", room.id()).draft, position);
                                room.save(&mut session);
                            }
                        }
                        Ok(false) => (),
                        Err(_) => {
                            self.notice = tr(
                                "Local drafts unavailable. Check protected storage.",
                                "本地草稿不可用，请检查受保护存储。",
                            )
                            .into()
                        }
                    }
                }
            }
            if matches!(self.panel, Panel::Home) {
                if summary.is_empty() || std::time::Instant::now() >= next {
                    self.has_projects = None;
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
            if matches!(
                self.panel,
                Panel::Projects(_) | Panel::ReadOnly(..) | Panel::Setup(_) | Panel::Registration(_)
            ) {
                if verify.is_some_and(|due| std::time::Instant::now() >= due) {
                    if let Err(error) = self.refresh_setup(prompts).await {
                        self.setup_failure(error)?;
                        continue;
                    }
                    verify = None;
                }
                verify.get_or_insert_with(|| std::time::Instant::now() + Duration::from_secs(3));
            } else {
                verify = None;
            }
            if !matches!(
                self.panel,
                Panel::Projects(_) | Panel::ReadOnly(..) | Panel::Setup(_) | Panel::Registration(_)
            ) && let Some(sid) = self.return_to.take()
                && matches!(self.panel, Panel::Home)
                && let Err(e) = self.switch_to(&sid).await
            {
                self.setup_failure(e)?;
            }
            let confirm = self.render(&summary)?;
            if let Panel::Room(room) = &mut self.panel
                && room.drain_input
                && !room.offline
            {
                room.drain_input = event::poll(Duration::ZERO)?;
            }
            // A restored draft can already contain a complete message. After
            // changing focus or finishing a turn, drain any queued send keys
            // before accepting a new send. Continue processing normal edits.
            let editable = matches!(&self.panel, Panel::Room(room)
                if !room.offline && !room.drain_input && room.coding() && room.can_submit_draft());
            send_ready = editable && (send_ready || !event::poll(Duration::ZERO)?);
            prompts.check().await?;
            loop {
                if let Panel::Room(room) = &mut self.panel
                    && room.poll_capabilities()
                {
                    continue 'drive;
                }
                if verify.is_some_and(|due| std::time::Instant::now() >= due)
                    || matches!(self.panel, Panel::Home) && std::time::Instant::now() >= next
                {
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
                    && k.code == Key::Char(',')
                    && k.kind == KeyEventKind::Press
                    && k.modifiers.is_empty()
                {
                    if self
                        .preferences(choices.get_mut(self.index).ok_or(Error::Conflict)?, prompts)
                        .await?
                    {
                        return Ok(());
                    }
                    summary.clear();
                    continue;
                }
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
            if matches!(&self.panel, Panel::Room(room) if room.offline || room.drain_input) {
                self.live(Some(event), false, prompts).await?;
                continue;
            }
            if editable
                && matches!(&event, Event::Key(k)
                if k.code == Key::Enter || k.code == Key::Char('s') && k.modifiers == KeyModifiers::CONTROL)
            {
                if !send_ready {
                    continue;
                }
                // A failed send can produce a different reader list or upload
                // receipt. A queued key cannot authorize that new disclosure.
                send_ready = false;
            }
            if let Some(overlay) = self.overlay(&event) {
                send_ready = false;
                match self
                    .workbench(
                        overlay,
                        screen,
                        choices.get_mut(self.index).ok_or(Error::Conflict)?,
                        prompts,
                    )
                    .await
                {
                    Ok(true) => return Ok(()),
                    Ok(false) => (),
                    Err(Error::Missing) if matches!(self.panel, Panel::Home) => (),
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(e.into());
                    }
                    Err(
                        e @ (Error::Missing
                        | Error::Denied
                        | Error::Conflict
                        | Error::Status(400 | 403 | 404 | 409 | 422)),
                    ) if matches!(self.panel, Panel::Room(_)) => {
                        // A denied destination need not invalidate the current room.
                        // Recheck it before showing any earlier content.
                        self.live(None, false, prompts).await?;
                        if let Panel::Room(room) = &mut self.panel {
                            room.navigation_error(e);
                        }
                    }
                    Err(e) => {
                        self.return_to = None;
                        self.notice = ui_format!(
                            "Check your connection and access. {}",
                            "请核对连接及访问权限。{}",
                            e.localized()
                        );
                        self.panel = Panel::Services;
                    }
                }
                continue;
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
                && let Panel::Projects(menu) = &self.panel
                && let Some((project_id, workspace_id)) = menu.review_target()
            {
                match self
                    .git_controls(
                        crate::git::Target {
                            project_id,
                            workspace_id,
                        },
                        prompts,
                        None,
                    )
                    .await
                {
                    Ok(git::Outcome::Quit) => return Ok(()),
                    Ok(_) => (),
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
            if matches!(
                self.panel,
                Panel::Projects(_) | Panel::ReadOnly(..) | Panel::Registration(_) | Panel::Setup(_)
            ) {
                match self.setup_input(&event, confirm, prompts).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => (),
                    Err(error) => self.setup_failure(error)?,
                }
                continue;
            }
            if matches!(self.panel, Panel::AddSite(_)) {
                match self.add_site(&event, confirm).await {
                    Ok(false) => continue,
                    Ok(true) => {
                        choices.push(defaults);
                        self.panel = Panel::Confirm;
                    }
                    Err(error) => {
                        self.notice = ui_format!(
                            "Check the trusted service and account. {}",
                            "请检查可信服务与账号。{}",
                            error.localized()
                        );
                        self.panel = Panel::Services;
                        continue;
                    }
                }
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
                (panel, Key::Char('q')) if !matches!(&*panel,Panel::Histories(h) if h.searching) => {
                    return Ok(());
                }
                (Panel::Services, Key::Char('n')) => {
                    self.panel = Panel::AddSite(Box::new(site::Add::File(String::new())))
                }
                (Panel::Services, Key::Char('u')) if !self.book.targets().is_empty() => {
                    self.panel = Panel::AddSite(Box::new(site::Add::Account {
                        imported: None,
                        account: String::new(),
                    }))
                }
                (Panel::Services, Key::Char('j') | Key::Down)
                    if self.index + 1 < self.book.targets().len() =>
                {
                    self.index += 1
                }
                (Panel::Services, Key::Char('k') | Key::Up) => {
                    self.index = self.index.saturating_sub(1)
                }
                (Panel::Services, Key::Enter) if !self.book.targets().is_empty() => {
                    match self.restore_selected().await {
                        Ok(true) => {
                            self.panel = Panel::Home;
                            self.notice.clear();
                        }
                        Ok(false) => self.panel = Panel::Confirm,
                        Err(error) => {
                            self.notice =
                                ui_format!("Cannot connect. {}", "无法连接。{}", error.localized());
                        }
                    }
                }
                (Panel::Confirm, Key::Char('y') | Key::Enter) if confirm => {
                    screen.prompt()?;
                    self.panel = Panel::Services;
                    match self.connect(prompts).await {
                        Ok(()) => {
                            self.panel = Panel::Home;
                            self.notice.clear();
                        }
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
                (
                    Panel::Histories(_)
                    | Panel::Import(_)
                    | Panel::Menu(_)
                    | Panel::Edit(_)
                    | Panel::Create(_),
                    _,
                )
                | (Panel::Restricted, Key::Enter | Key::Char('r') | Key::Esc)
                | (Panel::Home, Key::Char('p' | 'l' | 'a' | '/' | '?') | Key::Enter) => {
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
                (Panel::Home, Key::Char('A')) => self.panel = Panel::Attachment(String::new()),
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
