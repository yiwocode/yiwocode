//! Require a visible, complete confirmation before changing access or state.
use super::{Frame, Key};
use crate::sessions::history::{Change, Members, member};

pub(super) struct Import {
    pub project: String,
    pub workspace: String,
    pub selector: String,
}

pub(super) fn confirm(frame: &mut Frame, keys: String) -> bool {
    let fits = frame.rows.len() <= frame.height
        && frame.rows.iter().all(|s| s.len() <= frame.width)
        && keys.len() <= frame.width;
    frame.keys = if fits {
        keys
    } else {
        " Enlarge terminal ".into()
    };
    fits
}

impl Import {
    pub(super) fn render(&self, frame: &mut Frame) -> bool {
        frame.title = "Import offline history".into();
        frame.rows = vec![
            format!("Project    {}", self.project),
            format!("Workspace  {}", self.workspace),
            "History selector".into(),
            self.selector.clone(),
            "Repeat to open the same read-only timeline.".into(),
        ];
        confirm(frame, " y import   Esc cancel ".into())
    }
}

enum Step {
    List,
    Target(String),
    Confirm(Change),
}

pub(super) struct Settings {
    members: Members,
    index: usize,
    step: Step,
    archived: bool,
    history: bool,
    shareable: bool,
    revision: u64,
}

impl Settings {
    pub(super) fn new(
        members: Members,
        state: &yiwocode_protocol::events::snapshot::Snapshot,
    ) -> Self {
        let profile = state.binding.profile_id.as_str();
        let history = profile == "rpi-history";
        Self {
            members,
            index: 0,
            step: Step::List,
            archived: state.state.as_str() == "archived",
            history,
            shareable: history || profile == "mock" || profile.starts_with("mock-"),
            revision: state.revision,
        }
    }

    pub(super) fn typing(&self) -> bool {
        matches!(self.step, Step::Target(_))
    }

    pub(super) fn revision(&self, change: &Change) -> u64 {
        if change.member().is_some() {
            self.members.acl_revision
        } else {
            self.revision
        }
    }

    pub(super) fn render(&self, frame: &mut Frame, sid: &str) -> bool {
        frame.title = "Session settings".into();
        frame.rows.push(format!("Session  {sid}"));
        match &self.step {
            Step::List => {
                let state = if self.archived {
                    "o reopen"
                } else if self.history {
                    "a archive   u resume offline"
                } else {
                    "a archive"
                };
                frame.rows.push(state.into());
                if self.shareable {
                    frame
                        .rows
                        .push("g grant view   x revoke selected   j/k move".into());
                    if self.members.items.is_empty() {
                        frame.rows.push("No viewers".into());
                    }
                    let available = frame.height.saturating_sub(frame.rows.len());
                    let offset = (self.index + 1).saturating_sub(available);
                    for (i, v) in self
                        .members
                        .items
                        .iter()
                        .enumerate()
                        .skip(offset)
                        .take(available)
                    {
                        let mark = if i == self.index { ">" } else { " " };
                        let scope = if v.approve {
                            "Control + approval"
                        } else if v.scope == "control" {
                            "Control"
                        } else {
                            "View only"
                        };
                        frame.rows.push(format!("{mark} {}   {scope}", v.user_id));
                    }
                }
                frame.keys = " Esc back ".into();
            }
            Step::Target(target) => {
                frame.rows.push(format!("Project member ID  {target}"));
                if !target.is_empty() && !member(target) {
                    frame.rows.push("Invalid project member ID".into());
                }
                frame.keys = " Enter review   Esc cancel ".into();
            }
            Step::Confirm(change) => {
                frame
                    .rows
                    .push(format!("Revision  {}", self.revision(change)));
                if let Some(target) = change.member() {
                    frame.rows.push(format!("Project member ID  {target}"));
                    if matches!(change, Change::Share(_)) {
                        frame.rows.push("View past and future messages.".into());
                        frame
                            .rows
                            .push("Known attachment IDs allow reads before sending.".into());
                        frame.rows.push("No upload, control or approval.".into());
                    } else {
                        frame
                            .rows
                            .push("End access. Already received data cannot be recalled.".into());
                    }
                } else if matches!(change, Change::Resume) {
                    frame
                        .rows
                        .push("Verify offline position only. History stays read only.".into());
                } else if matches!(change, Change::Archive) {
                    frame.rows.push("Existing viewers keep access.".into());
                }
                return confirm(frame, format!(" y confirm {}   Esc cancel ", change.name()));
            }
        }
        false
    }

    pub(super) fn input(&mut self, key: Key, confirmed: bool) -> Option<Change> {
        if key == Key::Esc {
            self.step = Step::List;
            return None;
        }
        let change = match (&mut self.step, key) {
            (Step::Confirm(change), Key::Char('y')) if confirmed => return Some(change.clone()),
            (Step::List, Key::Char('a')) if !self.archived => Change::Archive,
            (Step::List, Key::Char('o')) if self.archived => Change::Reopen,
            (Step::List, Key::Char('u')) if self.history && !self.archived => Change::Resume,
            (Step::List, Key::Char('x')) => {
                Change::Revoke(self.members.items.get(self.index)?.user_id.clone())
            }
            (Step::List, Key::Char('g')) if self.shareable => {
                self.step = Step::Target(String::new());
                return None;
            }
            (Step::List, Key::Char('j') | Key::Down)
                if self.index + 1 < self.members.items.len() =>
            {
                self.index += 1;
                return None;
            }
            (Step::List, Key::Char('k') | Key::Up) => {
                self.index = self.index.saturating_sub(1);
                return None;
            }
            (Step::Target(s), Key::Char(c)) if s.len() <= 128 => {
                // Keep invalid input visible instead of silently changing the target.
                s.push(c);
                return None;
            }
            (Step::Target(s), Key::Backspace) => {
                s.pop();
                return None;
            }
            (Step::Target(s), Key::Enter) if member(s) => Change::Share(s.clone()),
            _ => return None,
        };
        self.step = Step::Confirm(change);
        None
    }

    pub(super) fn at_list(&self) -> bool {
        matches!(self.step, Step::List)
    }
}
