//! Render exact JSON values with unambiguous controls, whitespace and Unicode.
//! Wrap rows by display width before drawing so confirmation never skips clipped text.
use super::{Browser, Error, Git, Mode};
use crate::presentation::text as tr;
use crate::{
    git::{Consent, Review},
    tui::Frame,
};
use serde_json::Value;

pub(super) struct Pages {
    pub consent: Consent,
    target: Option<String>,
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
        let mut lines: Vec<_> = lines.iter().map(|line| ascii(line)).collect();
        if let Some(expiry) = v["details"].get("expiresAt") {
            let local = crate::presentation::event_time(expiry.as_str().ok_or(Error::Protocol)?)?;
            lines.insert(
                3,
                ui_format!("Local expiry  {local}", "本地到期时间  {local}"),
            );
        }
        if crate::presentation::current().chinese {
            lines.insert(
                2,
                "外部写入可能使预览失效。请核对操作范围与原始计划。".into(),
            );
            if v["details"].get("recovery").is_some() {
                lines.insert(3,"移动和登记可能只完成一部分。结果未知时请停止，保留原目录、留存目录、仓库和数据库，核查登记和审计。切勿强制、清理或重放。".into());
            }
        }
        if let super::Plan::WorktreeRename {
            workspace_id,
            branch,
            new_branch,
            expected_oid,
        } = &review.consent.draft.plan
        {
            // Escape field values, keeping the trusted localized sentence readable.
            lines.insert(
                0,
                ui_format!(
                    "Rename branch {} to {} in yiwo-{} at {}. No session moves.",
                    "分支 {} 改名为 {}，目录 yiwo-{}，提交 {}。会话不迁移。",
                    ascii(branch),
                    ascii(new_branch),
                    ascii(workspace_id),
                    ascii(expected_oid)
                ),
            );
        }
        Ok(Self {
            consent: review.consent,
            target: None,
            lines,
            rows: vec![],
            size: (0, 0),
            page: 0,
        })
    }
    pub(super) fn worktree(
        git: &Git<'_>,
        review: Review,
        outside: &[String],
        project: &str,
    ) -> Result<Self, Error> {
        let data = review.value;
        let escaped = |v: &Value| ascii(&v.to_string());
        let details = &data["details"];
        let plan = &data["plan"];
        let branch = details["branch"].as_str().unwrap_or("HEAD");
        let (verb, destination) = match &review.consent.draft.plan {
            super::Plan::Commit { .. } => (tr("Local commit", "本地提交"), branch),
            super::Plan::Stage { .. } => (tr("Stage", "暂存"), branch),
            super::Plan::Unstage { .. } => (tr("Unstage", "取消暂存"), branch),
            super::Plan::BranchCreate { branch, .. } => {
                (tr("Create branch", "创建分支"), branch.as_str())
            }
            super::Plan::BranchSwitch { branch, .. } => {
                (tr("Switch branch", "切换分支"), branch.as_str())
            }
            _ => return Err(Error::Protocol),
        };
        let target = format!("{verb} · {} / {}", ascii(project), ascii(destination));
        let action = match &review.consent.draft.plan {
            super::Plan::Stage { .. } => tr("Stage whole files", "暂存完整文件").to_owned(),
            super::Plan::Unstage { .. } => {
                tr("Unstage selected files", "取消所选文件的暂存").to_owned()
            }
            super::Plan::Commit { .. } => ui_format!(
                "Local commit  {}",
                "本地提交  {}",
                escaped(&plan["message"])
            ),
            super::Plan::BranchCreate { .. } => ui_format!(
                "Create branch {} from {}",
                "创建分支 {}，起点 {}",
                escaped(&plan["branch"]),
                escaped(&plan["startPoint"])
            ),
            super::Plan::BranchSwitch { .. } => ui_format!(
                "Switch to branch {}",
                "切换分支 {}",
                escaped(&plan["branch"])
            ),
            _ => return Err(Error::Protocol),
        };
        let mut lines = vec![
            action,
            ascii(&format!("  {} / {}", git.wire.address, git.wire.user)),
            format!("  {} / {}", git.target.project_id, git.target.workspace_id),
            ui_format!(
                "  Branch {}   Parent {}",
                "  分支 {}   父提交 {}",
                escaped(&details["branch"]),
                details["head"]
            ),
        ];
        if matches!(
            review.consent.draft.plan,
            super::Plan::BranchCreate { .. } | super::Plan::BranchSwitch { .. }
        ) {
            let target = &details["targetOid"];
            lines.push(ui_format!(
                "  Target commit {target}",
                "  目标提交 {target}"
            ));
        }
        if let Some(tree) = details.get("treeId") {
            lines.push(ui_format!(
                "  Tree {tree}   Author {} <{}>",
                "  结果树 {tree}   作者 {} <{}>",
                escaped(&details["author"]["name"]),
                escaped(&details["author"]["email"])
            ));
            lines.push(
                tr(
                    "  Entire index · Local commit only · No push",
                    "  完整暂存区 · 仅本地提交 · 不推送",
                )
                .into(),
            );
            for path in outside {
                let path = escaped(&Value::String(path.clone()));
                lines.push(ui_format!("  Unstaged  {path}", "  保留未暂存  {path}"));
            }
        }
        for file in details["staged"].as_array().ok_or(Error::Protocol)? {
            lines.push(ui_format!(
                "  Staged  {}",
                "  已暂存  {}",
                escaped(&file["path"])
            ));
        }
        for file in details["changes"].as_array().ok_or(Error::Protocol)? {
            let path = escaped(&file["path"]);
            let kind = file["change"].as_str().ok_or(Error::Protocol)?;
            if let Some(old) = file.get("originalPath") {
                lines.push(format!("  {kind}  {} -> {path}", escaped(old)));
            } else {
                lines.push(format!("  {kind}  {path}"));
            }
        }
        for patch in data["patches"].as_array().ok_or(Error::Protocol)? {
            let path = escaped(&patch["path"]);
            lines.push(ui_format!("  Diff  {path}", "  差异  {path}"));
            if patch["binary"] == true {
                let entry = details["changes"]
                    .as_array()
                    .ok_or(Error::Protocol)?
                    .iter()
                    .find(|e| e["path"] == patch["path"])
                    .ok_or(Error::Protocol)?;
                lines.push(ui_format!(
                    "Binary file  {}",
                    "二进制文件  {}",
                    entry["digest"]
                ))
            } else {
                lines.extend(
                    patch["patch"]
                        .as_str()
                        .ok_or(Error::Protocol)?
                        .split('\n')
                        .map(|line| serde_json::to_string(line).map(|s| ascii(&s)))
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
        }
        if data["writableOverlap"] == true {
            lines.push(tr("Writable projects may overlap.", "可写项目可能重叠。").into());
        }
        lines.push(
            tr(
                "External writers can invalidate this preview. Hooks disabled.",
                "外部写入可能使预览失效。钩子已禁用。",
            )
            .into(),
        );
        let expiry =
            crate::presentation::event_time(details["expiresAt"].as_str().ok_or(Error::Protocol)?)?;
        lines.push(ui_format!(
            "Local expiry  {expiry}",
            "本地到期时间  {expiry}"
        ));
        Ok(Self {
            consent: review.consent,
            target: Some(target),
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
    pub(super) fn render(&mut self, frame: &mut Frame) -> bool {
        let size = (frame.width, frame.height);
        if self.size != size {
            self.page = 0;
            self.rows.clear();
            self.size = size;
        }
        if frame.width < 40 || frame.height < 4 {
            frame.keys = tr("Enlarge terminal", "请放大终端").into();
            return false;
        }
        if self.rows.is_empty() {
            for line in &self.lines {
                crate::tui::screen::wrap(&mut self.rows, line, frame.width);
            }
        }
        let count = self.rows.len().div_ceil(frame.height);
        frame.title = ui_format!("Review Git  {}/{}", "复核 Git  {}/{}", self.page + 1, count);
        if let Some(target) = &self.target {
            frame.title.push_str(" · ");
            frame.title.push_str(target);
        }
        frame.rows.extend(
            self.rows
                .iter()
                .skip(self.page * frame.height)
                .take(frame.height)
                .cloned(),
        );
        let last = self.page + 1 == count;
        frame.keys = if last {
            tr(
                " y confirm Git   p back   Esc cancel",
                " y 确认 Git   p 返回   Esc 取消",
            )
        } else {
            tr(
                " n next page   p back   Esc cancel",
                " n 下一页   p 返回   Esc 取消",
            )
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
            Mode::RenameConflict(request) => {
                frame.title = tr("Git recovery", "Git 恢复").into();
                for line in [
                    tr(
                        "Rename conflict. The change may be partial.",
                        "分支改名冲突，操作可能只完成了一部分。",
                    ),
                    tr(
                        "Check files, refs and registration before another change.",
                        "再次操作前请核对文件、分支引用和登记。",
                    ),
                    tr("Request ID", "请求 ID"),
                    request.as_str(),
                ] {
                    crate::tui::screen::wrap(&mut frame.rows, line, frame.width);
                }
                frame.keys = tr(
                    " f inspect worktree   Esc reconnect",
                    " f 核对工作树   Esc 重连",
                )
                .into();
            }
            Mode::Stopped { outcome, request } => {
                frame.title = tr("Git recovery", "Git 恢复").into();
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
                frame.keys = tr(" Esc reconnect", " Esc 重连").into();
            }
            Mode::Review(pages) => confirm = pages.render(&mut frame),
            Mode::Edit(action, input) => {
                frame.title = match action {
                    'b' => tr(
                        "New branch and optional start branch (default HEAD)",
                        "新分支和可选起点（默认 HEAD）",
                    ),
                    'w' => tr("Switch to local branch", "切换到本地分支"),
                    't' => tr(
                        "Managed worktree  /  local branch and exact tip OID",
                        "托管工作树  /  本地分支和完整提交 OID",
                    ),
                    _ => tr(
                        "Commit message  /  all staged rows must be selected",
                        "提交说明  /  须选择所有暂存行",
                    ),
                }
                .into();
                frame
                    .rows
                    .push(format!("> {}", serde_json::to_string(input)?));
                frame.keys = tr(" Enter preview   Esc cancel", " Enter 预览   Esc 取消").into();
            }
            Mode::Browse => {
                frame.title = tr("Git controls", "Git 操作").into();
                frame.rows = vec![
                    self.notice.clone(),
                    format!(
                        "Branch {}   HEAD {}",
                        self.status.branch.as_deref().unwrap_or("(detached)"),
                        self.status.head.as_deref().unwrap_or("(unborn)")
                    ),
                    tr("b create branch   w switch   t new worktree   r remove selected worktree", "b 新建分支   w 切换   t 新建工作树   r 删除所选工作树")
                        .into(),
                    tr("Space select files   s stage   u unstage   c commit all selected staged rows", "空格选择文件   s 暂存   u 取消暂存   c 提交已选暂存行")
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
                frame.keys = tr(
                    " j/k move   f refresh   Esc projects",
                    " j/k 移动   f 刷新   Esc 项目",
                )
                .into();
            }
        }
        frame.draw()?;
        Ok(confirm)
    }
}
