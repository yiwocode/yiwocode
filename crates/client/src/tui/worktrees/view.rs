//! Bounded directory list with the full selected target below the cursor.
use super::{Picker, View, tr};
use crate::{
    Error,
    tui::{
        Frame,
        screen::{column, wrap},
    },
};

fn list(frame: &mut Frame, index: usize, rows: impl Iterator<Item = String>, reserve: usize) {
    let count = frame
        .height
        .saturating_sub(frame.rows.len() + reserve)
        .max(1);
    let start = (index + 1).saturating_sub(count);
    for (i, row) in rows.enumerate().skip(start).take(count) {
        frame
            .rows
            .push(format!("{} {row}", if i == index { ">" } else { " " }));
    }
}

impl Picker {
    pub(super) fn render(&self) -> Result<(), Error> {
        let mut frame = Frame::new()?;
        frame.title = tr(
            "Worktrees and branches   /   Online",
            "工作树与分支   /   在线",
        )
        .into();
        frame.rows.push(ui_format!(
            "{}   /   Choose a session directory",
            "{}   /   选择会话的目录",
            self.project.name
        ));
        match &self.view {
            View::Trees => self.trees_view(&mut frame),
            View::Sessions(index) => {
                frame
                    .rows
                    .push(tr("Open a session in this directory", "打开此目录中的会话").into());
                list(
                    &mut frame,
                    *index,
                    self.sessions().map(|s| {
                        format!(
                            "#{:.8}   {}   {}",
                            s.id,
                            s.profile_id.as_deref().unwrap_or_default(),
                            s.title
                        )
                    }),
                    2,
                );
                frame.keys = tr(
                    " j/k move   Enter open   s new session   Esc back",
                    " j/k 选择  Enter 打开  s 新建会话  Esc 返回",
                )
                .into();
            }
            View::Branches(rows, index) => {
                frame.rows.push(
                    tr(
                        "New worktree   /   Choose an unused local branch",
                        "新建工作树   /   选择未占用的本地分支",
                    )
                    .into(),
                );
                let new = tr("+ New branch from project HEAD", "+ 从项目 HEAD 新建分支").to_owned();
                list(
                    &mut frame,
                    *index,
                    std::iter::once(new).chain(
                        rows.iter()
                            .map(|b| format!("{:.8}   {}", b.expected_oid, b.branch)),
                    ),
                    4,
                );
                if let Some(b) = index.checked_sub(1).and_then(|i| rows.get(i)) {
                    wrap(&mut frame.rows, &b.branch, frame.width);
                }
                frame.keys = tr(
                    " j/k move   Enter select   Esc back",
                    " j/k 选择  Enter 选用  Esc 返回",
                )
                .into();
            }
            View::Rename(name) => {
                let current = self.current().branch.as_deref().ok_or(Error::Protocol)?;
                wrap(
                    &mut frame.rows,
                    &ui_format!("Rename branch {current}", "重命名分支 {current}"),
                    frame.width,
                );
                wrap(
                    &mut frame.rows,
                    &ui_format!("New branch name > {name}_", "新分支名 > {name}_"),
                    frame.width,
                );
                frame.keys = tr(
                    " Enter review rename   Esc cancel",
                    " Enter 核对改名  Esc 取消",
                )
                .into();
            }
            View::Name(name) => {
                frame.rows.push(
                    tr(
                        "New local branch from project HEAD",
                        "从项目 HEAD 新建本地分支",
                    )
                    .into(),
                );
                wrap(&mut frame.rows, &format!("> {name}_"), frame.width);
                frame.keys = tr(
                    " Enter review branch   Esc cancel",
                    " Enter 预览分支  Esc 取消",
                )
                .into();
            }
        }
        if !self.notice.is_empty() {
            wrap(&mut frame.rows, &self.notice, frame.width)
        }
        frame.draw_setup()?;
        Ok(())
    }

    fn trees_view(&self, frame: &mut Frame) {
        let columns = |name: &str, dir: &str| format!("{}  {}", column(name, 20), column(dir, 20));
        frame.rows.push(format!(
            "  {}{}",
            columns(tr("Branch", "分支"), tr("Directory", "目录")),
            tr("Status", "状态")
        ));
        let rows = self.trees.iter().enumerate().map(|(i, w)| {
            let obs = self.observed[i].as_ref();
            let branch = w
                .branch
                .as_ref()
                .or_else(|| obs.and_then(|s| s.branch.as_ref()));
            let name = branch.map_or("—", String::as_str);
            let dir = if w.default {
                tr("Default", "默认目录").to_string()
            } else {
                format!("yiwo-{:.8}", w.id)
            };
            let sessions = self.sessions.iter().filter(|s| s.workspace_id == w.id);
            let active = sessions.clone().any(|s| {
                matches!(
                    s.activity.as_deref(),
                    Some(
                        "accepted"
                            | "running"
                            | "dispatched"
                            | "cancelling"
                            | "waiting_approval"
                            | "waiting_input"
                    )
                )
            });
            let busy = w.busy == Some(true) || sessions.count() > 0;
            let state = if active {
                tr("Running", "运行中")
            } else if busy {
                tr("In use", "已占用")
            } else {
                ""
            };
            let changes = match obs {
                Some(s) if s.dirty => tr("Modified", "有改动"),
                Some(_) if busy => "",
                Some(_) => tr("Clean", "干净"),
                None => tr("Check status", "待核对"),
            };
            let gap = if state.is_empty() || changes.is_empty() {
                ""
            } else {
                " "
            };
            format!("{}{state}{gap}{changes}", columns(name, &dir))
        });
        list(frame, self.selected, rows, 12);
        let ws = self.current();
        let obs = self.observed[self.selected].as_ref();
        frame.rows.push(String::new());
        frame.rows.push(tr("Selected directory", "所选目录").into());
        let directory = if ws.default {
            tr("Project root", "项目根目录").into()
        } else {
            format!("yiwo-{}", ws.id)
        };
        wrap(&mut frame.rows, &format!("  {directory}"), frame.width);
        if let Some(branch) = &ws.branch {
            wrap(&mut frame.rows, &format!("  {branch}"), frame.width);
        }
        if let Some(oid) = obs.and_then(|s| s.head.as_deref()) {
            frame.rows.push(ui_format!(
                "  Separate index   /   HEAD {oid:.8}",
                "  独立索引   /   最近提交 {oid:.8}"
            ));
        }
        frame.rows.push(String::new());
        frame.rows.push(
            tr(
                "Other sessions keep their directories and continue running.",
                "其他会话保留原目录并继续运行。",
            )
            .into(),
        );
        if ws.writable_overlap || ws.busy == Some(true) || self.sessions().next().is_some() {
            frame.rows.push(
                tr(
                    "! Shared directory · Concurrent writes may conflict.",
                    "! 共用目录，同时写入可能冲突。",
                )
                .into(),
            );
        }
        let git = self.observed[0].is_some();
        if !ws.default {
            frame.rows.push(
                tr(
                    "Commit in session review. This worktree keeps its registered branch.",
                    "可在会话审阅中提交，此工作树固定使用登记分支。",
                )
                .into(),
            );
        } else if !git {
            frame.rows.push(
                tr(
                    "Git unavailable. Use the current directory or refresh.",
                    "Git 不可用，可使用当前目录或刷新。",
                )
                .into(),
            );
        }
        let select = if self.from_room && self.sessions().next().is_some() {
            tr("Enter open   s new session", "Enter 打开  s 新建会话")
        } else {
            tr("Enter use", "Enter 选用")
        };
        let new = if git && self.trees[0].git_write {
            tr("  n new tree", "  n 新建工作树")
        } else {
            ""
        };
        let remove = if !ws.default && ws.git_write {
            tr("  b rename  r remove", "  b 改名  r 移除")
        } else {
            ""
        };
        frame.keys = ui_format!(
            " j/k  {select}{new}{remove}  f refresh  Esc back",
            " j/k  {select}{new}{remove}  f 刷新  Esc 返回"
        );
    }
}

#[test]
fn status_columns_align_for_active_idle_and_free_trees() {
    use super::{Observation, Workspace};
    use crate::presentation;
    use serde_json::json;
    use unicode_width::UnicodeWidthStr;

    let tree = |id: &str, default, busy| Workspace {
        id: id.into(),
        default,
        branch: Some(format!("branch/{id}")),
        busy,
        expected_oid: None,
        writable_overlap: false,
        execute: true,
        git_write: true,
    };
    let picker = Picker {
        project: serde_json::from_value(json!({
            "id":"project", "name":"Atlas", "workspaceId":"main", "revision":1, "aclRevision":1
        }))
        .unwrap(),
        trees: vec![
            tree("main", true, None),
            tree("blue", false, Some(true)),
            tree("linked", false, Some(true)),
            tree("clean", false, Some(false)),
        ],
        sessions: ["main", "blue"]
            .into_iter()
            .map(|id| {
                serde_json::from_value(json!({
                    "id":id, "workspaceId":id, "title":"Session", "revision":1, "lastSeq":1,
                    "state":"active", "activity":(id=="blue").then_some("running")
                }))
                .unwrap()
            })
            .collect(),
        selected: 1,
        observed: [true, true, false, false]
            .into_iter()
            .map(|dirty| {
                Some(Observation {
                    branch: None,
                    head: None,
                    revision: 1,
                    dirty,
                })
            })
            .collect(),
        view: View::Trees,
        notice: String::new(),
        from_room: true,
    };
    let scope = presentation::Scope::enter();
    let mut prefs = presentation::current();
    for chinese in [true, false] {
        prefs.chinese = chinese;
        scope.apply(prefs);
        for (width, height) in [(77, 20), (117, 32)] {
            let mut frame = Frame {
                width,
                height,
                rows: vec![],
                title: String::new(),
                keys: String::new(),
            };
            picker.trees_view(&mut frame);
            let labels = [
                tr("Status", "状态"),
                tr("In use Modified", "已占用 有改动"),
                tr("Running Modified", "运行中 有改动"),
                tr("In use", "已占用"),
                tr("Clean", "干净"),
            ];
            for (row, label) in frame.rows[..labels.len()].iter().zip(labels) {
                let (prefix, _) = row.split_once(label).expect("missing workspace status");
                assert_eq!(prefix.width(), 44, "{width} columns: {row}");
            }
        }
    }
}
