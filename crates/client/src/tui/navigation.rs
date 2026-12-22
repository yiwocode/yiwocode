//! Menus hold public identities only. Reopen a server-stored session by ID
//! with fresh authorization. A failed attach never falls back to creation.
use super::history::Import;
use super::live::Room;
use super::{Desk, Error, Frame, Key, Panel, Prompts, Wire};
use crate::presentation::text as tr;
use crate::{profiles::Edit, sessions::id};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    items: Vec<T>,
    next_cursor: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Project {
    id: String,
    name: String,
    workspace_id: String,
}

#[derive(Deserialize)]
struct Workspace {
    id: String,
    execute: bool,
}

pub(super) struct Change {
    project: Project,
    edit: Edit,
}

impl Change {
    fn confirm(&self, frame: &mut Frame) -> bool {
        frame.title = tr("Change default for new sessions", "修改新会话的默认设置").into();
        frame.rows = vec![
            ui_format!("Project  {}", "项目    {}", self.project.id),
            ui_format!("Profile  {}", "配置    {}", self.edit.alias),
            ui_format!("Model    {}", "模型    {}", self.edit.model),
            ui_format!("Environment  {}", "环境    {}", self.edit.environment),
            tr(
                "Existing sessions keep their settings.",
                "已有会话保留原设置。",
            )
            .into(),
        ];
        let fits =
            frame.rows.len() <= frame.height && frame.rows.iter().all(|s| s.len() <= frame.width);
        frame.keys = if fits {
            tr(
                " y save default   Esc cancel ",
                " y 保存默认设置   Esc 取消 ",
            )
        } else {
            tr(" Enlarge terminal ", " 请放大终端 ")
        }
        .into();
        fits
    }
}

pub(super) struct Choice {
    project: Project,
    profile: String,
    revision: u64,
    model: String,
    fixture: bool,
    edit: Option<Edit>,
}

impl Choice {
    fn confirm(&self, frame: &mut Frame) -> bool {
        frame.title = tr("Create private session", "创建私有会话").into();
        frame.rows = vec![
            ui_format!("Project    {}", "项目      {}", self.project.id),
            ui_format!("Workspace  {}", "工作区    {}", self.project.workspace_id),
            ui_format!("Profile    {}", "配置      {}", self.profile),
            ui_format!("Model      {}", "模型      {}", self.model),
        ];
        if self.fixture {
            frame
                .rows
                .push(tr("Offline test fixture", "离线测试环境").into());
        }
        let fits =
            frame.rows.len() <= frame.height && frame.rows.iter().all(|s| s.len() <= frame.width);
        frame.keys = if fits {
            tr(
                " y create private   Esc home ",
                " y 创建私有会话   Esc 首页 ",
            )
        } else {
            tr(" Enlarge terminal ", " 请放大终端 ")
        }
        .into();
        fits
    }
}

pub(super) enum Action {
    Projects,
    Histories(Project),
    Preview(Import),
    Import(Import),
    Workspace(Project),
    Profiles(Project),
    Probe(Project),
    Edit(Change),
    Save(Change),
    Check(Choice),
    Create(Choice),
    Sessions,
    Attach(String),
    Disabled,
}

pub(super) struct Menu {
    title: &'static str,
    keys: &'static str,
    empty: &'static str,
    entries: Vec<(String, Action)>,
    index: usize,
    probe: Option<Project>,
    history: Option<Project>,
}

impl Menu {
    fn new(title: &'static str, keys: &'static str, empty: &'static str) -> Self {
        Self {
            title,
            keys,
            empty,
            entries: Vec::new(),
            index: 0,
            probe: None,
            history: None,
        }
    }
    pub(super) fn review_target(&self) -> Option<(String, String)> {
        let (_, Action::Workspace(project)) = self.entries.get(self.index)? else {
            return None;
        };
        Some((project.id.clone(), project.workspace_id.clone()))
    }
    fn render(&self, frame: &mut Frame) {
        frame.title = self.title.into();
        frame.keys = ui_format!(
            " j/k move   Enter {}   Esc home ",
            " j/k 移动   Enter {}   Esc 首页 ",
            self.keys
        );
        if self.review_target().is_some() {
            frame
                .keys
                .push_str(tr("  v files  g Git  m members", "  v 文件  g Git  m 成员"));
        }
        if self.history.is_some() {
            frame
                .keys
                .push_str(tr("  h histories (admin)", "  h 历史（管理员）"));
        }
        if self.probe.is_some() {
            frame
                .keys
                .push_str(tr("  d probe (admin)", "  d 探测（管理员）"));
            if matches!(
                self.entries.get(self.index),
                Some((_, Action::Check(Choice { edit: Some(_), .. })))
            ) {
                frame
                    .keys
                    .push_str(tr("  m change default", "  m 修改默认值"));
            }
        }
        if self.entries.is_empty() {
            frame.rows.push(self.empty.into());
        }
        let offset = (self.index + 1).saturating_sub(frame.height);
        for (i, (label, _)) in self
            .entries
            .iter()
            .enumerate()
            .skip(offset)
            .take(frame.height)
        {
            let mark = if self.index == i { ">" } else { " " };
            frame.rows.push(format!("{mark} {label}"));
        }
    }
    fn select(&mut self, key: Key) -> Option<Action> {
        match key {
            Key::Char('h') => return self.history.take().map(Action::Histories),
            Key::Char('d') => return self.probe.take().map(Action::Probe),
            Key::Char('m') => {
                if let Some((_, Action::Check(choice))) = self.entries.get_mut(self.index) {
                    let mut edit = choice.edit.take()?;
                    edit.model = if edit.model == "compact" {
                        "deterministic"
                    } else {
                        "compact"
                    }
                    .into();
                    return Some(Action::Edit(Change {
                        project: choice.project.clone(),
                        edit,
                    }));
                }
            }
            Key::Down | Key::Char('j') if self.index + 1 < self.entries.len() => self.index += 1,
            Key::Up | Key::Char('k') => self.index = self.index.saturating_sub(1),
            Key::Enter
                if self.index < self.entries.len()
                    && !matches!(self.entries[self.index].1, Action::Disabled) =>
            {
                return Some(self.entries.swap_remove(self.index).1);
            }
            _ => (),
        }
        None
    }
}

impl Desk {
    pub(super) fn navigation(&self, frame: &mut Frame) -> bool {
        match &self.panel {
            Panel::Menu(menu) => menu.render(frame),
            Panel::Edit(change) => return change.confirm(frame),
            Panel::Create(choice) => return choice.confirm(frame),
            Panel::Room(room) => return room.render(frame),
            Panel::Import(p) => return p.render(frame),
            _ => (),
        }
        false
    }

    pub(super) async fn navigate(
        &mut self,
        key: Key,
        confirmed: bool,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let action = match (&mut self.panel, key) {
            (Panel::Home, Key::Char('p')) => Action::Projects,
            (Panel::Home, Key::Char('l')) => Action::Sessions,
            (_, Key::Esc) => {
                self.panel = Panel::Home;
                return Ok(());
            }
            (Panel::Menu(menu), key) => match menu.select(key) {
                Some(action) => action,
                None => return Ok(()),
            },
            (Panel::Import(_), Key::Char('y')) if confirmed => {
                let Panel::Import(p) = std::mem::replace(&mut self.panel, Panel::Home) else {
                    return Err(Error::Conflict);
                };
                Action::Import(p)
            }
            (Panel::Edit(_), Key::Char('y')) if confirmed => {
                let Panel::Edit(change) = std::mem::replace(&mut self.panel, Panel::Home) else {
                    return Err(Error::Conflict);
                };
                Action::Save(change)
            }
            (Panel::Create(_), Key::Char('y')) if confirmed => {
                let Panel::Create(choice) = std::mem::replace(&mut self.panel, Panel::Home) else {
                    return Err(Error::Conflict);
                };
                Action::Create(choice)
            }
            _ => return Ok(()),
        };
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        self.panel = wire.open_panel(action, token, prompts).await?;
        if let Panel::Room(room) = &mut self.panel {
            let position = session.position(room.id()).clone();
            room.resume(&session.view("", room.id()).draft, position);
        }
        Ok(())
    }
}

pub(super) fn command_id() -> Result<String, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

impl Wire {
    async fn menu_data<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
    ) -> Result<T, Error> {
        let bytes = self.request(path, None, Some(token), 200).await?;
        Ok(yiwocode_protocol::http::decode(1, &bytes)?)
    }

    async fn projects(&self, token: &str, prompts: &mut Prompts) -> Result<Menu, Error> {
        let mut menu = Menu::new(
            tr("Projects", "项目"),
            tr("project", "打开项目"),
            tr(
                "No projects. Ask an administrator or create a subfolder and register it in Web.",
                "无可见项目。请联系管理员授权，或创建项目子目录并在网页登记。",
            ),
        );
        let mut path = "projects?limit=100".to_owned();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..32 {
            prompts.check().await?;
            let page: Page<Project> = self.menu_data(token, &path).await?;
            if page.items.len() > 100
                || page.next_cursor.is_some()
                    && page.items.last().map(|p| &p.id) != page.next_cursor.as_ref()
            {
                return Err(Error::Protocol);
            }
            for project in page.items {
                if !id(&project.id)
                    || !id(&project.workspace_id)
                    || !seen.insert(project.id.clone())
                    || project.name.len() > 1024
                {
                    return Err(Error::Protocol);
                }
                menu.entries.push((
                    format!("{}   {}", project.name, project.id),
                    Action::Workspace(project),
                ));
            }
            let Some(next) = page.next_cursor else {
                return Ok(menu);
            };
            path = format!("projects?limit=100&cursor={next}");
        }
        Err(Error::Protocol)
    }

    async fn profile_menu(&self, token: &str, project: Project) -> Result<Menu, Error> {
        let mut menu = Menu::new(
            tr("Profile and model", "配置和模型"),
            tr("profile", "选配置"),
            tr(
                "Ask an administrator to configure a model.",
                "请联系管理员配置模型。",
            ),
        );
        menu.probe = Some(project.clone());
        for p in self.profiles(token, &project.id).await? {
            if let Some(reason) = p.remedy {
                menu.entries.push((
                    ui_format!(
                        "{}   Unavailable   {}",
                        "{}   不可用   {}",
                        p.id,
                        reason.help()
                    ),
                    Action::Disabled,
                ));
                continue;
            }
            let [model] = p.models.as_slice() else {
                return Err(Error::Protocol);
            };
            let label = format!(
                "{}   {}{}",
                p.id,
                model,
                if p.fixture { "   (fixture)" } else { "" }
            );
            let edit = match (p.edit_revision, p.name, p.environment) {
                (Some(revision), Some(name), Some(environment)) => Some(Edit {
                    alias: p.id.clone(),
                    name,
                    environment,
                    model: model.clone(),
                    revision: Some(revision),
                }),
                _ => None,
            };
            menu.entries.push((
                label,
                Action::Check(Choice {
                    project: project.clone(),
                    profile: p.id,
                    revision: p.revision,
                    model: model.clone(),
                    fixture: p.fixture,
                    edit,
                }),
            ));
        }
        Ok(menu)
    }

    pub(super) async fn open_named(
        &self,
        resource: super::Resource<'_>,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<Panel, Error> {
        let action = match resource {
            super::Resource::Project(name) => {
                let p = crate::projects::resolve(self, token, prompts, Some(name)).await?;
                Action::Workspace(Project {
                    id: p.id,
                    name: p.name,
                    workspace_id: p.workspace_id,
                })
            }
            super::Resource::Session(name) => {
                Action::Attach(self.session_id(name, token, prompts).await?)
            }
        };
        self.open_panel(action, token, prompts).await
    }

    async fn open_panel(
        &self,
        action: Action,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<Panel, Error> {
        let menu = match action {
            Action::Histories(project) => {
                let mut menu = Menu::new(
                    tr("Offline histories (admin)", "离线历史（管理员）"),
                    tr("history", "打开历史"),
                    tr("No authorized histories", "没有已授权的历史"),
                );
                for h in self.histories(token, &project.id).await?.items {
                    let available = h.state == "available";
                    let label = format!(
                        "{}   {}   {}   {}",
                        h.source,
                        &h.id[..12],
                        h.state,
                        if available {
                            tr("review import", "复核导入")
                        } else {
                            tr("read only", "只读")
                        }
                    );
                    let action = if available {
                        Action::Preview(Import {
                            project: project.id.clone(),
                            workspace: project.workspace_id.clone(),
                            selector: h.id,
                        })
                    } else {
                        Action::Disabled
                    };
                    menu.entries.push((label, action));
                }
                menu
            }
            Action::Preview(p) => return Ok(Panel::Import(p)),
            Action::Import(p) => {
                let receipt = self
                    .import(token, &p.project, &p.selector, &p.workspace, &command_id()?)
                    .await?;
                prompts.check().await?;
                return Ok(Panel::Room(
                    Room::open(self, token, &receipt.session_id).await?,
                ));
            }
            Action::Projects => self.projects(token, prompts).await?,
            Action::Workspace(project) => {
                let page: Page<Workspace> = self
                    .menu_data(token, &format!("projects/{}/workspaces", project.id))
                    .await?;
                let [ws] = page.items.as_slice() else {
                    return Err(Error::Protocol);
                };
                if page.next_cursor.is_some() || ws.id != project.workspace_id {
                    return Err(Error::Protocol);
                }
                let mut menu = Menu::new(
                    tr("Workspace", "工作区"),
                    tr("workspace", "打开工作区"),
                    tr("No workspace", "无工作区"),
                );
                menu.entries.push(if ws.execute {
                    menu.history = Some(project.clone());
                    (
                        ui_format!("Default   {}", "默认   {}", ws.id),
                        Action::Profiles(project),
                    )
                } else {
                    (
                        "Ask an administrator for execution access".into(),
                        Action::Disabled,
                    )
                });
                menu
            }
            Action::Probe(project) => {
                let mut menu = Menu::new(
                    tr("Offline probe (admin)", "离线探测（管理员）"),
                    tr("return to profiles", "返回配置"),
                    tr("No profiles", "没有配置"),
                );
                for report in self.probe(token, &project.id).await? {
                    let guidance = report.remedy.map_or("Ready", |r| r.help());
                    menu.entries.push((
                        format!("{}  {}  {}", report.id, report.login, guidance),
                        Action::Profiles(project.clone()),
                    ));
                }
                menu
            }
            Action::Edit(change) => return Ok(Panel::Edit(change)),
            Action::Save(change) => {
                self.save(token, &change.project.id, &change.edit, &command_id()?)
                    .await?;
                prompts.check().await?;
                self.profile_menu(token, change.project).await?
            }
            Action::Profiles(project) => self.profile_menu(token, project).await?,
            Action::Check(choice) => return Ok(Panel::Create(choice)),
            Action::Create(choice) => {
                let result = self
                    .create(
                        token,
                        &choice.project.workspace_id,
                        &choice.profile,
                        Some((&choice.model, choice.revision)),
                        None,
                        &command_id()?,
                    )
                    .await?;
                let session = result["id"].as_str().ok_or(Error::Protocol)?;
                return Ok(Panel::Room(Room::open(self, token, session).await?));
            }
            Action::Sessions => {
                let mut menu = Menu::new(
                    tr("Sessions", "会话"),
                    tr("reopen", "重新打开"),
                    tr(
                        "No sessions. Press Esc then p to create.",
                        "暂无会话。按 Esc 再按 p 创建。",
                    ),
                );
                let page = self.sessions(token, prompts).await?;
                for row in page["items"].as_array().ok_or(Error::Protocol)? {
                    let sid = row["id"].as_str().ok_or(Error::Protocol)?;
                    let profile = row["profileId"].as_str().unwrap_or("restricted");
                    let title = row["title"].as_str().ok_or(Error::Protocol)?;
                    let label = if row["shared"] == true {
                        tr("Shared view   ", "共享查看   ")
                    } else if row["state"] == "archived" {
                        tr("Archived   ", "已归档   ")
                    } else {
                        ""
                    };
                    menu.entries.push((
                        format!("{label}{sid}   {profile}   {title}"),
                        Action::Attach(sid.into()),
                    ));
                }
                menu
            }
            Action::Attach(session) => {
                return Ok(Panel::Room(Room::open(self, token, &session).await?));
            }
            Action::Disabled => return Err(Error::Denied),
        };
        Ok(Panel::Menu(menu))
    }
}
