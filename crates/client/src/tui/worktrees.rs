//! Project-scoped workspace navigation. Switching always opens a separate room.
mod view;

use super::{
    Agent, Desk, Error, Event, Key, KeyEventKind, KeyModifiers, Panel, Prompts, Wire,
    git::Outcome,
    navigation::Workspace,
    setup::{self, Setup},
    switcher, tr,
};
use crate::tui::event;
use crate::{
    git::{self, Plan, Target},
    projects::{self, Project},
    review::{Page, Query},
    sessions::Summary,
};
use serde::Deserialize;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Branch {
    branch: String,
    expected_oid: String,
    busy: bool,
}

async fn local_branches(wire: &Wire, token: &str, root: &str) -> Result<Vec<Branch>, Error> {
    #[derive(Deserialize)]
    struct Branches {
        items: Vec<Branch>,
    }
    let path = format!("workspaces/{}/git/branches", root);
    let raw = wire.request(&path, None, Some(token), 200).await?;
    let Branches { items } = yiwocode_protocol::http::decode(1, &raw)?;
    if items.len() > 256
        || items.iter().enumerate().any(|(i, b)| {
            !git::branch(&b.branch)
                || !git::hash(&b.expected_oid, 40)
                || items[..i].iter().any(|old| old.branch == b.branch)
        })
    {
        return Err(Error::Protocol);
    }
    Ok(items)
}

struct Observation {
    branch: Option<String>,
    head: Option<String>,
    dirty: bool,
    revision: u64,
}

async fn status(wire: &Wire, token: &str, id: &str) -> Result<Option<Observation>, Error> {
    match (Query::Status {}).load(wire, token, id).await {
        Ok(Page::Status(s)) => Ok(Some(Observation {
            branch: s.branch,
            head: s.head,
            revision: s.revision,
            dirty: !s.staged.is_empty() || !s.changes.is_empty(),
        })),
        Ok(_) => Err(Error::Protocol),
        Err(Error::Status(400 | 404 | 422) | Error::Conflict | Error::RateLimited) => Ok(None),
        Err(e) => Err(e),
    }
}

enum View {
    Trees,
    Sessions(usize),
    Branches(Vec<Branch>, usize),
    Name(String),
    Rename(String),
}

struct Picker {
    project: Project,
    trees: Vec<Workspace>,
    sessions: Vec<Summary>,
    selected: usize,
    observed: Vec<Option<Observation>>,
    view: View,
    notice: String,
    from_room: bool,
}

enum Choice {
    Stay,
    Leave,
    Setup,
    Open(String),
    Review(Plan),
}

impl Picker {
    fn current(&self) -> &Workspace {
        // Refresh rejects an absent selection before replacing the list.
        &self.trees[self.selected]
    }

    fn sessions(&self) -> impl Iterator<Item = &Summary> {
        self.sessions.iter().filter(|s| {
            s.workspace_id == self.current().id
                && s.editable()
                && s.profile_id
                    .as_deref()
                    .and_then(Agent::for_profile)
                    .is_some()
        })
    }

    async fn refresh(&mut self, wire: &Wire, token: &str, selected: &str) -> Result<(), Error> {
        let trees = wire.workspaces(token, &self.project).await?;
        let index = trees
            .iter()
            .position(|t| t.id == selected)
            .ok_or(Error::Missing)?;
        let mut observed: Vec<_> = (0..trees.len()).map(|_| None).collect();
        // The current directory and project HEAD drive the actions. Limit
        // optional off-screen status checks so a large project remains usable.
        observed[index] = status(wire, token, &trees[index].id).await?;
        if index != 0 {
            observed[0] = status(wire, token, &trees[0].id).await?;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        for i in (1..trees.len()).filter(|i| *i != index).take(6) {
            let Ok(result) =
                tokio::time::timeout_at(deadline, status(wire, token, &trees[i].id)).await
            else {
                break;
            };
            observed[i] = result?;
        }
        self.selected = index;
        self.trees = trees;
        self.observed = observed;
        self.view = View::Trees;
        Ok(())
    }

    async fn branches(
        &mut self,
        wire: &Wire,
        token: &str,
        select: Option<&str>,
    ) -> Result<(), Error> {
        let mut items = match local_branches(wire, token, &self.project.workspace_id).await {
            Err(Error::RateLimited) => {
                self.view = View::Trees;
                self.notice = if select.is_some() {
                    tr(
                        "Branch created. Git busy. Press n to reload branches.",
                        "分支已创建。Git 繁忙，按 n 重新加载分支。",
                    )
                } else {
                    tr(
                        "Git busy. Press n to reload branches.",
                        "Git 繁忙，按 n 重新加载分支。",
                    )
                }
                .into();
                return Ok(());
            }
            other => other?,
        };
        items.retain(|b| !b.busy);
        let index = match select {
            Some(branch) => {
                items
                    .iter()
                    .position(|b| b.branch == branch)
                    .ok_or(Error::Conflict)?
                    + 1
            }
            None => 0,
        };
        self.view = View::Branches(items, index);
        if select.is_some() {
            self.notice = tr(
                "Branch created. Enter reviews the new worktree.",
                "分支已创建。按 Enter 预览新工作树。",
            )
            .into();
        }
        Ok(())
    }

    async fn input(&mut self, wire: &Wire, token: &str, event: &Event) -> Result<Choice, Error> {
        if let View::Name(name) | View::Rename(name) = &mut self.view
            && setup::edit(name, event, 128)
        {
            self.notice.clear();
            return Ok(Choice::Stay);
        }
        let Event::Key(k) = event else {
            return Ok(Choice::Stay);
        };
        if k.kind != KeyEventKind::Press || !k.modifiers.is_empty() {
            return Ok(Choice::Stay);
        }
        self.notice.clear();
        let key = k.code;
        if key == Key::Esc {
            if matches!(self.view, View::Trees) {
                return Ok(Choice::Leave);
            }
            self.view = View::Trees;
            return Ok(Choice::Stay);
        }
        let step = |i: usize, len: usize| match key {
            Key::Down | Key::Char('j') => (i + 1).min(len.saturating_sub(1)),
            Key::Up | Key::Char('k') => i.saturating_sub(1),
            _ => i,
        };
        let count = self.sessions().count();
        match &mut self.view {
            View::Trees => {
                let index = step(self.selected, self.trees.len());
                if self.selected != index || key == Key::Char('f') {
                    let id = self.trees[index].id.clone();
                    if key == Key::Char('f') {
                        self.refresh(wire, token, &id).await?;
                    } else {
                        self.selected = index;
                        self.observed[index] = status(wire, token, &id).await?;
                    }
                    return Ok(Choice::Stay);
                }
                if matches!(key, Key::Char('r' | 'b'))
                    && !self.current().default
                    && self.current().git_write
                {
                    let id = self.current().id.clone();
                    self.trees[index] = wire.workspace(token, &self.project, &id).await?;
                    self.observed[index] = status(wire, token, &id).await?;
                }
                let ws = self.current();
                let observed = self.observed[self.selected].as_ref();
                match key {
                    Key::Enter if self.from_room && count > 0 => {
                        if count == 1 {
                            return self.open(0);
                        }
                        self.view = View::Sessions(0);
                    }
                    Key::Enter | Key::Char('s') if !ws.default && observed.is_none() => {
                        self.notice = tr(
                            "Worktree unavailable. Check the directory or refresh.",
                            "工作树不可用，请核对目录或刷新。",
                        )
                        .into();
                    }
                    Key::Enter | Key::Char('s') if ws.execute => return Ok(Choice::Setup),
                    Key::Char('n') if self.trees[0].git_write && self.observed[0].is_some() => {
                        self.branches(wire, token, None).await?;
                    }
                    Key::Char('r' | 'b') if !ws.default && ws.git_write => {
                        if ws.busy != Some(false) || count > 0 {
                            self.notice = tr(
                                "In use. Keep this tree while a session is linked.",
                                "已占用。有关联会话，不能改名或移除。",
                            )
                            .into();
                        } else if observed.is_none_or(|s| {
                            s.dirty || s.head != ws.expected_oid || s.branch != ws.branch
                        }) {
                            self.notice = tr(
                                "Changed or unavailable. Check files and branch, then refresh.",
                                "有改动或不可用。请核对文件和分支后刷新。",
                            )
                            .into();
                        } else if key == Key::Char('b') {
                            self.view = View::Rename(String::new());
                        } else {
                            return Ok(Choice::Review(Plan::WorktreeRemove {
                                workspace_id: ws.id.clone(),
                                branch: ws.branch.clone().ok_or(Error::Protocol)?,
                                expected_oid: ws.expected_oid.clone().ok_or(Error::Protocol)?,
                            }));
                        }
                    }
                    _ => (),
                }
            }
            View::Sessions(index) => {
                *index = step(*index, count);
                if key == Key::Enter {
                    let i = *index;
                    return self.open(i);
                }
                if key == Key::Char('s') {
                    return Ok(Choice::Setup);
                }
            }
            View::Branches(rows, index) => {
                *index = step(*index, rows.len() + 1);
                if key == Key::Enter {
                    if *index == 0 {
                        self.view = View::Name(String::new());
                    } else {
                        let b = &rows[*index - 1];
                        return Ok(Choice::Review(Plan::WorktreeCreate {
                            branch: b.branch.clone(),
                            expected_oid: b.expected_oid.clone(),
                        }));
                    }
                }
            }
            View::Rename(name) if key == Key::Enter => {
                let ws = &self.trees[self.selected];
                let branch = ws.branch.as_deref().ok_or(Error::Protocol)?;
                if !git::branch(name) || name.eq_ignore_ascii_case(branch) {
                    self.notice = tr(
                        "Enter a different local branch name.",
                        "请输入不同的本地分支名。",
                    )
                    .into();
                } else if ws.busy != Some(false) || count > 0 || !ws.git_write {
                    self.notice = tr(
                        "In use or access changed. Refresh the list.",
                        "已占用或权限已变化，请刷新列表。",
                    )
                    .into();
                } else {
                    let rows = match local_branches(wire, token, &self.project.workspace_id).await {
                        Err(Error::RateLimited) => {
                            self.notice = tr(
                                "Git busy. Press Enter to check again.",
                                "Git 繁忙。按 Enter 再次核对。",
                            )
                            .into();
                            return Ok(Choice::Stay);
                        }
                        other => other?,
                    };
                    let proposed = format!("{name}/").to_ascii_lowercase();
                    if rows.iter().any(|row| {
                        let existing = format!("{}/", row.branch).to_ascii_lowercase();
                        existing.starts_with(&proposed) || proposed.starts_with(&existing)
                    }) {
                        self.notice = tr(
                            "Branch already exists or conflicts. Enter another name.",
                            "分支已存在或名称冲突，请换一个名称。",
                        )
                        .into();
                        return Ok(Choice::Stay);
                    }
                    return Ok(Choice::Review(Plan::WorktreeRename {
                        workspace_id: ws.id.clone(),
                        branch: branch.to_owned(),
                        new_branch: name.clone(),
                        expected_oid: ws.expected_oid.clone().ok_or(Error::Protocol)?,
                    }));
                }
            }
            View::Name(name) if key == Key::Enter => {
                if !git::branch(name) {
                    self.notice = tr(
                        "Enter a local branch name, e.g. fix/cache.",
                        "输入本地分支名，例如 fix/cache。",
                    )
                    .into();
                } else {
                    let revision = self.observed[0].as_ref().ok_or(Error::Conflict)?.revision;
                    return Ok(Choice::Review(Plan::BranchCreate {
                        revision,
                        branch: name.clone(),
                        start_point: "HEAD".into(),
                    }));
                }
            }
            _ => (),
        }
        Ok(Choice::Stay)
    }

    fn open(&self, index: usize) -> Result<Choice, Error> {
        self.sessions()
            .nth(index)
            .map(|s| Choice::Open(s.id.clone()))
            .ok_or(Error::Missing)
    }
}

impl Desk {
    pub(super) async fn worktrees(&mut self, prompts: &mut Prompts) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = Zeroizing::new(session.token().ok_or(Error::Denied)?.to_owned());
        let (project, workspace, agent, back) = match &mut self.panel {
            Panel::Room(room) => {
                room.save(&mut session);
                let summary = wire.session_summary(&token, room.id()).await?;
                if !summary.editable() {
                    return Err(Error::Denied);
                }
                let project = projects::for_session(&wire, &token, prompts, &summary).await?;
                let agent = summary
                    .profile_id
                    .as_deref()
                    .and_then(Agent::for_profile)
                    .ok_or(Error::Conflict)?;
                (
                    project,
                    summary.workspace_id,
                    agent,
                    Some(room.id().to_owned()),
                )
            }
            Panel::Setup(form) => (
                form.project.clone(),
                form.workspace.id.clone(),
                form.agent,
                None,
            ),
            _ => return Err(Error::Conflict),
        };
        let mut picker = Picker {
            project,
            trees: vec![],
            sessions: vec![],
            selected: 0,
            observed: vec![],
            view: View::Trees,
            notice: String::new(),
            from_room: back.is_some(),
        };
        picker.refresh(&wire, &token, &workspace).await?;
        let mut next = Instant::now();
        loop {
            prompts.check().await?;
            if Instant::now() >= next {
                let trees = wire.workspaces(&token, &picker.project).await?;
                let summaries = wire.session_summaries(&token, prompts).await?;
                let mut session = self.book.session(&wire.server, &wire.user)?;
                switcher::reconcile(&mut session, &summaries);
                if let Some(sid) = &back
                    && !summaries.iter().any(|s| s.id == *sid && s.editable())
                {
                    self.panel = Panel::Home;
                    self.notice = tr(
                        "Session access changed. Choose another session.",
                        "会话权限已变更，请选择其他会话。",
                    )
                    .into();
                    return Ok(false);
                }
                if trees.len() != picker.trees.len()
                    || trees.iter().zip(&picker.trees).any(|(a, b)| {
                        a.id != b.id
                            || a.git_write != b.git_write
                            || a.execute != b.execute
                            || a.branch != b.branch
                    })
                {
                    return Err(Error::Conflict);
                }
                let previous = if let View::Sessions(i) = picker.view {
                    Some(picker.sessions().nth(i).ok_or(Error::Missing)?.id.clone())
                } else {
                    None
                };
                picker.trees = trees;
                picker.sessions = summaries;
                if let Some(id) = previous {
                    let index = picker
                        .sessions()
                        .position(|s| s.id == id)
                        .ok_or(Error::Missing)?;
                    picker.view = View::Sessions(index);
                }
                next = Instant::now() + Duration::from_secs(3);
            }
            picker.render()?;
            while Instant::now() < next && !event::poll(Duration::ZERO)? {
                tokio::time::sleep(Duration::from_millis(24)).await;
                prompts.check().await?;
            }
            if Instant::now() >= next {
                continue;
            }
            let event = event::read()?;
            if matches!(&event,Event::Key(k) if k.code==Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
            {
                return Ok(true);
            }
            match picker.input(&wire, &token, &event).await? {
                Choice::Stay => (),
                Choice::Leave => {
                    if back.is_some() {
                        self.live(None, false, prompts).await?;
                    }
                    return Ok(false);
                }
                Choice::Open(sid) => {
                    let current = wire.session_summary(&token, &sid).await?;
                    if current.workspace_id != picker.current().id || !current.editable() {
                        return Err(Error::Conflict);
                    }
                    self.switch_to(&sid).await?;
                    return Ok(false);
                }
                Choice::Setup => {
                    let mut selected = wire
                        .workspace(&token, &picker.project, &picker.current().id)
                        .await?;
                    if selected.busy.is_none() && picker.sessions().next().is_some() {
                        selected.busy = Some(true);
                    }
                    let mut setup =
                        Setup::open(&wire, &token, picker.project, selected, agent).await?;
                    if let Panel::Setup(old) = &mut self.panel {
                        setup.keep_title(old)
                    }
                    if back.is_some() {
                        self.return_to = back;
                    }
                    self.panel = Panel::Setup(Box::new(setup));
                    return Ok(false);
                }
                Choice::Review(plan) => {
                    let target = Target {
                        project_id: picker.project.id.clone(),
                        workspace_id: picker.project.workspace_id.clone(),
                    };
                    let branch = if let Plan::BranchCreate { branch, .. } = &plan {
                        Some(branch.clone())
                    } else {
                        None
                    };
                    let rename = matches!(plan, Plan::WorktreeRename { .. });
                    let remove = matches!(plan, Plan::WorktreeRemove { .. });
                    match self.git_controls(target, prompts, Some(plan)).await? {
                        Outcome::Quit => return Ok(true),
                        Outcome::Back if matches!(self.panel, Panel::Services) => return Ok(false),
                        Outcome::Back => (),
                        Outcome::Inspect => {
                            let selected = picker.current().id.clone();
                            picker.refresh(&wire, &token, &selected).await?;
                            picker.notice = tr(
                                "Check files, refs and registration before another change.",
                                "再次操作前请核对文件、分支引用和登记。",
                            )
                            .into();
                        }
                        Outcome::Refused => {
                            picker.notice = tr(
                                "Git refused. Refresh and check the branch and access.",
                                "Git 拒绝操作，请刷新后核对分支和权限。",
                            )
                            .into()
                        }
                        Outcome::Completed(id) => {
                            if let Some(name) = branch {
                                picker.branches(&wire, &token, Some(&name)).await?;
                            } else if remove && id == workspace {
                                // The session form can no longer use its removed directory.
                                self.panel = Panel::Home;
                                self.notice = tr(
                                    "Worktree removed. Choose a new directory.",
                                    "已移除工作树，请重新选择目录。",
                                )
                                .into();
                                return Ok(false);
                            } else {
                                picker
                                    .refresh(&wire, &token, if remove { &workspace } else { &id })
                                    .await?;
                                picker.notice = if rename {
                                    tr(
                                        "Branch renamed. Enter to use it.",
                                        "分支已改名。按 Enter 选用。",
                                    )
                                } else if remove {
                                    tr(
                                        "Worktree removed. Files retained.",
                                        "已移除工作树，文件仍保留。",
                                    )
                                } else {
                                    tr(
                                        "Worktree created. Enter to use it.",
                                        "工作树已创建。按 Enter 选用。",
                                    )
                                }
                                .into();
                            }
                        }
                    }
                    next = Instant::now();
                }
            }
        }
    }
}
