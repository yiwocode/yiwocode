//! Search the service's authorized session list without opening rooms or
//! changing read receipts. The caller reauthorizes the chosen ID on attach.
#[cfg(test)]
mod tests;
mod view;

use super::{
    Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Prompts, Wire, screen::clean, tr,
};
use crate::{
    connections::Session,
    projects,
    review::{Page, Query},
    sessions::Summary,
};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const PAGE_SIZE: usize = 5;

#[derive(Default)]
pub(super) struct Switcher {
    loaded: bool,
    rows: Vec<Row>,
    matches: Vec<usize>,
    selected: Option<usize>,
    query: String,
    filter: Filter,
    branches: HashMap<String, Option<String>>,
    partial: bool,
    branch_expiry: Option<tokio::time::Instant>,
}

pub(super) enum Choice {
    Stay,
    Cancel,
    New,
    Open(String),
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Filter {
    #[default]
    All,
    Running,
    Requests,
    Unread,
}

struct Row {
    session: Summary,
    project: String,
    branch: String,
    current: bool,
    draft: bool,
    unread: bool,
    tag: String,
}

impl Row {
    fn phase(&self) -> Option<Filter> {
        match self.session.activity.as_deref() {
            Some("accepted" | "dispatched" | "running" | "cancelling") => Some(Filter::Running),
            Some("waiting_approval" | "waiting_input") => Some(Filter::Requests),
            _ => None,
        }
    }

    fn matches(&self, query: &str, filter: Filter) -> bool {
        let eligible = match filter {
            Filter::All => true,
            Filter::Unread => self.unread,
            _ => self.phase() == Some(filter),
        };
        eligible
            && (query.is_empty()
                || [&self.session.title, &self.project, &self.branch]
                    .iter()
                    .any(|part| part.to_lowercase().contains(query)))
    }
}

// Check the device separately from session access. Retire all inaccessible
// drafts before the user can disconnect or a later grant can restore access.
pub(super) async fn refresh_access(
    wire: &Wire,
    session: &mut Session<'_>,
    prompts: &mut Prompts,
) -> Result<(), Error> {
    let token = session.token().ok_or(Error::Denied)?;
    if let Err(error) = wire.request("auth/target", None, Some(token), 204).await {
        if matches!(error, Error::Denied) {
            session.clear();
        }
        return Err(error);
    }
    let rows = wire.session_summaries(token, prompts).await?;
    reconcile(session, &rows);
    Ok(())
}

pub(super) fn reconcile(session: &mut Session<'_>, summaries: &[Summary]) {
    session.retain_sessions(&summaries.iter().map(|s| s.id.as_str()).collect());
    for row in summaries.iter().filter(|s| !s.retains_draft()) {
        session.restrict_session(&row.id);
    }
}

impl Switcher {
    pub(super) async fn refresh(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
        session: &mut Session<'_>,
        current: &str,
        require_editable: bool,
    ) -> Result<(), Error> {
        let previous = self.previous();
        self.rows.clear();
        self.matches.clear();
        self.selected = None;
        let (wire, token) = crate::vault::for_read(wire, token).await?;
        let projects = projects::list(&wire, &token, prompts).await?;
        // A complete catalog is authoritative even when the optional
        // branch lookup disconnects. Never revive a withdrawn draft.
        let mut apply_access = |items: &[Summary]| {
            reconcile(session, items);
            if !current.is_empty()
                && !items
                    .iter()
                    .any(|item| item.id == current && (!require_editable || item.editable()))
            {
                return Err(Error::Missing);
            }
            Ok(())
        };
        let mut summaries = wire.session_summaries(&token, prompts).await?;
        apply_access(&summaries)?;
        let mut names: HashMap<_, _> = projects
            .iter()
            .map(|p| (p.workspace_id.clone(), clean(&p.name)))
            .collect();
        let by_id: HashMap<_, _> = projects.iter().map(|p| (&p.id, &p.name)).collect();
        for item in &summaries {
            if let Some(project) = item.project_id.as_ref()
                && let Some(name) = by_id.get(project)
            {
                names.insert(item.workspace_id.clone(), clean(name));
            }
        }
        let workspaces: HashSet<_> = summaries
            .iter()
            .map(|s| s.workspace_id.as_str())
            .filter(|id| names.contains_key(*id))
            .collect();
        if self
            .load_branches(&wire, &token, prompts, &workspaces)
            .await?
        {
            // A workspace denial may also indicate a revoked device or
            // session. Verify the list again before exposing any result.
            summaries = wire.session_summaries(&token, prompts).await?;
            apply_access(&summaries)?;
        }
        self.replace(previous, summaries, &names, session, current);
        Ok(())
    }

    // Branches are optional and scoped to this picker. Bound each pass so
    // a non-Git directory or slow workspace cannot block session switching.
    async fn load_branches(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
        workspaces: &HashSet<&str>,
    ) -> Result<bool, Error> {
        let now = tokio::time::Instant::now();
        if self.branch_expiry.is_none_or(|deadline| now >= deadline) {
            self.branches.clear();
            self.branch_expiry = Some(now + Duration::from_secs(5));
        }
        self.branches
            .retain(|id, _| workspaces.contains(id.as_str()));
        let limit = tokio::time::Instant::now() + Duration::from_millis(450);
        for &ws in workspaces {
            if self.branches.contains_key(ws) {
                continue;
            }
            prompts.check().await?;
            let query = Query::Status {};
            let branch = match tokio::time::timeout_at(limit, query.load(wire, token, ws)).await {
                Ok(Ok(Page::Status(status))) => status.branch.map(|name| clean(&name)),
                Ok(Ok(_)) => return Err(Error::Protocol),
                Ok(Err(Error::Denied)) => {
                    self.branches.insert(ws.to_owned(), None);
                    self.partial = true;
                    return Ok(true);
                }
                Ok(Err(Error::Status(_) | Error::Conflict | Error::RateLimited)) => None,
                Ok(Err(error)) => return Err(error),
                Err(_) => break,
            };
            self.branches.insert(ws.to_owned(), branch);
        }
        self.partial =
            self.branches.len() != workspaces.len() || self.branches.values().any(Option::is_none);
        Ok(false)
    }

    fn replace(
        &mut self,
        previous: Option<Choice>,
        mut summaries: Vec<Summary>,
        names: &HashMap<String, String>,
        session: &mut Session<'_>,
        current: &str,
    ) {
        let mut titles = HashMap::new();
        let mut prefixes = HashMap::new();
        for item in &mut summaries {
            item.title = clean(&item.title);
            *titles.entry(item.title.clone()).or_insert(0) += 1;
            // Session summaries validate the fixed-length, lower-case hex ID.
            *prefixes.entry(item.id[..6].to_owned()).or_insert(0) += 1;
        }
        self.rows = summaries
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let sid = &item.id;
                let unread = match session.seen(sid) {
                    Some(through) => item.last_seq > through,
                    None => {
                        session.observe(sid, item.last_seq);
                        false
                    }
                };
                let prefix = &item.id[..6];
                let tag = if prefixes[prefix] > 1 {
                    format!("#{}", index + 1)
                } else if titles[&item.title] > 1 || item.title.width() > 20 {
                    format!("#{prefix}")
                } else {
                    String::new()
                };
                Row {
                    current: sid == current,
                    unread,
                    draft: !item.shared && session.has_draft(sid),
                    project: names.get(&item.workspace_id).cloned().unwrap_or_default(),
                    branch: self
                        .branches
                        .get(&item.workspace_id)
                        .cloned()
                        .flatten()
                        .unwrap_or_default(),
                    session: item,
                    tag,
                }
            })
            .collect();
        self.rows.sort_by_key(|r| {
            (
                r.current,
                r.phase() != Some(Filter::Requests),
                r.phase() != Some(Filter::Running),
                !r.unread,
            )
        });
        self.loaded = true;
        self.reselect(previous);
    }

    // The current snapshot refreshes faster than the catalog. Use one phase
    // for both the room heading and filters, even while the picker stays open.
    pub(super) fn sync_current(&mut self, activity: Option<&str>, caught_up: bool) {
        let previous = self.previous();
        let Some(row) = self.rows.iter_mut().find(|row| row.current) else {
            return;
        };
        let unread = row.unread && !caught_up;
        if row.session.activity.as_deref() != activity || row.unread != unread {
            row.session.activity = activity.map(str::to_owned);
            row.unread = unread;
            self.reselect(previous);
        }
    }

    fn reselect(&mut self, previous: Option<Choice>) {
        self.search();
        // A removed or no longer matching selection must not turn a queued
        // Enter into activation of its replacement.
        match previous {
            Some(Choice::Open(sid)) => {
                self.selected = self
                    .matches
                    .iter()
                    .position(|&i| self.rows[i].session.id == sid)
            }
            Some(Choice::New) if self.show_new() => self.selected = Some(self.matches.len()),
            Some(Choice::Stay) => self.selected = None,
            _ => (),
        }
    }

    fn show_new(&self) -> bool {
        self.filter == Filter::All && self.query.is_empty()
    }

    fn previous(&self) -> Option<Choice> {
        self.loaded.then(|| self.choice())
    }

    fn count(&self) -> usize {
        self.matches.len() + usize::from(self.show_new())
    }

    fn search(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.matches = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| row.matches(&query, self.filter).then_some(i))
            .collect();
        self.selected = (self.count() > 0).then_some(0);
    }

    fn choice(&self) -> Choice {
        match self.selected {
            Some(i) if i < self.matches.len() => {
                Choice::Open(self.rows[self.matches[i]].session.id.clone())
            }
            Some(i) if i == self.matches.len() && self.show_new() => Choice::New,
            _ => Choice::Stay,
        }
    }

    pub(super) fn input(&mut self, event: &Event) -> Choice {
        let Event::Key(key) = event else {
            return Choice::Stay;
        };
        if key.kind != KeyEventKind::Press {
            return Choice::Stay;
        }
        let plain = key.modifiers.is_empty();
        match key.code {
            Key::Esc if plain => return Choice::Cancel,
            Key::Enter if plain => return self.choice(),
            Key::Char('n') if key.modifiers == KeyModifiers::CONTROL => return Choice::New,
            Key::Char('u') if key.modifiers == KeyModifiers::CONTROL => self.query.clear(),
            Key::Home | Key::End | Key::Up | Key::Down | Key::PageUp | Key::PageDown if plain => {
                if let Some(last) = self.count().checked_sub(1) {
                    self.selected = Some(match key.code {
                        Key::Home => 0,
                        Key::End => last,
                        Key::PageDown => self.selected.map_or(0, |i| (i + PAGE_SIZE).min(last)),
                        Key::PageUp => self.selected.unwrap_or(0).saturating_sub(PAGE_SIZE),
                        Key::Down => self.selected.map_or(0, |i| (i + 1).min(last)),
                        _ => self.selected.unwrap_or(0).saturating_sub(1),
                    });
                }
                return Choice::Stay;
            }
            Key::Tab | Key::BackTab => {
                use Filter::*;
                self.filter = match (self.filter, key.code == Key::BackTab) {
                    (All, false) | (Requests, true) => Running,
                    (Running, false) | (Unread, true) => Requests,
                    (Requests, false) | (All, true) => Unread,
                    _ => All,
                };
            }
            Key::Backspace if plain => {
                if let Some((start, _)) = self.query.grapheme_indices(true).next_back() {
                    self.query.truncate(start);
                }
            }
            Key::Char(c)
                if (plain || key.modifiers == KeyModifiers::SHIFT)
                    && !c.is_control()
                    && self.query.len() < 4096 =>
            {
                self.query.push_str(&clean(&c.to_string()))
            }
            _ => return Choice::Stay,
        }
        self.search();
        Choice::Stay
    }
}
