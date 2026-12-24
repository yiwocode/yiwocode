//! Server-authorized project discovery and native setup. No local repository access.
mod directories;
mod native;

use super::{
    Agent, Desk, Error, Event, Frame, Key, KeyEventKind, Panel, Prompts, Wire, navigation::Action,
    screen::wrap, tr,
};
use crate::projects::{self, Project};
use unicode_width::UnicodeWidthStr;

pub(super) use directories::Registration;
pub(super) use native::{Setup, capabilities, transfer_target};

pub(super) struct Projects {
    entries: Vec<Project>,
    selected: Option<String>,
    query: Option<String>,
    pub(super) help: bool,
}

impl Projects {
    pub(super) async fn load(
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
        search: bool,
    ) -> Result<Self, Error> {
        let entries = projects::list(wire, token, prompts).await?;
        let selected = entries.first().map(|row| row.id.clone());
        Ok(Self {
            entries,
            selected,
            query: search.then(String::new),
            help: false,
        })
    }

    async fn refresh(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let was_empty = self.visible().next().is_none();
        self.entries = projects::list(wire, token, prompts).await?;
        if was_empty {
            self.select_first();
        } else if self.current().is_none() {
            // Never silently substitute a different project for a removed selection.
            self.selected = None;
        }
        Ok(())
    }

    fn visible(&self) -> impl Iterator<Item = &Project> {
        let query = self.query.as_deref().unwrap_or_default().to_lowercase();
        self.entries
            .iter()
            .filter(move |row| row.name.to_lowercase().contains(&query))
    }

    pub(super) fn review_target(&self) -> Option<(String, String)> {
        if self.query.is_some() {
            return None;
        }
        let row = self.current()?;
        Some((row.id.clone(), row.workspace_id.clone()))
    }

    fn current(&self) -> Option<&Project> {
        self.visible()
            .find(|row| self.selected.as_ref() == Some(&row.id))
    }

    fn select_first(&mut self) {
        let id = self.visible().next().map(|row| row.id.clone());
        self.selected = id;
    }

    pub(super) fn render(&self, frame: &mut Frame) {
        frame.title = tr("Projects", "项目").into();
        if let Some(query) = &self.query {
            wrap(
                &mut frame.rows,
                &ui_format!(
                    "> Find shared projects   {query}_",
                    "> 查找共享项目   {query}_"
                ),
                frame.width.max(2),
            );
            frame.keys = tr(
                " ↑/↓ move   Enter project   Esc back ",
                " ↑/↓ 移动   Enter 打开项目   Esc 返回 ",
            )
            .into();
        } else {
            frame.rows.push(
                tr(
                    "  [a] Add existing project   [/] Find shared projects   [?] Help",
                    "  [a] 添加已有项目   [/] 查找共享项目   [?] 帮助",
                )
                .into(),
            );
            frame.keys = tr(
                " j/k move   Enter project   v files   g Git   m members   Esc home ",
                " j/k 移动   Enter 打开项目   v 文件   g Git   m 成员   Esc 首页 ",
            )
            .into();
        }
        if self.help {
            frame.rows.push(String::new());
            frame.rows.push(tr("Home shortcuts", "首页操作").into());
            frame.rows.push(
                tr(
                    "  d draft   A attachment   o settings   n notifications",
                    "  d 草稿   A 附件   o 设置   n 通知",
                )
                .into(),
            );
            frame.rows.push(
                tr(
                    "  u accounts   b my devices   i audit   m MFA   X sign out",
                    "  u 账号   b 我的设备   i 审计   m 双因素验证   X 退出登录",
                )
                .into(),
            );
            frame.rows.push(String::new());
            frame.rows.push(
                tr(
                    "  Only authorized projects appear. Private sessions stay private.",
                    "  仅显示已获授权的项目。私有会话仍保持私有。",
                )
                .into(),
            );
            frame.rows.push(
                tr(
                    "  Administrators can register an existing directory on this host.",
                    "  管理员可登记执行主机上的已有目录。",
                )
                .into(),
            );
        }
        if self.query.is_none() && !self.help {
            frame
                .rows
                .push("  p RPi   i Pi   l Claude Code   y AGY   x ACP   b Grok".into());
        } else {
            frame.rows.push(String::new());
        }
        let index = self
            .visible()
            .position(|row| self.selected.as_ref() == Some(&row.id));
        if index.is_none() {
            frame.rows.push(
                if self.query.is_some() && self.visible().next().is_none() {
                    tr(
                        "No matches. Enter refreshes access. Esc returns to projects.",
                        "没有匹配的项目。按 Enter 刷新权限，Esc 返回。",
                    )
                } else if self.entries.is_empty() {
                    tr(
                        "No projects. Ask an administrator to share one or press a to register.",
                        "暂无项目。可联系管理员共享项目，或按 a 登记。",
                    )
                } else {
                    tr(
                        "Access changed. Use arrows to select a project.",
                        "权限已改变。请用方向键重新选择项目。",
                    )
                }
                .into(),
            );
        }
        let offset =
            (index.unwrap_or_default() + 1 + frame.rows.len()).saturating_sub(frame.height);
        for (i, row) in self.visible().enumerate().skip(offset).take(frame.height) {
            let mark = if Some(i) == index { ">" } else { " " };
            if row.name.width() + 2 > frame.width
                || self
                    .entries
                    .iter()
                    .any(|p| p.id != row.id && p.name == row.name)
            {
                // Prefix the label so clipped names still identify distinct projects.
                let mut id = &row.id[..8];
                if self
                    .entries
                    .iter()
                    .any(|p| p.id != row.id && p.id.starts_with(id))
                {
                    id = &row.id;
                }
                frame.rows.push(format!("{mark} [{id}] {}", row.name));
            } else {
                frame.rows.push(format!("{mark} {}", row.name));
            }
        }
    }

    fn input(&mut self, event: &Event) -> Option<Action> {
        let key = key(event);
        if key == Some(Key::Esc) {
            if self.query.take().is_none() {
                return Some(Action::Home);
            }
            self.select_first();
        } else if let Some(text) = &mut self.query
            && edit(text, event, 512)
        {
            self.select_first();
        } else {
            let mut items = self.visible();
            let position = items.position(|row| self.selected.as_ref() == Some(&row.id));
            drop(items);
            let index = match key? {
                Key::Char('q') => return Some(Action::Quit),
                Key::Char('a') => return Some(Action::Register),
                Key::Char('/') => {
                    self.query = Some(String::new());
                    self.help = false;
                    return None;
                }
                Key::Char('?') | Key::F(2) => {
                    self.help = !self.help;
                    return None;
                }
                Key::Enter => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Codex));
                }
                Key::Char('x') => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Acp));
                }
                Key::Char('i') => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Pi));
                }
                Key::Char('b') => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Grok));
                }
                Key::Char('y') => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Agy));
                }
                Key::Char('l') => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Claude));
                }
                Key::Char('p') => {
                    return Some(Action::Workspace(self.current()?.clone(), Agent::Rpi));
                }
                Key::Down | Key::Char('j') => position.map_or(0, |i| i + 1),
                Key::Up | Key::Char('k') => position.unwrap_or_default().saturating_sub(1),
                _ => return None,
            };
            let next = self.visible().nth(index).map(|row| row.id.clone());
            if next.is_some() {
                self.selected = next;
            }
        }
        None
    }
}

fn key(event: &Event) -> Option<Key> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press && key.modifiers.is_empty() => {
            Some(key.code)
        }
        _ => None,
    }
}

// Text controls consume printable shortcuts, including q, and never submit a paste.
pub(super) fn edit(text: &mut String, event: &Event, limit: usize) -> bool {
    match event {
        Event::Key(k) if k.code == Key::Backspace => {
            text.pop();
        }
        Event::Key(k)
            if let Key::Char(c) = k.code
                && !c.is_control() =>
        {
            if text.len() + c.len_utf8() <= limit {
                text.push(c);
            }
        }
        Event::Paste(s) => {
            if text.len() + s.len() <= limit && !s.chars().any(char::is_control) {
                text.push_str(s);
            }
        }
        _ => return false,
    }
    true
}

impl Desk {
    pub(super) async fn setup_input(
        &mut self,
        event: &Event,
        ready: bool,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let action = match &mut self.panel {
            Panel::Projects(list) => {
                if key(event) == Some(Key::Enter) && list.current().is_none() {
                    list.refresh(&wire, token, prompts).await?;
                    if list.visible().nth(1).is_some() {
                        return Ok(false);
                    }
                }
                list.input(event)
            }
            Panel::ReadOnly(project, agent) => match key(event) {
                Some(Key::Char('q')) => Some(Action::Quit),
                Some(Key::Char('r') | Key::Enter) => {
                    Some(Action::Workspace(project.clone(), *agent))
                }
                Some(Key::Esc) => Some(Action::Projects),
                _ => None,
            },
            Panel::Registration(form) => form.input(&wire, token, event, ready).await?,
            Panel::Setup(setup) => match setup.input(&wire, token, event, ready).await {
                Err(Error::Denied | Error::Status(404))
                    if setup.workspace.default
                        && !wire
                            .workspace(token, &setup.project, &setup.workspace.id)
                            .await?
                            .execute =>
                {
                    self.panel = Panel::ReadOnly(setup.project.clone(), setup.agent);
                    return Ok(false);
                }
                result => result?,
            },
            _ => return Err(Error::Conflict),
        };
        match action {
            Some(Action::Quit) => return Ok(true),
            Some(Action::Worktrees) => return self.worktrees(prompts).await,
            Some(Action::Projects)
                if self.return_to.is_some() && matches!(self.panel, Panel::Setup(_)) =>
            {
                self.panel = Panel::Home
            }
            Some(action) => self.panel = wire.open_panel(action, token, prompts).await?,
            None => (),
        }
        Ok(false)
    }

    pub(super) async fn refresh_setup(&mut self, prompts: &mut Prompts) -> Result<(), Error> {
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        match &mut self.panel {
            Panel::Projects(list) => list.refresh(&wire, token, prompts).await?,
            Panel::ReadOnly(project, _) => {
                wire.workspace(token, project, &project.workspace_id)
                    .await?;
            }
            Panel::Setup(setup) => {
                let current = setup.refresh_workspace(&wire, token).await?;
                if !current.execute {
                    self.panel = Panel::ReadOnly(setup.project.clone(), setup.agent);
                } else {
                    setup.workspace = current;
                }
            }
            Panel::Registration(form) => form.verify_access(&wire, token).await?,
            _ => (),
        }
        Ok(())
    }
}
