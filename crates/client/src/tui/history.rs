//! Require a visible, complete confirmation before changing access or state.
use super::{Frame, Key};
use crate::presentation::text as tr;
use crate::sessions::history::{Change, Members, member};

pub(super) fn change_label(change: &Change) -> &'static str {
    match change {
        Change::Archive => tr("archive", "归档"),
        Change::Reopen => tr("reopen", "重新打开"),
        _ => change.name(),
    }
}

pub(super) struct Import {
    pub origin: Option<Box<Project>>,
    pub source: String,
    pub project: String,
    pub workspace: String,
    pub selector: String,
}

pub(super) fn confirm(frame: &mut Frame, keys: String) -> bool {
    use unicode_width::UnicodeWidthStr;
    let fits = frame.rows.len() <= frame.height
        && frame
            .rows
            .iter()
            .all(|s| super::screen::clean(s).width() <= frame.width)
        && keys.width() <= frame.width;
    frame.keys = if fits {
        keys
    } else {
        tr(" Enlarge terminal ", " 请放大终端 ").into()
    };
    fits
}

impl Import {
    pub(super) fn render(&self, frame: &mut Frame) -> bool {
        frame.title = tr("Import offline history", "导入离线历史").into();
        frame.rows = vec![
            ui_format!("Project    {}", "项目      {}", self.project),
            ui_format!("Workspace  {}", "工作区    {}", self.workspace),
            tr("History selector", "历史选择器").into(),
            self.selector.clone(),
            tr(
                "Repeat to open the same read-only timeline.",
                "重复操作会打开同一只读时间线。",
            )
            .into(),
        ];
        confirm(
            frame,
            tr(" y import   Esc cancel ", " y 导入   Esc 取消 ").into(),
        )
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
    acp: bool,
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
        let imported = members.imported;
        Self {
            members,
            index: 0,
            step: Step::List,
            archived: state.state.as_str() == "archived",
            history,
            acp: profile == "acp",
            shareable: imported || history || profile == "mock" || profile.starts_with("mock-"),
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

    pub(super) fn render(&self, frame: &mut Frame, sid: &str, title: &str) -> bool {
        frame.title = tr("Session settings", "会话设置").into();
        if self.acp {
            frame
                .rows
                .push(ui_format!("Title    {title}", "标题  {title}"));
        }
        frame.rows.push(ui_format!("Session  {sid}", "会话  {sid}"));
        match &self.step {
            Step::List => {
                let state = if self.acp && self.archived {
                    tr("o verify and reopen ACP", "o 核对并重新打开 ACP")
                } else if self.archived {
                    tr("o reopen", "o 重新打开")
                } else if self.acp {
                    tr("a archive and end ACP session", "a 归档并结束 ACP 会话")
                } else if self.history {
                    tr("a archive   u resume offline", "a 归档   u 恢复离线会话")
                } else {
                    tr("a archive", "a 归档")
                };
                frame.rows.push(state.into());
                if self.shareable {
                    frame.rows.push(
                        tr(
                            "g grant view   x revoke selected   j/k move",
                            "g 授予查看权   x 撤销所选权限   j/k 移动",
                        )
                        .into(),
                    );
                    if self.members.items.is_empty() {
                        frame.rows.push(tr("No viewers", "没有查看者").into());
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
                            tr("Control", "控制")
                        } else {
                            tr("View only", "仅查看")
                        };
                        frame.rows.push(format!("{mark} {}   {scope}", v.user_id));
                    }
                }
                frame.keys = tr(" Esc back ", " Esc 返回 ").into();
            }
            Step::Target(target) => {
                frame.rows.push(ui_format!(
                    "Project member ID  {target}",
                    "项目成员 ID  {target}"
                ));
                if !target.is_empty() && !member(target) {
                    frame
                        .rows
                        .push(tr("Invalid project member ID", "项目成员 ID 无效").into());
                }
                frame.keys = tr(" Enter review   Esc cancel ", " Enter 复核   Esc 取消 ").into();
            }
            Step::Confirm(change) => {
                frame.rows.push(ui_format!(
                    "Revision  {}",
                    "版本  {}",
                    self.revision(change)
                ));
                if let Some(target) = change.member() {
                    frame.rows.push(ui_format!(
                        "Project member ID  {target}",
                        "项目成员 ID  {target}"
                    ));
                    if matches!(change, Change::Share(_)) {
                        frame.rows.push(
                            tr("View past and future messages.", "可查看过去和以后的消息。").into(),
                        );
                        frame.rows.push(
                            tr(
                                "Known attachment IDs allow reads before sending.",
                                "知道附件 ID 即可在发送消息之前读取附件。",
                            )
                            .into(),
                        );
                        frame.rows.push(
                            tr("No upload, control or approval.", "不能上传、控制或审批。").into(),
                        );
                    } else {
                        frame.rows.push(
                            tr(
                                "End access. Already received data cannot be recalled.",
                                "终止访问。已收到的数据无法撤回。",
                            )
                            .into(),
                        );
                    }
                } else if matches!(change, Change::Resume) {
                    frame.rows.push(
                        tr(
                            "Verify offline position only. History stays read only.",
                            "仅核对离线位置。历史仍为只读。",
                        )
                        .into(),
                    );
                } else if self.acp && matches!(change, Change::Reopen) {
                    frame.rows.push(
                        tr(
                            "Verify peer and text-only history. No messages sent.",
                            "核对原对端和完整的纯文本历史，不发送消息。",
                        )
                        .into(),
                    );
                } else if matches!(change, Change::Archive) {
                    frame.rows.push(
                        if self.acp {
                            tr(
                                "Stops ACP. No history load or non-text replay means read-only.",
                                "停止 ACP。对端不支持加载历史或回放含非文本记录时，归档将保持只读。",
                            )
                        } else {
                            tr("Existing viewers keep access.", "现有查看者保留访问权限。")
                        }
                        .into(),
                    );
                }
                return confirm(
                    frame,
                    ui_format!(
                        " y confirm {}   Esc cancel ",
                        " y 确认 {}   Esc 取消 ",
                        change_label(change)
                    ),
                );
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

use super::{
    navigation::Action,
    screen::{column, wrap},
};
use crate::{projects::Project, sessions::history::History};

pub(super) struct Browser {
    project: Project,
    items: Vec<History>,
    refusal: Option<String>,
    query: String,
    index: usize,
    pub searching: bool,
    review: bool,
}

impl Browser {
    pub(super) fn new(project: Project, items: Vec<History>) -> Self {
        Self {
            project,
            items,
            query: String::new(),
            refusal: None,
            index: 0,
            searching: false,
            review: false,
        }
    }

    pub(super) fn refused(project: Project, source: String) -> Self {
        let mut view = Self::new(project, Vec::new());
        view.refusal = Some(source);
        view
    }
    fn results(&self) -> impl Iterator<Item = &History> {
        let term = self.query.trim().to_lowercase();
        self.items.iter().filter(move |h| {
            h.preview
                .as_ref()
                .is_some_and(|p| p.title.to_lowercase().contains(&term))
        })
    }

    pub(super) fn render(&self, frame: &mut Frame) -> bool {
        frame.title = tr("Restore native history", "恢复原生历史").into();
        let items: Vec<_> = self.results().collect();
        let selected = items.get(self.index);
        let source = match selected
            .map(|h| h.source.as_str())
            .or(self.refusal.as_deref())
        {
            Some("acp") => "ACP",
            Some("claude") => "Claude Code",
            Some("rpi") => "RPi",
            _ => tr("History", "历史"),
        };
        frame.rows.push(format!(
            "{}  /  {}    {}",
            self.project.name,
            source,
            tr("Recent history", "近期历史")
        ));
        if self.refusal.is_some() {
            wrap(
                &mut frame.rows,
                tr(
                    "Link not confirmed. Check existing sessions and the host writer before retrying.",
                    "未确认关联。请先核对已有会话和主机写入进程。",
                ),
                frame.width,
            );
            frame.keys = tr(" r check again   Esc home ", " r 重新检查   Esc 首页 ").into();
            return false;
        }
        if !self.review {
            if self.searching || !self.query.is_empty() {
                frame
                    .rows
                    .push(ui_format!("Search   {}", "查找   {}", self.query));
            }
            let limit = frame.height.saturating_sub(11).max(1);
            let offset = (self.index + 1).saturating_sub(limit);
            for (index, item) in items.iter().enumerate().skip(offset).take(limit) {
                let Some(p) = &item.preview else { continue };
                let label = match item.state.as_str() {
                    "available" => tr("Resumable", "可恢复"),
                    "external" => tr("Occupied", "占用中"),
                    "unsupported" => tr("Record only", "仅记录"),
                    _ => tr("Check host", "待核实"),
                };
                let when = if p.updated_at == 0 {
                    String::new()
                } else {
                    crate::presentation::recorded(p.updated_at / 1000)
                };
                frame.rows.push(format!(
                    "{} {}  {}  {}",
                    if index == self.index { ">" } else { " " },
                    column(&p.title, frame.width.saturating_sub(46).clamp(8, 38)),
                    column(label, 13),
                    when
                ));
            }
        }
        frame.keys = if self.searching {
            tr(
                " Enter finish search   Esc clear ",
                " Enter 完成查找   Esc 清除 ",
            )
        } else {
            tr(
                " j/k move   / search   r recheck   Enter options   Esc home ",
                " j/k 选择   / 查找   r 复查   Enter 恢复选项   Esc 首页 ",
            )
        }
        .into();
        let Some(h) = selected else {
            frame
                .rows
                .push(tr("No matching authorized histories", "没有匹配的已授权历史").into());
            return false;
        };
        let Some(p) = &h.preview else { return false };
        frame.rows.push(String::new());
        wrap(&mut frame.rows, &p.title, frame.width);
        wrap(
            &mut frame.rows,
            &ui_format!("  Source   {source}  {}", "  来源   {source}  {}", p.model),
            frame.width,
        );
        wrap(
            &mut frame.rows,
            &ui_format!("  Folder   {}", "  目录   {}", p.root),
            frame.width,
        );
        if !p.note.is_empty() {
            wrap(
                &mut frame.rows,
                &ui_format!("  Note     {}", "  摘要   {}", p.note),
                frame.width,
            );
        }
        frame.rows.push(String::new());
        let help = match h.state.as_str() {
            "available" if self.review && h.source == "claude" => tr(
                "Link text once. Sending continues this Claude Code conversation. A server restart ends native access.",
                "关联一次文本历史。发送消息会延续原 Claude Code 上下文。服务重启后无法再使用此原生绑定。",
            ),
            "available" if self.review => tr(
                "Link once. Only sending runs RPi in the original context.",
                "重复关联会打开同一会话。发送消息时才在原上下文中运行 RPi。",
            ),
            "available" => tr(
                "Resume keeps the original context. Records are read-only.",
                "恢复会延续原生上下文。只读记录不支持继续运行。",
            ),
            "external" => tr(
                "Wait for the writer to release this session.",
                "请等待外部写入者释放会话。",
            ),
            "unsupported" => tr(
                "Open archive, then F4 to verify the original ACP session.",
                "打开归档后，按 F4 核对原 ACP 会话。",
            ),
            _ => tr("Check the history on the host.", "请在主机核对历史。"),
        };
        wrap(&mut frame.rows, help, frame.width);
        if self.review {
            frame.title = tr("Resume options", "恢复选项").into();
            return confirm(
                frame,
                tr(
                    " y link and open   Esc cancel ",
                    " y 关联并打开   Esc 取消 ",
                )
                .into(),
            );
        }
        if !self.searching && h.state != "available" {
            frame.keys = if p.session_id.is_some() {
                tr(
                    " j/k move   / search   r recheck   Enter record   Esc home ",
                    " j/k 选择   / 查找   r 复查   Enter 记录   Esc 首页 ",
                )
            } else {
                tr(
                    " j/k move   / search   r recheck   Esc home ",
                    " j/k 选择   / 查找   r 复查   Esc 首页 ",
                )
            }
            .into();
        }
        false
    }

    pub(super) fn input(&mut self, key: Key, confirmed: bool) -> Option<Action> {
        if self.searching {
            match key {
                Key::Esc => {
                    self.searching = false;
                    self.query.clear();
                }
                Key::Enter => self.searching = false,
                Key::Backspace => {
                    self.query.pop();
                }
                Key::Char(c) if !c.is_control() && self.query.len() < 128 => self.query.push(c),
                _ => (),
            }
            self.index = 0;
        } else if self.review {
            match key {
                Key::Esc => self.review = false,
                Key::Char('y') if confirmed => {
                    let entry = self.results().nth(self.index)?;
                    return Some(Action::Import(Import {
                        origin: Some(Box::new(self.project.clone())),
                        source: entry.source.clone(),
                        project: self.project.id.clone(),
                        workspace: self.project.workspace_id.clone(),
                        selector: entry.id.clone(),
                    }));
                }
                _ => (),
            }
        } else {
            match key {
                Key::Esc => return Some(Action::Home),
                Key::Char('r') => return Some(Action::Histories(self.project.clone())),
                Key::Char('/') if self.refusal.is_none() => self.searching = true,
                Key::Char('j') | Key::Down if self.index + 1 < self.results().count() => {
                    self.index += 1
                }
                Key::Char('k') | Key::Up => self.index = self.index.saturating_sub(1),
                Key::Enter => {
                    let entry = self.results().nth(self.index)?;
                    if let Some(id) = entry.preview.as_ref()?.session_id.clone() {
                        return Some(Action::Attach(id));
                    }
                    self.review = entry.state == "available";
                }
                _ => (),
            }
        }
        None
    }
}

#[test]
fn history_recheck_refreshes_the_same_project_without_opening_a_session() {
    let project: Project = serde_json::from_value(serde_json::json!({
        "id":"1".repeat(32),"name":"Atlas","workspaceId":"2".repeat(32),"revision":1,"aclRevision":1
    }))
    .unwrap();
    let mut browser = Browser::new(project.clone(), Vec::new());
    assert!(
        matches!(browser.input(Key::Char('r'),false),Some(Action::Histories(p)) if p.id==project.id)
    );
    browser.searching = true;
    assert!(browser.input(Key::Char('r'), false).is_none());
    assert_eq!(browser.query, "r");
}
