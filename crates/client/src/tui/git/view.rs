//! Render exact JSON values with unambiguous controls, whitespace and Unicode.
//! Wrap ASCII rows before drawing so confirmation never skips clipped text.
use super::{Browser, Error, Git, Mode};
use crate::{
    git::{Consent, Review},
    tui::Frame,
};
use serde_json::Value;

pub(super) struct Pages {
    pub consent: Consent,
    lines: Vec<String>,
    rows: Vec<String>,
    size: (usize, usize),
    page: usize,
}

fn ascii(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_graphic() || c == ' ' {
            out.push(c)
        } else {
            out.extend(c.escape_unicode())
        }
    }
    out
}

impl Pages {
    pub fn new(git: &Git<'_>, review: Review) -> Result<Self, Error> {
        let v = review.value;
        let mut lines = vec![
            format!(
                "Account  {}/{}@{}",
                git.wire.server, git.wire.user, git.wire.address
            ),
            format!(
                "Project  {}   Workspace  {}",
                git.target.project_id, git.target.workspace_id
            ),
            format!(
                "Writable overlap  {}   External writers can invalidate this preview.",
                v["writableOverlap"]
            ),
            format!("Plan  {}", v["plan"]),
        ];
        for (field, value) in v["details"].as_object().ok_or(Error::Protocol)? {
            if let Value::Array(rows) = value {
                lines.push(format!("{field} ({})", rows.len()));
                for row in rows {
                    lines.push(format!("  {row}"))
                }
            } else {
                lines.push(format!("{field}  {value}"))
            }
        }
        for patch in v["patches"].as_array().ok_or(Error::Protocol)? {
            lines.push(format!("Patch {}  {}", patch["scope"], patch["path"]));
            lines.push(if patch["binary"] == true {
                "Binary content. Review the digest above.".into()
            } else {
                patch["patch"].to_string()
            });
        }
        let lines = lines.iter().map(|line| ascii(line)).collect();
        Ok(Self {
            consent: review.consent,
            lines,
            rows: vec![],
            size: (0, 0),
            page: 0,
        })
    }
    pub fn next(&mut self) {
        if (self.page + 1) * self.size.1 < self.rows.len() {
            self.page += 1
        }
    }
    pub fn previous(&mut self) {
        self.page = self.page.saturating_sub(1)
    }
    fn render(&mut self, frame: &mut Frame) -> bool {
        let size = (frame.width, frame.height);
        if self.size != size {
            self.page = 0;
            self.rows.clear();
            self.size = size;
        }
        if frame.width < 40 || frame.height < 4 {
            frame.keys = "Enlarge terminal".into();
            return false;
        }
        if self.rows.is_empty() {
            for line in &self.lines {
                for chunk in line.as_bytes().chunks(frame.width) {
                    self.rows.push(String::from_utf8_lossy(chunk).into_owned())
                }
            }
        }
        let count = self.rows.len().div_ceil(frame.height);
        frame.title = format!("Review Git  {}/{}", self.page + 1, count);
        frame.rows.extend(
            self.rows
                .iter()
                .skip(self.page * frame.height)
                .take(frame.height)
                .cloned(),
        );
        let last = self.page + 1 == count;
        frame.keys = if last {
            " y confirm Git   p back   Esc cancel"
        } else {
            " n next page   p back   Esc cancel"
        }
        .into();
        last
    }
}

impl Browser {
    pub(super) fn render(&mut self) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        let mut confirm = false;
        match &mut self.mode {
            Mode::Quit => return Ok(false),
            Mode::Stopped { outcome, request } => {
                frame.title = "Git recovery".into();
                for text in [
                    *outcome,
                    "Request ID",
                    request.as_str(),
                    "No refresh. Stop and verify before further action.",
                    "Protect and check original and retained directories, repository and registrations.",
                ] {
                    for chunk in text.as_bytes().chunks(frame.width.max(1)) {
                        frame.rows.push(String::from_utf8_lossy(chunk).into_owned())
                    }
                }
                frame.keys = " Esc reconnect".into();
            }
            Mode::Review(pages) => confirm = pages.render(&mut frame),
            Mode::Edit(action, input) => {
                frame.title = match action {
                    'b' => "New branch and optional start branch (default HEAD)",
                    'w' => "Switch to local branch",
                    't' => "Managed worktree  /  local branch and exact tip OID",
                    _ => "Commit message  /  all staged rows must be selected",
                }
                .into();
                frame
                    .rows
                    .push(format!("> {}", serde_json::to_string(input)?));
                frame.keys = " Enter preview   Esc cancel".into();
            }
            Mode::Browse => {
                frame.title = "Git controls".into();
                frame.rows = vec![
                    self.notice.clone(),
                    format!(
                        "Branch {}   HEAD {}",
                        self.status.branch.as_deref().unwrap_or("(detached)"),
                        self.status.head.as_deref().unwrap_or("(unborn)")
                    ),
                    "b create branch   w switch   t new worktree   r remove selected worktree"
                        .into(),
                    "Space select files   s stage   u unstage   c commit all selected staged rows"
                        .into(),
                ];
                let height = frame.height.saturating_sub(frame.rows.len());
                let offset = (self.cursor + 1).saturating_sub(height);
                let staged = self.status.staged.iter().map(|c| ("staged", c));
                let working = self.status.changes.iter().map(|c| ("working", c));
                let files = staged.chain(working).enumerate().map(|(i, (scope, c))| {
                    let mark = if self.selected.contains(&i) { "x" } else { " " };
                    let old = c
                        .original_path
                        .as_ref()
                        .map(|p| format!("{p} -> "))
                        .unwrap_or_default();
                    format!("[{mark}] {scope} {}  {old}{}", c.change, c.path)
                });
                let trees = self.trees.items.iter().map(|t| {
                    format!(
                        "    managed {}  {}  {}",
                        t.branch, t.expected_oid, t.workspace_id
                    )
                });
                for (i, row) in files.chain(trees).enumerate().skip(offset).take(height) {
                    frame.rows.push(format!(
                        "{} {row}",
                        if i == self.cursor { ">" } else { " " }
                    ))
                }
                frame.keys = " j/k move   f refresh   Esc projects".into();
            }
        }
        frame.draw()?;
        Ok(confirm)
    }
}
