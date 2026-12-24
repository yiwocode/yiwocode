//! Keep privileged rows local to this loop. Discard them on any access failure.
use super::{
    Desk, Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Panel, Prompts, Screen, Wire,
    event, screen::wrap, tr,
};
use crate::{
    administration::{
        Change, Directory,
        interactive::{Proposal, identity, scopes},
    },
    presentation::recorded,
    review::safe_json,
};
use serde_json::Value;
use std::time::{Duration, Instant};

struct Browser {
    query: Directory,
    cursor: Option<String>,
    page: Value,
    names: std::collections::BTreeMap<String, String>,
    index: usize,
    grant: Option<(String, u64)>,
    proposal: Option<Proposal>,
    notice: &'static str,
}

impl Browser {
    async fn load(query: Directory, wire: &Wire, token: &str) -> Result<Self, Error> {
        let page = query.page(wire, token, None).await?;
        let names = Self::names(&query, &page, None, wire, token).await?;
        Ok(Self {
            names,
            query,
            page,
            index: 0,
            cursor: None,
            grant: None,
            proposal: None,
            notice: "",
        })
    }

    // The authorized account and membership directories share the user ID ordering.
    // Resolve labels only for this page. Always display the immutable ID as well.
    async fn names(
        query: &Directory,
        page: &Value,
        after: Option<&str>,
        wire: &Wire,
        token: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, Error> {
        let mut names = std::collections::BTreeMap::new();
        if !matches!(query, Directory::Members(_)) {
            return Ok(names);
        }
        let ids: std::collections::BTreeSet<_> = page["items"]
            .as_array()
            .ok_or(Error::Protocol)?
            .iter()
            .filter_map(|r| r["userId"].as_str())
            .collect();
        if ids.is_empty() {
            return Ok(names);
        }
        let mut cursor = after.map(str::to_owned);
        // Bound background reads for sparse memberships in a large directory.
        for _ in 0..4 {
            let users = Directory::Users
                .page(wire, token, cursor.as_deref())
                .await?;
            for user in users["items"].as_array().ok_or(Error::Protocol)? {
                let id = user["userId"].as_str().ok_or(Error::Protocol)?;
                if ids.contains(id) {
                    let name = user["username"].as_str().ok_or(Error::Protocol)?;
                    names.insert(id.to_owned(), super::screen::clean(name));
                }
            }
            cursor = users["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() || names.len() == ids.len() {
                break;
            }
        }
        Ok(names)
    }

    fn current(&self) -> Option<&Value> {
        self.page["items"].get(self.index)
    }

    fn revision(&self) -> Result<u64, Error> {
        self.page["aclRevision"].as_u64().ok_or(Error::Protocol)
    }

    fn member_target(&self) -> Result<(String, u64), Error> {
        match &self.query {
            Directory::Members(project) => Ok((project.clone(), self.revision()?)),
            _ => self.grant.clone().ok_or(Error::Protocol),
        }
    }

    async fn verify(&self, wire: &Wire, token: &str) -> Result<(), Error> {
        if let Some((project, revision)) = &self.grant {
            let members = Directory::Members(project.clone())
                .page(wire, token, None)
                .await?;
            if members["aclRevision"] != *revision {
                return Err(Error::Conflict);
            }
        }
        if matches!(&self.query, Directory::Devices(owner) if owner=="self") {
            // Device lists are audited too. Check the login without generating
            // a list event for every key or idle check.
            wire.request("auth/target", None, Some(token), 204).await?;
        } else if matches!(self.query, Directory::Audit | Directory::Devices(_)) {
            // Each audit query creates a new event. Check the same live admin
            // requirement without shifting the page or polling the audit trail.
            Directory::Users.page(wire, token, None).await?;
        } else if self.query.page(wire, token, self.cursor.as_deref()).await? != self.page {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn current_login(&self) -> bool {
        matches!(self.query, Directory::Devices(_))
            && self.current().is_some_and(|r| r["current"] == true)
    }

    fn details(&self, row: &Value) -> Result<String, Error> {
        let text = |key: &str| row[key].as_str().ok_or(Error::Protocol);
        Ok(match &self.query {
            Directory::Users => ui_format!(
                "Account  {}\nID       {}\nRole     {}{}",
                "账号   {}\n标识   {}\n角色   {}{}",
                super::screen::clean(text("username")?),
                text("userId")?,
                text("role")?,
                if row["disabled"] == true {
                    tr(" · Disabled", " · 已停用")
                } else {
                    ""
                }
            ),
            Directory::Members(_) => ui_format!(
                "Member   {}\nID       {}\nAccess   {}",
                "成员   {}\n标识   {}\n权限   {}",
                self.names
                    .get(text("userId")?)
                    .map(String::as_str)
                    .unwrap_or("—"),
                text("userId")?,
                match text("scope")? {
                    "execute" => tr("Execute", "执行"),
                    "gitWrite" => tr("Write Git", "写 Git"),
                    "executeAndGitWrite" => tr("Execute and write Git", "执行并写 Git"),
                    "view" => tr("Read only", "只读"),
                    _ => return Err(Error::Protocol),
                }
            ),
            Directory::Devices(_) => {
                let current = if row["current"] == true {
                    tr(" · Current login", " · 当前登录")
                } else {
                    ""
                };
                let time = recorded(row["createdAt"].as_u64().ok_or(Error::Protocol)?);
                let expires = recorded(row["expiresAt"].as_u64().ok_or(Error::Protocol)?);
                ui_format!(
                    "Device   {}{}\nID       {}\nLogin    {}\nCreated  {time}\nExpires  {expires}",
                    "设备    {}{}\n标识    {}\n登录    {}\n创建于  {time}\n到期    {expires}",
                    super::screen::clean(text("clientKind")?),
                    current,
                    text("deviceId")?,
                    text("loginId")?
                )
            }
            _ => safe_json(row, false)?,
        })
    }

    fn draw(&self, wire: &Wire, project_name: Option<&str>) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        let width = frame.width.max(2);
        let (title, keys) = match &self.query {
            Directory::Users if self.grant.is_some() => (
                tr("Grant access", "授予权限"),
                tr(
                    "1 view  2 execute  3 gitWrite  4 executeAndGitWrite",
                    "1 查看  2 执行  3 写 Git  4 执行及写 Git",
                ),
            ),
            Directory::Users => (tr("Accounts", "账号"), tr("d devices", "d 设备")),
            Directory::Devices(owner) if project_name.is_some() && owner == "self" => (
                tr("My devices", "我的设备"),
                tr("x revoke  Tab project members", "x 撤销  Tab 项目成员"),
            ),
            Directory::Devices(_) => (tr("Devices", "设备"), tr("x revoke", "x 撤销")),
            Directory::Members(_) => (
                tr("Project members", "项目成员"),
                tr(
                    "g grant  x remove  Tab my devices",
                    "g 授权  x 移除  Tab 我的设备",
                ),
            ),
            Directory::Audit => (tr("Audit", "审计"), ""),
        };
        frame.title = title.into();
        wrap(&mut frame.rows, &identity(wire), width);
        if let Some(name) = project_name
            && (self.grant.is_some() || matches!(self.query, Directory::Members(_)))
        {
            wrap(&mut frame.rows, name, width);
        }
        if let Some(proposal) = &self.proposal {
            if let Some(row) = self.current()
                && (self.grant.is_some() || matches!(self.query, Directory::Members(_)))
            {
                for line in self.details(row)?.lines() {
                    wrap(&mut frame.rows, line, width);
                }
            }
            if self.current_login() {
                wrap(
                    &mut frame.rows,
                    tr(
                        "Current login. You will be disconnected.",
                        "当前登录将断开。",
                    ),
                    width,
                );
            }
            for line in proposal.summary()?.lines() {
                wrap(&mut frame.rows, line, width);
            }
        } else {
            if !self.notice.is_empty() {
                frame.rows.push(self.notice.into());
            }
            if let Directory::Devices(owner) = &self.query {
                wrap(
                    &mut frame.rows,
                    &ui_format!("Owner {owner}", "账号 {owner}"),
                    width,
                );
            }
            if self.grant.is_some() || matches!(self.query, Directory::Members(_)) {
                let (project, revision) = self.member_target()?;
                wrap(
                    &mut frame.rows,
                    &ui_format!(
                        "Project {project}   ACL {revision}",
                        "项目 {project}   授权版本 {revision}"
                    ),
                    width,
                );
            }
            if let Some(row) = self.current() {
                let count = self.page["items"].as_array().ok_or(Error::Protocol)?.len();
                frame.rows.push(format!("{} / {count}", self.index + 1));
                for line in self.details(row)?.lines() {
                    wrap(&mut frame.rows, line, width);
                }
            } else {
                frame.rows.push(tr("No records", "暂无记录").into());
            }
        }
        let fits = frame.width >= 24 && frame.rows.len() <= frame.height;
        frame.keys = if !fits {
            tr("Enlarge terminal", "请放大终端").into()
        } else if self.proposal.is_some() {
            tr("y confirm change   Esc cancel", "y 确认变更   Esc 取消").into()
        } else {
            let next = if self.page.get("nextCursor").is_some() {
                tr("  n next page", "  n 下一页")
            } else {
                ""
            };
            ui_format!(
                "{keys}   j/k move{next}   Esc back",
                "{keys}   j/k 移动{next}   Esc 返回"
            )
        };
        frame.draw_setup()?;
        Ok(fits && (self.proposal.is_none() || !event::poll(Duration::ZERO)?))
    }

    fn propose(&self, key: Key) -> Result<Option<Proposal>, Error> {
        let Some(row) = self.current() else {
            return Ok(None);
        };
        let field = |name: &str| row[name].as_str().map(str::to_owned).ok_or(Error::Protocol);
        let change = match (&self.query, key) {
            (Directory::Devices(owner), Key::Char('x')) => Change::Revoke {
                owner: owner.clone(),
                login: field("loginId")?,
            },
            (Directory::Members(project), Key::Char('x')) => Change::Member {
                project: project.clone(),
                revision: self.revision()?,
                user: field("userId")?,
                scope: None,
            },
            (Directory::Users, Key::Char(c @ '1'..='4')) if self.grant.is_some() => {
                let (project, revision) = self.member_target()?;
                let scope = scopes()
                    .get((c as usize) - ('1' as usize))
                    .copied()
                    .ok_or(Error::Protocol)?;
                Change::Member {
                    project,
                    revision,
                    user: field("userId")?,
                    scope: Some(scope.into()),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(Proposal::new(change)?))
    }

    async fn browse(&mut self, key: Key, wire: &Wire, token: &str) -> Result<(), Error> {
        self.notice = "";
        match key {
            Key::Char('j') | Key::Down if self.page["items"].get(self.index + 1).is_some() => {
                self.index += 1
            }
            Key::Char('k') | Key::Up => self.index = self.index.saturating_sub(1),
            Key::Char('n') => {
                if let Some(next) = self.page["nextCursor"].as_str() {
                    let page = self.query.page(wire, token, Some(next)).await?;
                    if page["aclRevision"] != self.page["aclRevision"] {
                        return Err(Error::Conflict);
                    }
                    self.names = Self::names(&self.query, &page, Some(next), wire, token).await?;
                    self.cursor = Some(next.into());
                    self.page = page;
                    self.index = 0;
                }
            }
            Key::Char('d') if matches!(self.query, Directory::Users) && self.grant.is_none() => {
                if let Some(user) = self.current().and_then(|r| r["userId"].as_str()) {
                    *self = Self::load(Directory::Devices(user.into()), wire, token).await?;
                }
            }
            Key::Char('g') if matches!(self.query, Directory::Members(_)) => {
                let target = self.member_target()?;
                *self = Self::load(Directory::Users, wire, token).await?;
                self.grant = Some(target);
            }
            _ => self.proposal = self.propose(key)?,
        }
        Ok(())
    }
}

impl Desk {
    pub(super) fn admin_scope(&self, key: Key) -> Option<Directory> {
        match (&self.panel, key) {
            (Panel::Home, Key::Char('u')) => Some(Directory::Users),
            (Panel::Home, Key::Char('b')) => Some(Directory::Devices("self".into())),
            (Panel::Home, Key::Char('i')) => Some(Directory::Audit),
            (Panel::Projects(menu), Key::Char('m')) => {
                Some(Directory::Members(menu.review_target()?.0))
            }
            _ => None,
        }
    }

    pub(super) async fn administer(
        &mut self,
        query: Directory,
        screen: &Screen,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let project = match &query {
            Directory::Members(id) => Some(id.clone()),
            _ => None,
        };
        let mut view = Browser::load(query, &wire, token).await?;
        let project_name = if let Some(id) = &project {
            Some(
                crate::projects::list(&wire, token, prompts)
                    .await?
                    .into_iter()
                    .find(|item| item.id == *id)
                    .map(|item| super::screen::clean(&item.name))
                    .ok_or(Error::Conflict)?,
            )
        } else {
            None
        };
        let mut due = Instant::now() + Duration::from_secs(2);
        loop {
            let ready = view.draw(&wire, project_name.as_deref())?;
            while !event::poll(Duration::ZERO)? {
                prompts.check().await?;
                if Instant::now() >= due {
                    view.verify(&wire, token).await?;
                    due = Instant::now() + Duration::from_secs(2);
                }
                tokio::time::sleep(Duration::from_millis(24)).await;
            }
            let input = event::read()?;
            prompts.check().await?;
            // Local exit must still work when authority or connectivity is lost.
            if let Event::Key(k) = &input
                && k.kind == KeyEventKind::Press
                && (k.code == Key::Char('q') && k.modifiers.is_empty()
                    || k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
            {
                return Ok(true);
            }
            view.verify(&wire, token).await?;
            let Event::Key(k) = input else { continue };
            if k.kind != KeyEventKind::Press || !k.modifiers.is_empty() {
                continue;
            }
            match k.code {
                Key::Tab if ready && view.proposal.is_none() && view.grant.is_none() => {
                    if let Some(project) = &project {
                        let target = match &view.query {
                            Directory::Members(_) => Directory::Devices("self".into()),
                            Directory::Devices(owner) if owner == "self" => {
                                Directory::Members(project.clone())
                            }
                            _ => continue,
                        };
                        view = Browser::load(target, &wire, token).await?;
                    }
                }
                Key::Esc if view.grant.is_some() => {
                    view = Browser::load(Directory::Members(view.member_target()?.0), &wire, token)
                        .await?;
                }
                Key::Esc if view.proposal.is_some() => view.proposal = None,
                Key::Esc => return Ok(false),
                Key::Char('y') if ready && view.proposal.is_some() => {
                    let proposal = view.proposal.take().ok_or(Error::Protocol)?;
                    let destination = match &view.query {
                        Directory::Devices(owner) => Directory::Devices(owner.clone()),
                        _ => Directory::Members(view.member_target()?.0),
                    };
                    screen.prompt()?;
                    proposal.submit(&wire, token, prompts).await?;
                    if view.current_login() {
                        session.clear();
                        self.panel = Panel::Services;
                        self.notice = tr(
                            "Login revoked. Sign in again.",
                            "已撤销本次登录。请重新登录。",
                        )
                        .into();
                        return Ok(false);
                    }
                    view = Browser::load(destination, &wire, token).await?;
                    view.notice = tr("Change saved", "变更已保存");
                }
                key if ready && view.proposal.is_none() => view.browse(key, &wire, token).await?,
                _ => (),
            }
        }
    }
}
