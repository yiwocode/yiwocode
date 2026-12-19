//! Menus hold public identities only. Reopen a server-stored session by ID
//! with fresh authorization. A failed attach never falls back to creation.
use super::{Desk, Error, Frame, Key, Panel, Prompts, Wire};
use crate::sessions::{id, key};
use serde::Deserialize;
use serde_json::Value;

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

#[derive(Deserialize)]
struct Profile {
    id: String,
    available: bool,
    models: Vec<String>,
    remedy: Option<String>,
    fixture: bool,
}

pub(super) struct Choice {
    project: Project,
    profile: String,
    model: String,
    fixture: bool,
}

impl Choice {
    fn confirm(&self, frame: &mut Frame) -> bool {
        frame.title = "Create private session".into();
        frame.rows = vec![
            format!("Project    {}", self.project.id),
            format!("Workspace  {}", self.project.workspace_id),
            format!("Profile    {}", self.profile),
            format!("Model      {}", self.model),
        ];
        if self.fixture {
            frame.rows.push("Offline test fixture".into());
        }
        let fits =
            frame.rows.len() <= frame.height && frame.rows.iter().all(|s| s.len() <= frame.width);
        frame.keys = if fits {
            " y create private   Esc home "
        } else {
            " Enlarge terminal "
        }
        .into();
        fits
    }
}

pub(super) enum Action {
    Projects,
    Workspace(Project),
    Profiles(Project),
    Check(Choice),
    Create(Choice),
    Sessions,
    Attach(String, String),
    Disabled,
}

pub(super) struct Menu {
    title: &'static str,
    keys: &'static str,
    empty: &'static str,
    entries: Vec<(String, Action)>,
    index: usize,
}

impl Menu {
    fn new(title: &'static str, keys: &'static str, empty: &'static str) -> Self {
        Self {
            title,
            keys,
            empty,
            entries: Vec::new(),
            index: 0,
        }
    }
    fn render(&self, frame: &mut Frame) {
        frame.title = self.title.into();
        frame.keys = format!(" j/k move   Enter {}   Esc home ", self.keys);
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

pub(super) struct Room {
    pub profile: String,
    pub snapshot: Value,
}

impl Desk {
    pub(super) fn navigation(&self, frame: &mut Frame) -> bool {
        match &self.panel {
            Panel::Menu(menu) => menu.render(frame),
            Panel::Create(choice) => return choice.confirm(frame),
            Panel::Room(room) => {
                frame.title = "Session".into();
                frame.rows.push(format!(
                    "Session   {}",
                    room.snapshot["sessionId"].as_str().unwrap_or_default()
                ));
                frame.rows.push(format!("Profile   {}", room.profile));
                frame
                    .rows
                    .push(format!("Through   {}", room.snapshot["throughSeq"]));
                frame.keys = " Esc home   q disconnect ".into();
            }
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
            (Panel::Create(_), Key::Char('y')) if confirmed => {
                let Panel::Create(choice) = std::mem::replace(&mut self.panel, Panel::Home) else {
                    return Err(Error::Conflict);
                };
                Action::Create(choice)
            }
            _ => return Ok(()),
        };
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        self.panel = wire.open_panel(action, token, prompts).await?;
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
            "Projects",
            "project",
            "No projects. Ask an administrator for access.",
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

    async fn open_panel(
        &self,
        action: Action,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<Panel, Error> {
        let menu = match action {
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
                let mut menu = Menu::new("Workspace", "workspace", "No workspace");
                menu.entries.push(if ws.execute {
                    (format!("Default   {}", ws.id), Action::Profiles(project))
                } else {
                    (
                        "Ask an administrator for execution access".into(),
                        Action::Disabled,
                    )
                });
                menu
            }
            Action::Profiles(project) => {
                let page: Page<Profile> = self
                    .menu_data(token, &format!("projects/{}/profiles", project.id))
                    .await?;
                if page.next_cursor.is_some() || page.items.len() > 100 {
                    return Err(Error::Protocol);
                }
                let mut menu = Menu::new(
                    "Profile and model",
                    "profile",
                    "Ask an administrator to configure a model.",
                );
                for p in page.items {
                    if !key(&p.id) {
                        return Err(Error::Protocol);
                    }
                    if !p.available || p.models.is_empty() {
                        menu.entries.push((
                            format!(
                                "{}   Unavailable   {}",
                                p.id,
                                p.remedy.as_deref().unwrap_or("Configure a model on host")
                            ),
                            Action::Disabled,
                        ));
                        continue;
                    }
                    // v1 creation accepts a profile with exactly one pinned model.
                    let [model] = p.models.as_slice() else {
                        return Err(Error::Protocol);
                    };
                    if !key(model) {
                        return Err(Error::Protocol);
                    }
                    let label = format!(
                        "{}   {}{}",
                        p.id,
                        model,
                        if p.fixture { "   (fixture)" } else { "" }
                    );
                    menu.entries.push((
                        label,
                        Action::Check(Choice {
                            project: project.clone(),
                            profile: p.id,
                            model: model.clone(),
                            fixture: p.fixture,
                        }),
                    ));
                }
                menu
            }
            Action::Check(choice) => return Ok(Panel::Create(choice)),
            Action::Create(choice) => {
                let result = self
                    .create(
                        token,
                        &choice.project.workspace_id,
                        &choice.profile,
                        &command_id()?,
                    )
                    .await?;
                if result["model"] != choice.model {
                    return Err(Error::Conflict);
                }
                let session = result["id"].as_str().ok_or(Error::Protocol)?;
                let snapshot = self.attach(token, session, prompts).await?;
                return Ok(Panel::Room(Room {
                    profile: choice.profile,
                    snapshot,
                }));
            }
            Action::Sessions => {
                let mut menu = Menu::new(
                    "Sessions",
                    "reopen",
                    "No sessions. Press Esc then p to create.",
                );
                let page = self.sessions(token, prompts).await?;
                for row in page["items"].as_array().ok_or(Error::Protocol)? {
                    let sid = row["id"].as_str().ok_or(Error::Protocol)?;
                    let profile = row["profileId"].as_str().unwrap_or("restricted");
                    let title = row["title"].as_str().ok_or(Error::Protocol)?;
                    menu.entries.push((
                        format!("{sid}   {profile}   {title}"),
                        Action::Attach(sid.into(), profile.into()),
                    ));
                }
                menu
            }
            Action::Attach(session, profile) => {
                let snapshot = self.attach(token, &session, prompts).await?;
                return Ok(Panel::Room(Room { profile, snapshot }));
            }
            Action::Disabled => return Err(Error::Denied),
        };
        Ok(Panel::Menu(menu))
    }
}
