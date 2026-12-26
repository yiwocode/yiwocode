//! Session-scoped Git review. A change is ours only while we can match it
//! to a successful stage here and to the exact staged diff read back.
mod screen;
use super::{Browser, Error, Git, Key, Mode, Pages, Plan, Prompts, Target, Trees, Wire};
use crate::tui::event;
use crate::{
    presentation::text as tr,
    review::{Change, Page, Query, Status},
    tui::review::Scope,
};
use crossterm::event::{Event, KeyEventKind, KeyModifiers};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(in crate::tui) struct CommitDraft {
    message: String,
    checkout: Option<(Option<String>, Option<String>)>,
    owned: Vec<Change>,
    pending: Option<(String, Plan)>,
}

impl CommitDraft {
    fn observe(&mut self, status: &Status) -> bool {
        let next = (status.branch.clone(), status.head.clone());
        let moved = self.checkout.as_ref().is_some_and(|old| old != &next);
        if moved {
            self.owned.clear();
        }
        self.checkout = Some(next);
        self.owned.retain(|row| status.staged.contains(row));
        moved
    }
}

struct Board<'a> {
    view: Browser,
    draft: &'a mut CommitDraft,
    project: String,
    managed: bool,
    patches: BTreeMap<usize, String>,
    stale: bool,
    all: bool,
    overlap: bool,
}

async fn verify(git: &Git<'_>, scope: &Scope) -> Result<bool, Error> {
    if scope.resolve(git.wire, git.token).await? != git.target.workspace_id {
        return Err(Error::Denied);
    }
    git.access().await
}

async fn read(
    git: &Git<'_>,
    scope: &Scope,
) -> Result<(Status, BTreeMap<usize, String>, bool), Error> {
    verify(git, scope).await?;
    let status = git.status().await?;
    let mut patches = BTreeMap::new();
    let mut remaining = 2 * 1024 * 1024usize;
    for (i, row) in status
        .staged
        .iter()
        .chain(&status.changes)
        .take(128)
        .enumerate()
    {
        let side = if i < status.staged.len() {
            "staged"
        } else {
            "worktree"
        };
        let request = Query::Diff {
            scope: side.into(),
            path: row.path.clone(),
            revision: status.revision,
        };
        match request
            .load(git.wire, git.token, &git.target.workspace_id)
            .await
        {
            Ok(Page::Diff(diff)) => {
                if let Some(patch) = diff.patch {
                    let Some(left) = remaining.checked_sub(patch.len()) else {
                        break;
                    };
                    remaining = left;
                    patches.insert(i, patch);
                }
            }
            Err(Error::Status(400 | 413 | 422)) => (),
            Err(e) => return Err(e),
            _ => return Err(Error::Protocol),
        }
    }
    Ok((status, patches, verify(git, scope).await?))
}

impl Board<'_> {
    fn locked(&self, i: usize) -> bool {
        self.view
            .status
            .staged
            .get(i)
            .is_some_and(|row| !self.draft.owned.contains(row))
    }
    fn partial(&self, i: usize) -> bool {
        let status = &self.view.status;
        i.checked_sub(status.staged.len())
            .and_then(|n| status.changes.get(n))
            .is_some_and(|row| {
                status
                    .staged
                    .iter()
                    .any(|s| s.path == row.path || s.original_path.as_ref() == Some(&row.path))
            })
    }
    fn foreign(&self) -> bool {
        (0..self.view.status.staged.len()).any(|i| self.locked(i))
    }
    async fn reload(
        &mut self,
        git: &Git<'_>,
        scope: &Scope,
        completed: Option<&Plan>,
    ) -> Result<(), Error> {
        let (next, patches, overlap) = read(git, scope).await?;
        let prior = &self.view.status;
        self.stale = completed.is_none()
            && (prior.staged != next.staged
                || prior.branch != next.branch
                || prior.head != next.head);
        if self.stale {
            self.view.notice = screen::changed(prior, &next);
        }
        self.all = false;
        let moved = self.draft.observe(&next);
        let mut selected = BTreeSet::new();
        for (i, row) in next.staged.iter().enumerate() {
            if let Some(Plan::Stage { paths, revision }) = completed
                && !moved
                && prior.revision == *revision
                && paths.contains(&row.path)
                && row.original_path.is_none()
                && let Some(index) = prior.changes.iter().position(|r| r.path == row.path)
                && let Some(old) = self.patches.get(&(index + prior.staged.len()))
                && patches.get(&i) == Some(old)
            {
                self.draft.owned.push(row.clone());
                selected.insert(i);
            }
            if let Some(index) = prior.staged.iter().position(|r| r == row)
                && self.view.selected.contains(&index)
                && self.draft.owned.contains(row)
            {
                selected.insert(i);
            }
        }
        for (i, row) in next.changes.iter().enumerate() {
            if !moved
                && let Some(index) = prior.changes.iter().position(|r| r == row)
                && self.view.selected.contains(&(index + prior.staged.len()))
            {
                selected.insert(i + next.staged.len());
            }
        }
        self.view.cursor = 0;
        self.view.status = next;
        self.view.selected = selected;
        self.view.mode = Mode::Browse;
        self.patches = patches;
        self.overlap = overlap;
        Ok(())
    }
    async fn preview(
        &mut self,
        git: &Git<'_>,
        action: char,
        input: String,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let staged = self.view.status.staged.len();
        if action == 'u' && self.view.selected.iter().any(|i| self.locked(*i))
            || action == 's' && self.view.selected.iter().any(|i| self.partial(*i))
            || action == 'c' && (input.trim().is_empty() || self.foreign() && !self.all)
        {
            return Err(Error::ScriptUsage);
        }
        let selected = self.view.selected.clone();
        if action == 's' {
            self.view.selected.retain(|i| *i >= staged);
        }
        let plan = self.view.plan(action, input);
        self.view.selected = selected;
        let excluded = self
            .view
            .status
            .changes
            .iter()
            .map(|row| row.path.clone())
            .collect::<Vec<_>>();
        self.view
            .prepare_pages(git, plan?, prompts, |git, r| {
                Pages::worktree(git, r, &excluded, &self.project)
            })
            .await
    }
    async fn apply(&mut self, git: &Git<'_>, scope: &Scope) -> Result<(), Error> {
        let Mode::Review(pages) = std::mem::replace(&mut self.view.mode, Mode::Browse) else {
            return Err(Error::Protocol);
        };
        verify(git, scope).await?;
        let (wire, access) = crate::vault::for_read(git.wire, git.token).await?;
        let writer = Git {
            wire: &wire,
            token: &access,
            target: git.target.clone(),
        };
        let pending = (
            pages.consent.draft.request_id.clone(),
            pages.consent.draft.plan.clone(),
        );
        // A pre-dispatch grant refusal creates no receipt. Only the confirmation
        // path knows when a denial can follow publication.
        match writer.confirm(pages.consent).await {
            Ok((row, code)) => {
                self.draft.pending = Some(pending);
                self.finish(git, scope, row, code).await
            }
            Err(Error::GitAccessLost(_)) => {
                self.draft.pending = Some(pending);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    async fn finish(
        &mut self,
        git: &Git<'_>,
        scope: &Scope,
        row: serde_json::Value,
        code: u8,
    ) -> Result<(), Error> {
        if !matches!(code, 0 | 1) {
            return Ok(());
        }
        let (_, plan) = self.draft.pending.as_ref().ok_or(Error::Protocol)?;
        let plan = plan.clone();
        self.reload(git, scope, (code == 0).then_some(&plan))
            .await?;
        self.draft.pending = None;
        self.view.notice = if let Some(id) = row["commitId"].as_str() {
            self.draft.message.clear();
            if self.view.status.head.as_deref() == Some(id) {
                ui_format!("Local commit {id}", "本地提交 {id}")
            } else {
                ui_format!(
                    "Local commit {id}. HEAD moved. Check the branch.",
                    "本地提交 {id}。HEAD 已移动，请核对分支。"
                )
            }
        } else if code == 0 {
            tr("Git completed", "Git 操作完成").into()
        } else {
            tr("Git failed. Check the index.", "Git 失败，请核对索引。").into()
        };
        Ok(())
    }
}

pub(in crate::tui) async fn open(
    wire: &Wire,
    token: &str,
    sid: &str,
    workspace: &str,
    prompts: &mut Prompts,
    draft: &mut CommitDraft,
) -> Result<bool, Error> {
    let scope = Scope::Session(sid.into());
    let bytes = wire
        .request(&format!("sessions/{sid}"), None, Some(token), 200)
        .await?;
    let value: serde_json::Value =
        yiwocode_protocol::http::decode(yiwocode_protocol::VERSION, &bytes)?;
    if value["workspaceId"] != workspace || value["id"] != sid {
        return Err(Error::Denied);
    }
    let parent = value.get("projectId").and_then(|v| v.as_str());
    let project = crate::projects::list(wire, token, prompts)
        .await?
        .into_iter()
        .find(|p| parent.map_or(p.workspace_id == workspace, |id| id == p.id))
        .ok_or(Error::Denied)?;
    let target = Target {
        project_id: project.id,
        workspace_id: workspace.into(),
    };
    let git = Git {
        wire,
        token,
        target,
    };
    let (status, patches, overlap) = read(&git, &scope).await?;
    draft.observe(&status);
    let selected = status
        .staged
        .iter()
        .enumerate()
        .filter_map(|(i, row)| draft.owned.contains(row).then_some(i))
        .collect();
    let view = Browser {
        status,
        trees: Trees { items: vec![] },
        cursor: 0,
        selected,
        mode: Mode::Browse,
        notice: String::new(),
        completed: None,
    };
    let mut board = Board {
        view,
        draft,
        managed: parent.is_some(),
        project: project.name,
        patches,
        stale: false,
        all: false,
        overlap,
    };
    let mut next = Instant::now() + Duration::from_secs(1);
    loop {
        if matches!(board.view.mode, Mode::Quit) {
            return Ok(true);
        }
        let ready = board.render()? && !event::poll(Duration::ZERO)?;
        loop {
            prompts.check().await?;
            if board.draft.pending.is_none() && Instant::now() >= next {
                board.overlap = verify(&git, &scope).await?;
                next = Instant::now() + Duration::from_secs(1);
            }
            if event::poll(Duration::ZERO)? {
                break;
            }
            tokio::time::sleep(Duration::from_millis(24)).await;
        }
        let input = event::read()?;
        if matches!(&input,Event::Key(k) if k.code==Key::Char('c')&&k.modifiers.contains(KeyModifiers::CONTROL))
        {
            return Ok(true);
        }
        match board.handle(&git, &scope, input, ready, prompts).await {
            Ok(true) => return Ok(false),
            Ok(false) => (),
            // Only the request ID is displayed while awaiting readback.
            Err(_) if board.draft.pending.is_some() => continue,
            Err(Error::ScriptUsage) => {
                board.view.mode = Mode::Browse;
                board.view.notice = tr(
                    "Check selection and message. Review the entire staged index.",
                    "检查选择和说明。提交前须核对完整暂存区。",
                )
                .into();
            }
            Err(Error::Conflict | Error::Status(400 | 410 | 413 | 422)) => {
                board.reload(&git, &scope, None).await?;
                if !board.stale {
                    board.stale = true;
                    board.view.notice = tr(
                        "Plan expired, changed or refused. Check the worktree.",
                        "计划已过期、变化或被拒绝，请核对工作树。",
                    )
                    .into();
                }
            }
            Err(e) => return Err(e),
        }
    }
}

impl Board<'_> {
    async fn handle(
        &mut self,
        git: &Git<'_>,
        scope: &Scope,
        input: Event,
        ready: bool,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        if let Event::Paste(text) = &input
            && let Mode::Edit(_, line) = &mut self.view.mode
            && text.len() + line.len() <= 4096
        {
            line.push_str(text);
        }
        let Event::Key(k) = input else {
            return Ok(false);
        };
        if k.kind == KeyEventKind::Release {
            return Ok(false);
        }
        if k.code == Key::Esc {
            if matches!(self.view.mode, Mode::Browse) {
                return Ok(true);
            }
            self.view.mode = Mode::Browse;
            return Ok(false);
        }
        if let Some((key, plan)) = self.draft.pending.as_ref() {
            if k.code == Key::Char('r') {
                verify(git, scope).await?;
                let (row, code) = git.receipt(key, Some(plan)).await?;
                self.finish(git, scope, row, code).await?;
            }
            return Ok(false);
        }
        if let Mode::Edit(action, value) = &mut self.view.mode {
            match k.code {
                Key::Backspace => {
                    value.pop();
                }
                Key::Char(c)
                    if value.len() + c.len_utf8() <= 4096
                        && (k.modifiers.is_empty() || k.modifiers == KeyModifiers::SHIFT) =>
                {
                    value.push(c)
                }
                Key::Enter => {
                    let (action, input) = (*action, std::mem::take(value));
                    self.view.mode = Mode::Browse;
                    if action == 'e' {
                        self.draft.message = input;
                    } else {
                        self.preview(git, action, input, prompts).await?;
                    }
                }
                _ => (),
            }
            return Ok(false);
        }
        if !k.modifiers.is_empty() {
            return Ok(false);
        }
        if let Mode::Review(pages) = &mut self.view.mode {
            match k.code {
                Key::Char('n') | Key::PageDown => pages.next(),
                Key::Char('p') | Key::PageUp => pages.previous(),
                Key::Char('y') if ready && k.kind == KeyEventKind::Press => {
                    self.apply(git, scope).await?
                }
                _ => (),
            }
            return Ok(false);
        }
        let i = self.view.cursor;
        if matches!(k.code, Key::Char('f' | 'r')) {
            self.view.notice.clear();
            self.reload(git, scope, None).await?;
        } else if !self.stale {
            match k.code {
                Key::Down | Key::Char('j') => {
                    self.view.cursor = (i + 1).min(self.view.count().saturating_sub(1))
                }
                Key::Up | Key::Char('k') => self.view.cursor = i.saturating_sub(1),
                Key::Char(' ') if i < self.view.count() => {
                    if i >= self.view.status.staged.len() && !self.patches.contains_key(&i) {
                        self.view.notice=tr("Cannot verify this file. Review it separately or refresh after reducing changes.","无法核对该文件，请单独审阅或减少变更后刷新。").into();
                    } else if self.locked(i) || self.partial(i) {
                        self.view.notice = tr(
                            "Protected. Coordinate or press a to review every staged change.",
                            "已保护。先协调或按 a 重新核对全部暂存项。",
                        )
                        .into();
                    } else if !self.view.selected.remove(&i) {
                        self.view.selected.insert(i);
                    }
                }
                Key::Char('a') => {
                    self.all = true;
                    self.view.selected = (0..self.view.status.staged.len()).collect();
                    self.view.notice = tr(
                        "Full index selected. Check all patches in the new preview.",
                        "已重选完整索引。请在新预览中核对全部差异。",
                    )
                    .into();
                }
                Key::Char('e') => self.view.mode = Mode::Edit('e', self.draft.message.clone()),
                Key::Char(action @ ('b' | 'w')) if !self.managed => {
                    self.view.mode = Mode::Edit(action, String::new())
                }
                Key::Char('c') => {
                    self.preview(git, 'c', self.draft.message.clone(), prompts)
                        .await?
                }
                Key::Char(action @ ('s' | 'u')) => {
                    self.preview(git, action, String::new(), prompts).await?
                }
                _ => (),
            }
        }
        Ok(false)
    }
}
