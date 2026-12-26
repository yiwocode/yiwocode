//! Project-scoped keyboard controls. A preview owns the only consent that
//! can be submitted. Drop it on cancel, refresh, failure or completion.
mod session;
mod view;
use super::{Desk, Error, Key, Prompts, Wire};
use crate::tui::event;
use crate::{
    git::{Draft, Git, Plan, Target, Trees, unique},
    review::Status,
};
use crossterm::event::{Event, KeyEventKind, KeyModifiers};
pub(super) use session::{CommitDraft, open};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use view::Pages;

enum Mode {
    Browse,
    Edit(char, String),
    Review(Box<Pages>),
    RenameConflict(String),
    Stopped {
        outcome: &'static str,
        request: String,
    },
    Quit,
}
struct Browser {
    status: Status,
    trees: Trees,
    cursor: usize,
    selected: BTreeSet<usize>,
    mode: Mode,
    notice: String,
    completed: Option<String>,
}
impl Browser {
    async fn load(git: &Git<'_>, notice: String) -> Result<Self, Error> {
        let trees = git.trees().await?;
        let status = git.status().await?;
        git.access().await?;
        Ok(Self {
            status,
            trees,
            notice,
            completed: None,
            cursor: 0,
            selected: BTreeSet::new(),
            mode: Mode::Browse,
        })
    }
    fn count(&self) -> usize {
        self.status.staged.len() + self.status.changes.len() + self.trees.items.len()
    }
    fn plan(&self, action: char, input: String) -> Result<Plan, Error> {
        let revision = self.status.revision;
        let staged = self.status.staged.len();
        let files = staged + self.status.changes.len();
        let mut words = input.split_ascii_whitespace();
        let branch = words.next().unwrap_or_default().to_owned();
        Ok(match action {
            'b' | 't' if words.clone().count() <= 1 => {
                let arg = words.next().unwrap_or_default();
                if action == 'b' {
                    Plan::BranchCreate {
                        revision,
                        branch,
                        start_point: if arg.is_empty() { "HEAD" } else { arg }.into(),
                    }
                } else {
                    Plan::WorktreeCreate {
                        branch,
                        expected_oid: arg.into(),
                    }
                }
            }
            'w' => Plan::BranchSwitch {
                revision,
                branch: input,
            },
            'r' if self.cursor >= files => {
                let item = self
                    .trees
                    .items
                    .get(self.cursor - files)
                    .ok_or(Error::ScriptUsage)?;
                Plan::WorktreeRemove {
                    workspace_id: item.workspace_id.clone(),
                    branch: item.branch.clone(),
                    expected_oid: item.expected_oid.clone(),
                }
            }
            's' | 'u' | 'c' if !self.selected.is_empty() => {
                if action == 'c' && self.selected.len() != staged {
                    return Err(Error::ScriptUsage);
                }
                let mut paths = Vec::new();
                for &i in &self.selected {
                    let change = match (action, i < staged) {
                        ('s', false) => self.status.changes.get(i - staged),
                        ('u' | 'c', true) => self.status.staged.get(i),
                        _ => None,
                    }
                    .ok_or(Error::ScriptUsage)?;
                    for p in change.original_path.iter().chain([&change.path]) {
                        if !paths.contains(p) {
                            paths.push(p.clone())
                        }
                    }
                }
                match action {
                    's' => Plan::Stage { revision, paths },
                    'u' => Plan::Unstage { revision, paths },
                    _ => Plan::Commit {
                        revision,
                        paths,
                        message: input,
                    },
                }
            }
            _ => return Err(Error::ScriptUsage),
        })
    }
    async fn prepare(
        &mut self,
        git: &Git<'_>,
        action: char,
        input: String,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let plan = self.plan(action, input)?;
        self.preview(git, plan, prompts).await
    }

    async fn preview(
        &mut self,
        git: &Git<'_>,
        plan: Plan,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        self.prepare_pages(git, plan, prompts, Pages::new).await
    }

    async fn prepare_pages(
        &mut self,
        git: &Git<'_>,
        plan: Plan,
        prompts: &mut Prompts,
        format: impl FnOnce(&Git<'_>, crate::git::Review) -> Result<Pages, Error>,
    ) -> Result<(), Error> {
        let (wire, access) = crate::vault::for_read(git.wire, git.token).await?;
        let reader = Git {
            wire: &wire,
            token: &access,
            target: git.target.clone(),
        };
        let read = reader.preview(Draft {
            request_id: unique()?,
            plan,
        });
        tokio::pin!(read);
        // Only the read-only preparation may be cancelled. Never discard the
        // write response or submit a key typed while the patches are loading.
        loop {
            tokio::select! {
                result=&mut read=>{
                    self.mode=Mode::Review(Box::new(format(git,result?)?));
                    return Ok(());
                }
                _=tokio::time::sleep(Duration::from_millis(24))=>{
                    prompts.check().await?;
                    if event::poll(Duration::ZERO)? && let Event::Key(k)=event::read()? {
                        if k.code==Key::Esc {
                            self.mode=Mode::Browse;
                            return Ok(());
                        }
                        if k.code==Key::Char('c')&&k.modifiers.contains(KeyModifiers::CONTROL){
                            self.mode=Mode::Quit;
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
    async fn apply(&mut self, git: &Git<'_>) -> Result<(), Error> {
        let Mode::Review(pages) = std::mem::replace(&mut self.mode, Mode::Browse) else {
            return Err(Error::Protocol);
        };
        let request = pages.consent.draft.request_id.clone();
        let rename = matches!(pages.consent.draft.plan, Plan::WorktreeRename { .. });
        let (wire, access) = crate::vault::for_read(git.wire, git.token).await?;
        let writer = Git {
            wire: &wire,
            token: &access,
            target: git.target.clone(),
        };
        let (row, code) = match writer.confirm(pages.consent).await {
            Err(Error::GitAccessLost(_)) => {
                self.mode = Mode::Stopped {
                    outcome: "Git result unknown. Access lost. The write may have taken effect.",
                    request,
                };
                return Ok(());
            }
            Err(Error::WorktreeConflict(_)) if rename => {
                self.mode = Mode::RenameConflict(request);
                return Ok(());
            }
            Err(Error::WorktreeConflict(_)) => {
                self.mode = Mode::Stopped {
                    outcome: "Worktree conflict. Effects may be partial.",
                    request,
                };
                return Ok(());
            }
            other => other?,
        };
        let outcome = match code {
            0 => "Git completed",
            1 => "Git failed",
            _ => "Git result unknown",
        };
        if code != 6 {
            let id = row["commitId"]
                .as_str()
                .or(row["workspaceId"].as_str())
                .unwrap_or_default();
            if let Ok(fresh) = Self::load(git, format!("{outcome}  {id}")).await {
                *self = fresh;
                if code == 0 {
                    self.completed = Some(id.to_owned());
                }
                return Ok(());
            }
        }
        // Hide stale contents even on access loss. Only keep a local request
        // reference and the outcome, never a capability or repository data.
        self.mode = Mode::Stopped { outcome, request };
        Ok(())
    }
    async fn handle(
        &mut self,
        git: &Git<'_>,
        event: Event,
        ready: bool,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        if let Event::Paste(text) = &event
            && let Mode::Edit(_, input) = &mut self.mode
        {
            if input.len() + text.len() > 4096 {
                return Err(Error::ScriptUsage);
            }
            input.push_str(text);
        }
        let Event::Key(k) = event else {
            return Ok(false);
        };
        if k.kind == KeyEventKind::Release {
            return Ok(false);
        }
        if k.code == Key::Esc {
            if matches!(self.mode, Mode::Browse) {
                return Ok(true);
            }
            self.mode = Mode::Browse;
            self.notice.clear();
            return Ok(false);
        }
        let plain = k.modifiers.is_empty();
        match &mut self.mode {
            Mode::Edit(action, input) => match k.code {
                Key::Backspace => {
                    input.pop();
                }
                Key::Char(c) if plain || k.modifiers == KeyModifiers::SHIFT => {
                    if input.len() + c.len_utf8() > 4096 {
                        return Err(Error::ScriptUsage);
                    }
                    input.push(c)
                }
                Key::Enter if plain => {
                    let (action, input) = (*action, std::mem::take(input));
                    self.prepare(git, action, input, prompts).await?
                }
                _ => (),
            },
            Mode::Review(pages) if plain => match k.code {
                Key::Char('n') | Key::PageDown => pages.next(),
                Key::Char('p') | Key::PageUp => pages.previous(),
                Key::Char('y') if ready && k.kind == KeyEventKind::Press => self.apply(git).await?,
                _ => (),
            },
            Mode::Browse if plain => match k.code {
                Key::Down | Key::Char('j') => {
                    self.cursor = (self.cursor + 1).min(self.count().saturating_sub(1))
                }
                Key::Up | Key::Char('k') => self.cursor = self.cursor.saturating_sub(1),
                Key::Char(' ')
                    if self.cursor < self.status.staged.len() + self.status.changes.len() =>
                {
                    if !self.selected.remove(&self.cursor) {
                        self.selected.insert(self.cursor);
                    }
                }
                Key::Char('f') => *self = Self::load(git, "Refreshed".into()).await?,
                Key::Char(action @ ('b' | 'w' | 't' | 'c')) => {
                    self.mode = Mode::Edit(action, String::new())
                }
                Key::Char(action @ ('s' | 'u' | 'r')) => {
                    self.prepare(git, action, String::new(), prompts).await?
                }
                _ => (),
            },
            _ => (),
        }
        Ok(false)
    }
}
pub(super) enum Outcome {
    Quit,
    Back,
    Completed(String),
    Refused,
    Inspect,
}

impl Desk {
    pub(super) async fn git_controls(
        &mut self,
        target: Target,
        prompts: &mut Prompts,
        plan: Option<Plan>,
    ) -> Result<Outcome, Error> {
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let git = Git {
            wire: &wire,
            token: session.token().ok_or(Error::Denied)?,
            target,
        };
        let single = plan.is_some();
        let mut view = match Browser::load(&git, String::new()).await {
            Err(Error::RateLimited) if single => return Ok(Outcome::Refused),
            other => other?,
        };
        if let Some(plan) = plan {
            match view.preview(&git, plan, prompts).await {
                Err(
                    Error::Conflict
                    | Error::ScriptUsage
                    | Error::RateLimited
                    | Error::Status(400 | 410 | 413 | 422),
                ) => return Ok(Outcome::Refused),
                other => other?,
            }
        }
        let mut next = Instant::now() + Duration::from_secs(1);
        loop {
            prompts.check().await?;
            if matches!(view.mode, Mode::Quit) {
                return Ok(Outcome::Quit);
            }
            if single && matches!(view.mode, Mode::Browse) {
                return Ok(match view.completed {
                    Some(id) => Outcome::Completed(id),
                    None if view.notice.is_empty() => Outcome::Back,
                    None => Outcome::Refused,
                });
            }
            let stopped = matches!(view.mode, Mode::Stopped { .. } | Mode::RenameConflict(_));
            let ready = view.render()? && !event::poll(Duration::ZERO)?;
            loop {
                prompts.check().await?;
                if !stopped && Instant::now() >= next {
                    git.access().await?;
                    next = Instant::now() + Duration::from_secs(1);
                }
                if event::poll(Duration::ZERO)? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(24)).await;
            }
            let event = event::read()?;
            if matches!(&event,Event::Key(k) if k.code==Key::Char('c')&&k.modifiers.contains(KeyModifiers::CONTROL))
            {
                return Ok(Outcome::Quit);
            }
            if stopped {
                if single
                    && matches!(view.mode, Mode::RenameConflict(_))
                    && matches!(&event, Event::Key(k) if k.code == Key::Char('f') && k.kind == KeyEventKind::Press && k.modifiers.is_empty())
                {
                    // The original consent was consumed. Reauthorize before showing any state.
                    git.access().await?;
                    return Ok(Outcome::Inspect);
                }
                if matches!(&event,Event::Key(k) if k.code==Key::Esc) {
                    self.panel = super::Panel::Services;
                    self.notice.clear();
                    return Ok(Outcome::Back);
                }
                continue;
            }
            match view.handle(&git, event, ready, prompts).await {
                Ok(true) => return Ok(Outcome::Back),
                Ok(false) => (),
                Err(Error::ScriptUsage) => {
                    view.mode = Mode::Browse;
                    view.notice="Check inputs and selection. Commit requires every staged row and no working rows.".into()
                }
                Err(Error::Conflict | Error::Status(400 | 410 | 413 | 422)) => {
                    view =
                        Browser::load(&git, "Git refused. Verify state and preview again.".into())
                            .await?;
                }
                Err(e) => return Err(e),
            }
        }
    }
}
