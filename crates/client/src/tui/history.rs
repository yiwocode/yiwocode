//! Require a visible, complete confirmation before changing access or state.
use super::{Frame, Key};
use crate::presentation::text as tr;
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
        Self {
            members,
            index: 0,
            step: Step::List,
            archived: state.state.as_str() == "archived",
            history,
            acp: profile == "acp",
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
                let state = if self.archived {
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
                } else if matches!(change, Change::Archive) {
                    frame.rows.push(
                        if self.acp {
                            tr(
                                "Stops ACP permanently. Reopen restores the record only.",
                                "永久停止 ACP。重新打开仅恢复记录。",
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
                        if self.acp && matches!(change, Change::Archive) {
                            tr("archive", "归档")
                        } else {
                            change.name()
                        }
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
