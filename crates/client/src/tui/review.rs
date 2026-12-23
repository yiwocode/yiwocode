//! Modal, read-only file review. The underlying menu or session keeps its focus.
mod view;
use super::{Desk, Error, Key, Panel, Prompts, Wire};
use crate::{
    review::{Page, Query},
    sessions::id,
};
use crossterm::event::{self, Event, KeyEventKind, KeyModifiers};
use serde::Deserialize;
use std::time::{Duration, Instant};
use yiwocode_protocol::{VERSION, http};

pub(super) enum Scope {
    Project { project: String, workspace: String },
    Session(String),
}
impl Scope {
    pub(super) async fn resolve(&self, wire: &Wire, token: &str) -> Result<String, Error> {
        match self {
            Self::Project { project, workspace } => {
                #[derive(Deserialize)]
                struct Access {
                    items: Vec<Space>,
                }
                #[derive(Deserialize)]
                struct Space {
                    id: String,
                    default: bool,
                }
                let raw = wire
                    .request(
                        &format!("projects/{project}/workspaces"),
                        None,
                        Some(token),
                        200,
                    )
                    .await?;
                let access: Access = http::decode(VERSION, &raw)?;
                if !access.items.iter().any(|w| w.default && w.id == *workspace) {
                    return Err(Error::Denied);
                }
                Ok(workspace.clone())
            }
            Self::Session(session) => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Detail {
                    id: String,
                    workspace_id: String,
                    profile_id: String,
                    #[serde(default)]
                    shared: bool,
                }
                let raw = wire
                    .request(&format!("sessions/{session}"), None, Some(token), 200)
                    .await?;
                let detail: Detail = http::decode(VERSION, &raw)?;
                if detail.id != *session
                    || detail.shared
                    || detail.profile_id.is_empty()
                    || !id(&detail.workspace_id)
                {
                    return Err(Error::Denied);
                }
                Ok(detail.workspace_id)
            }
        }
    }
}
struct Access<'a> {
    wire: &'a Wire,
    token: &'a str,
    scope: Scope,
    workspace: String,
}
impl Access<'_> {
    async fn verify(&self) -> Result<(), Error> {
        if self.scope.resolve(self.wire, self.token).await? != self.workspace {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    async fn load(&self, query: &Query) -> Result<Page, Error> {
        let target = if matches!(query, Query::Changes { .. }) {
            let Scope::Session(s) = &self.scope else {
                return Err(Error::Denied);
            };
            s
        } else {
            &self.workspace
        };
        let page = query.load(self.wire, self.token, target).await?;
        self.verify().await?;
        Ok(page)
    }
}

impl Desk {
    pub(super) fn review_scope(&self) -> Option<Scope> {
        match &self.panel {
            Panel::ReadOnly(row, _) => Some(Scope::Project {
                project: row.id.clone(),
                workspace: row.workspace_id.clone(),
            }),
            Panel::Projects(menu) => menu
                .review_target()
                .map(|(project, workspace)| Scope::Project { project, workspace }),
            Panel::Room(room) if room.can_review_files() => {
                Some(Scope::Session(room.id().to_owned()))
            }
            _ => None,
        }
    }
    pub(super) async fn review_files(
        &mut self,
        scope: Scope,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        self.review_workspace(scope, false, prompts).await
    }
    pub(super) async fn review_workspace(
        &mut self,
        scope: Scope,
        diff: bool,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let workspace = scope.resolve(&wire, token).await?;
        let access = Access {
            wire: &wire,
            token,
            scope,
            workspace,
        };
        let mut position = Position::new(if diff {
            Query::Status {}
        } else {
            Query::root()
        });
        let mut page = access.load(&position.query).await?;
        let mut history = Vec::new();
        let root = match &self.panel {
            Panel::Room(room) => room
                .snapshot()
                .binding
                .root
                .as_ref()
                .map(|root| root.as_str().to_owned()),
            _ => None,
        };
        let mut branch = match &page {
            Page::Status(status) => status.branch.clone(),
            _ => None,
        };
        if diff
            && let Panel::Room(room) = &mut self.panel
            && let Some((query, index, column)) = room.review_position().take()
            && let (Page::Status(status), Query::Diff { revision, .. }) = (&page, &query)
            && status.revision == *revision
        {
            match access.load(&query).await {
                Ok(restored) => {
                    history.push(position);
                    position = Position::new(query);
                    position.index = index.min(count(&restored).saturating_sub(1));
                    position.column = column;
                    page = restored;
                }
                Err(Error::Conflict | Error::Status(400 | 422)) => access.verify().await?,
                Err(e) => return Err(e),
            }
        }
        let mut search = None;
        let mut next = Instant::now() + Duration::from_secs(1);
        let mut notice = None;
        loop {
            prompts.check().await?;
            let height = position.render(
                &page,
                search.as_deref(),
                notice,
                matches!(access.scope, Scope::Session(_)),
                root.as_deref(),
                branch.as_deref(),
            )?;
            loop {
                prompts.check().await?;
                if Instant::now() >= next {
                    access.verify().await?;
                    next = Instant::now() + Duration::from_secs(1);
                }
                if event::poll(Duration::ZERO)? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(24)).await;
            }
            let event = event::read()?;
            let key = match event {
                Event::Paste(s) => {
                    if let Some(text) = &mut search {
                        append(text, &s);
                    }
                    continue;
                }
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    if k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                        return Ok(true);
                    }
                    if k.modifiers
                        .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL)
                    {
                        continue;
                    }
                    k.code
                }
                _ => continue,
            };
            notice = None;
            let mut back = false;
            let request = if let Some(text) = &mut search {
                match key {
                    Key::Esc => {
                        search = None;
                        continue;
                    }
                    Key::Backspace => {
                        text.pop();
                        continue;
                    }
                    Key::Char(c) => {
                        append(text, c.encode_utf8(&mut [0; 4]));
                        continue;
                    }
                    Key::Enter if !text.is_empty() => Query::Search {
                        path: position.folder(),
                        q: search.take().ok_or(Error::Protocol)?,
                        cursor: None,
                    },
                    _ => continue,
                }
            } else {
                match key {
                    Key::Esc => {
                        if let Panel::Room(room) = &mut self.panel
                            && matches!(position.query, Query::Diff { .. })
                        {
                            *room.review_position() =
                                Some((position.query, position.index, position.column));
                        }
                        return Ok(false);
                    }
                    Key::Char('q') => return Ok(true),
                    Key::Char('/') => {
                        search = Some(String::new());
                        continue;
                    }
                    Key::Char('0') => {
                        history.clear();
                        Query::root()
                    }
                    Key::Char('g') => Query::Status {},
                    Key::Char('c') if matches!(access.scope, Scope::Session(_)) => {
                        Query::Changes { cursor: None }
                    }
                    Key::Backspace => {
                        let Some(previous) = history.pop() else {
                            continue;
                        };
                        position = previous;
                        back = true;
                        position.query.clone()
                    }
                    _ => {
                        let Some(query) = position.navigate(&page, key, height) else {
                            continue;
                        };
                        query
                    }
                }
            };
            match access.load(&request).await {
                Ok(loaded) => {
                    if !back {
                        if history.len() == 64 {
                            history.remove(0);
                        }
                        history.push(position);
                        position = Position::new(request);
                    }
                    if let Page::Status(status) = &loaded {
                        branch.clone_from(&status.branch);
                    }
                    page = loaded;
                    position.index = position.index.min(count(&page).saturating_sub(1));
                    position.anchor = None;
                    next = Instant::now() + Duration::from_secs(1);
                }
                Err(Error::Status(400 | 422) | Error::Conflict) if !back => {
                    access.verify().await?;
                    notice = Some("Unavailable or changed. Reload.");
                }
                Err(e) => return Err(e),
            }
        }
    }
}
fn append(text: &mut String, part: &str) {
    if text.len() + part.len() <= 256 && !part.chars().any(char::is_control) {
        text.push_str(part)
    }
}
struct Position {
    query: Query,
    index: usize,
    column: usize,
    anchor: Option<usize>,
}
fn count(page: &Page) -> usize {
    match page {
        Page::Tree(list) => list.items.len(),
        Page::Search(list) => list.items.len(),
        Page::Changes(list) => list.items.len(),
        Page::Status(status) => status.staged.len() + status.changes.len(),
        _ => view::content(page).map_or(1, |s| s.lines().count().max(1)),
    }
}
impl Position {
    fn new(query: Query) -> Self {
        Self {
            query,
            index: 0,
            column: 0,
            anchor: None,
        }
    }
    fn folder(&self) -> String {
        match &self.query {
            Query::Tree { path, .. } | Query::Search { path, .. } => path.clone(),
            Query::Read { path, .. } | Query::Diff { path, .. } => path
                .rsplit_once('/')
                .map(|(folder, _)| folder.to_owned())
                .unwrap_or_default(),
            _ => String::new(),
        }
    }
    fn navigate(&mut self, page: &Page, key: Key, height: usize) -> Option<Query> {
        let last = count(page).saturating_sub(1);
        match key {
            Key::Down | Key::Char('j') => self.index = (self.index + 1).min(last),
            Key::Up | Key::Char('k') => self.index = self.index.saturating_sub(1),
            Key::PageDown => self.index = (self.index + height).min(last),
            Key::PageUp => self.index = self.index.saturating_sub(height),
            Key::End => self.index = last,
            Key::Home => self.index = 0,
            Key::Right | Key::Char('l') => self.column = (self.column + 8).min(1024 * 1024),
            Key::Left | Key::Char('h') => self.column = self.column.saturating_sub(8),
            Key::Char('v') if view::content(page).is_some() => {
                self.anchor = if self.anchor.is_some() {
                    None
                } else {
                    Some(self.index)
                }
            }
            Key::Char('n') => return self.next(page),
            Key::Enter => return self.open(page),
            _ => (),
        }
        None
    }
    fn next(&self, page: &Page) -> Option<Query> {
        use crate::review::File;
        Some(match (&self.query, page) {
            (Query::Tree { path, .. }, Page::Tree(list)) => Query::Tree {
                path: path.clone(),
                cursor: Some(list.next_cursor.clone()?),
            },
            (Query::Search { path, q, .. }, Page::Search(list)) => Query::Search {
                path: path.clone(),
                q: q.clone(),
                cursor: Some(list.next_cursor.clone()?),
            },
            (Query::Changes { .. }, Page::Changes(list)) => Query::Changes {
                cursor: Some(list.next_cursor.clone()?),
            },
            (
                Query::Read { path, .. },
                Page::File(File::Text {
                    next_offset: Some(offset),
                    ..
                }),
            ) => Query::Read {
                path: path.clone(),
                offset: *offset,
            },
            _ => return None,
        })
    }
    fn open(&self, page: &Page) -> Option<Query> {
        Some(match page {
            Page::Tree(list) => {
                let item = list.items.get(self.index)?;
                let mut path = self.folder();
                if !path.is_empty() {
                    path.push('/')
                }
                path.push_str(&item.name);
                if item.kind == "directory" {
                    Query::Tree { path, cursor: None }
                } else {
                    Query::Read { path, offset: 0 }
                }
            }
            Page::Search(list) => {
                let item = list.items.get(self.index)?;
                Query::Read {
                    path: item.path.clone(),
                    offset: item.offset,
                }
            }
            Page::Changes(list) => Query::Read {
                path: list.items.get(self.index)?.path.clone(),
                offset: 0,
            },
            Page::Status(status) => {
                let (item, scope) = if let Some(item) = status.staged.get(self.index) {
                    (item, "staged")
                } else {
                    (
                        status
                            .changes
                            .get(self.index.checked_sub(status.staged.len())?)?,
                        "worktree",
                    )
                };
                Query::Diff {
                    path: item.path.clone(),
                    scope: scope.into(),
                    revision: status.revision,
                }
            }
            _ => return None,
        })
    }
}
