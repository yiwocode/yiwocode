//! In-place picker and context preview. Oversized disclosures require paging
//! through all rows before a fresh key can authorize transfer.
use super::{Context, Frame, Item, Panel, Snapshot, Source, Upload, tr, wrap};
use crate::tui::screen::{clean, visible};
use unicode_width::UnicodeWidthStr;

fn summary(item: &Item) -> String {
    let (origin, version, state) = match &item.source {
        Source::Device { upload, .. } => (
            tr("Device", "设备"),
            &item.info.sha256,
            match upload {
                Upload::Pending => tr("Pending upload", "待上传"),
                Upload::Stored(_) => tr("Uploaded", "已上传"),
                Upload::Unknown => tr("Storage unknown", "存储未知"),
            },
        ),
        Source::Project { version, .. } => {
            (tr("Project", "项目"), version, tr("Reference", "引用"))
        }
    };
    let range = match &item.source {
        Source::Project {
            lines: Some((a, b)),
            ..
        } if a == b => format!(":{a}"),
        Source::Project {
            lines: Some((a, b)),
            ..
        } => format!(":{a}-{b}"),
        _ => String::new(),
    };
    format!(
        "[{origin}] {}{range}  {} B  {:.8}  {state}",
        item.path, item.info.size, version
    )
}

pub(in crate::tui::live::coding) fn preview(
    ctx: &Context,
    state: &Snapshot,
    width: usize,
) -> Vec<String> {
    let mut rows = Vec::new();
    let mut add = |s: String| wrap(&mut rows, &s, width);
    if !ctx.items.is_empty() {
        add(tr(
            "─  Turn context   /   Tab /manage",
            "─  本轮上下文   /   Tab /manage",
        )
        .into());
        for item in &ctx.items {
            add(summary(item));
            if !item.sample.is_empty() {
                add(format!(
                    "   {}",
                    visible(&item.sample, width.saturating_sub(4).min(65))
                ));
            }
        }
        let b = &state.binding;
        if let (Some(a), Some(host), Some(root), Some(model)) =
            (&ctx.audience, &b.host, &b.root, &b.model)
        {
            add(format!(
                "→ {}   {} / {}",
                a.site,
                host.as_str(),
                root.as_str()
            ));
            add(format!(
                "  {} / {}   #{}",
                b.profile_id.as_str(),
                ctx.turn_model.as_deref().unwrap_or(model.as_str()),
                state.session_id.as_str()
            ));
            let mut names = a.owner.clone();
            for id in &a.others {
                names.push_str(", ");
                names.push_str(id);
            }
            add(ui_format!("Readers: {names}", "可读者：{names}"));
            if ctx.items.iter().any(Item::device) {
                add(tr(
                    "Readers with the ID can read stored files even if delivery fails.",
                    "上传后，持附件 ID 的读者可读取，即使发送失败。",
                )
                .into());
            }
        }
    }
    if let Some(id) = &ctx.turn_model {
        add(ui_format!(
            "This turn only · Model {id}",
            "仅本轮 · 模型 {id}"
        ));
    }
    if let Some(effort) = &ctx.reasoning {
        add(ui_format!(
            "This turn only · Reasoning {effort}",
            "仅本轮 · 推理强度 {effort}"
        ))
    }
    rows
}

pub(in crate::tui::live::coding) fn send_label(ctx: &Context) -> &'static str {
    if ctx
        .items
        .iter()
        .any(|i| matches!(i.upload(), Some(Upload::Unknown)))
    {
        return tr("Check upload first", "先核对上传");
    }
    if ctx
        .items
        .iter()
        .any(|i| matches!(i.upload(), Some(Upload::Pending)))
    {
        tr("Enter upload and send", "Enter 上传并发送")
    } else {
        tr("Enter send", "Enter 发送")
    }
}

impl Panel {
    pub(in crate::tui::live::coding) fn render(
        &mut self,
        frame: &mut Frame,
        ctx: &Context,
        state: &Snapshot,
        notice: &str,
        editor_start: usize,
    ) -> bool {
        let w = frame.width;
        let mut rows = Vec::new();
        let mut confirm = false;
        if !notice.is_empty() {
            wrap(&mut rows, notice, w)
        }
        let mut inline = true;
        let keys = match self {
            Self::Unavailable => tr(
                " Esc back to draft   @ insert literal @",
                " Esc 返回草稿   @ 输入文字 @",
            ),
            Self::Unresolved {
                request,
                message,
                uploads,
            } => {
                inline = false;
                wrap(
                    &mut rows,
                    &ui_format!("Outcome unknown · {request}", "结果未知 · {request}"),
                    w,
                );
                for warning in [
                    tr(
                        "This request may have run. Check history before sending anything similar.",
                        "该请求可能已执行。发送相似内容前，请先核对历史。",
                    ),
                    tr(
                        "Stopping local tracking will not cancel or resend it. A new send may duplicate work.",
                        "停止本地跟踪不会取消或重发请求。再次发送可能重复执行。",
                    ),
                ] {
                    wrap(&mut rows, warning, w);
                }
                if *message {
                    wrap(
                        &mut rows,
                        tr(
                            "The original draft will stay in this session. Tab then d to view it.",
                            "原草稿会保留在本会话中。Tab 再按 d 查看。",
                        ),
                        w,
                    );
                }
                if *uploads {
                    wrap(
                        &mut rows,
                        tr(
                            "Stored files remain readable. Use Tab /manage to check them.",
                            "已存附件仍可读取。Tab /manage 核对文件。",
                        ),
                        w,
                    );
                }
                confirm = w >= 40 && rows.len() <= frame.height;
                if confirm {
                    tr(
                        " x stop local tracking   Esc back",
                        " x 停止本地跟踪   Esc 返回",
                    )
                } else {
                    tr(" Enlarge terminal   Esc back", " 请扩大终端   Esc 返回")
                }
            }
            Self::Pick(p) => {
                let source = if p.native {
                    "@ Claude Code"
                } else if p.device {
                    tr("Device path", "设备路径")
                } else {
                    tr("@ Project files", "@ 项目文件")
                };
                wrap(&mut rows, &format!("─  {source}   {}▏", p.query), w);
                let count = p.staged.items.len();
                rows.push(ui_format!(
                    "   {count} selected · Selection does not upload",
                    "   已选 {count} 项 · 选择不上传"
                ));
                let n = frame.height.saturating_sub(rows.len() + 7).clamp(1, 6);
                for (i, path) in p
                    .paths
                    .iter()
                    .enumerate()
                    .skip((p.index + 1).saturating_sub(n))
                    .take(n)
                {
                    let mark = if i == p.index { ">" } else { " " };
                    let check = if p.checked(path).is_some() { "x" } else { " " };
                    rows.push(format!("{mark} [{check}] {path}"));
                }
                if p.paths.is_empty() {
                    rows.push(
                        tr(
                            "  No matches · Check path or access",
                            "  无匹配 · 请核对路径和权限",
                        )
                        .into(),
                    )
                }
                if let Some(item) = p.staged.items.last() {
                    wrap(&mut rows, &summary(item), w);
                    rows.push(format!("   {}", item.sample));
                }
                if super::super::claude(state) {
                    tr(
                        " Tab find with Claude Code  ↑↓ select  Enter add  Esc cancel",
                        " Tab 用 Claude Code 查找  ↑↓ 选择  Enter 添加  Esc 取消",
                    )
                } else if super::super::project_only(state) {
                    tr(
                        " ↑↓ select  Space toggle  Enter add to draft  Esc cancel",
                        " ↑↓ 选择  空格勾选  Enter 放入草稿  Esc 取消",
                    )
                } else {
                    tr(
                        " ↑↓ select  Space toggle  Tab source  Enter add to draft  Esc cancel",
                        " ↑↓ 选择  空格勾选  Tab 切换来源  Enter 放入草稿  Esc 取消",
                    )
                }
            }
            Self::Manage { index, delete } => {
                let n = frame.height.saturating_sub(10).clamp(1, 8);
                rows.push(tr("─  Manage attachments", "─  管理附件").into());
                for (i, item) in ctx
                    .items
                    .iter()
                    .enumerate()
                    .skip((*index + 1).saturating_sub(n))
                    .take(n)
                {
                    let mark = if *index == i { ">" } else { " " };
                    rows.push(format!("{mark} {}", item.info.name));
                }
                if let Some(item) = ctx.items.get(*index) {
                    if *delete {
                        // The server knows only the filename and stored ID.
                        // Keep these visible even for a long local directory.
                        wrap(&mut rows, &item.info.name, w);
                    } else {
                        wrap(&mut rows, &summary(item), w);
                    }
                    if let Some(Upload::Stored(id)) = item.upload() {
                        wrap(&mut rows, &format!("  ID  {id}"), w)
                    }
                    rows.push(format!("  {}", item.sample));
                    if *delete {
                        inline = false;
                        rows.push(
                            tr(
                                "! Delete stored file for all readers?",
                                "! 为所有读者删除已存文件？",
                            )
                            .into(),
                        );
                        confirm = rows.len() <= frame.height && w >= 40 && notice.is_empty();
                        tr(
                            " Enter delete stored file   Esc cancel",
                            " Enter 删除服务端文件   Esc 取消",
                        )
                    } else {
                        match item.upload() {
                            Some(Upload::Stored(_)) => tr(
                                " ↑↓  x detach only   r verify   d delete from server   Esc back",
                                " ↑↓  x 仅移出草稿   r 核对   d 删除服务端文件   Esc 返回",
                            ),
                            Some(Upload::Unknown) => tr(
                                " ↑↓  r check upload   x detach only   Esc back",
                                " ↑↓  r 核对上传   x 仅移出草稿   Esc 返回",
                            ),
                            _ => tr(
                                " ↑↓ select   x remove   Esc back",
                                " ↑↓ 选择   x 移除   Esc 返回",
                            ),
                        }
                    }
                } else {
                    rows.push(
                        tr(
                            "  No attachments. @ project files",
                            "  没有附件。@ 项目文件",
                        )
                        .into(),
                    );
                    tr(" Esc back", " Esc 返回")
                }
            }
            Self::Effort {
                models,
                current,
                index,
            } => {
                let b = &state.binding;
                let (model, choices) = &models[*current];
                let effort = b.effort.as_ref().map_or("", |s| s.as_str());
                wrap(
                    &mut rows,
                    &ui_format!("─  {model} · This turn only", "─  {model} · 仅本轮"),
                    w,
                );
                if *current != 0 {
                    wrap(
                        &mut rows,
                        tr(
                            "On send, this model gets your message and current Pi context including tool results. The next turn returns to the session model with the updated history.",
                            "发送时，所选模型将收到消息及当前 Pi 上下文，含工具结果。下一轮由会话模型接续更新后的历史。",
                        ),
                        w,
                    );
                }
                let n = frame.height.saturating_sub(rows.len() + 6).clamp(1, 8);
                let normal = &models[0].0;
                let default = ui_format!(
                    "Session default ({normal} · {effort})",
                    "会话默认值（{normal} · {effort}）"
                );
                for (i, choice) in std::iter::once(&default)
                    .chain(choices.iter())
                    .enumerate()
                    .skip(
                        (*index + 1)
                            .saturating_sub(n)
                            .max(usize::from(*current != 0)),
                    )
                    .take(n)
                {
                    let mark = if i == *index { ">" } else { " " };
                    let label = if choice == "default" && b.profile_id.as_str() == "claude" {
                        tr("Claude Code default", "Claude Code 默认值")
                    } else {
                        choice
                    };
                    rows.push(format!("{mark} {label}"));
                }
                if models.len() > 1 {
                    tr(
                        " ←→ model   ↑↓ reasoning   Enter apply   Esc cancel",
                        " ←→ 模型   ↑↓ 推理强度   Enter 选用   Esc 取消",
                    )
                } else {
                    tr(
                        " ↑↓ reasoning   Enter apply   Esc cancel",
                        " ↑↓ 推理强度   Enter 选用   Esc 取消",
                    )
                }
            }
            Self::Review {
                start,
                page,
                end,
                width,
            } => {
                if *width != w {
                    *start = 0;
                    *width = w;
                }
                inline = false;
                let all = preview(ctx, state, w);
                *page = frame.height.saturating_sub(rows.len()).max(1);
                *start = (*start).min(all.len().saturating_sub(1));
                *end = *start + *page >= all.len();
                rows.extend(all.into_iter().skip(*start).take(*page));
                confirm = *end && w >= 40 && rows.len() <= frame.height;
                if w < 40 {
                    tr(
                        " Widen to 43 columns · Esc back",
                        " 请扩至 43 列 · Esc 返回",
                    )
                } else if confirm {
                    frame.keys = format!(" {}   PgUp   Esc", send_label(ctx));
                    frame.rows = rows;
                    return true;
                } else {
                    tr(
                        " PgDn more   PgUp previous   Esc cancel",
                        " PgDn 下一页   PgUp 上一页   Esc 取消",
                    )
                }
            }
        };
        frame.keys = keys.into();
        if inline {
            let budget = editor_start.min(frame.rows.len());
            for row in &mut frame.rows[budget..] {
                if row.starts_with("> ") {
                    row.replace_range(..2, "  ");
                }
            }
            rows.truncate(budget);
            let start = budget.saturating_sub(rows.len());
            frame.rows.splice(start..budget, rows);
        } else {
            frame.rows = rows;
        }
        confirm
    }
}

pub(in crate::tui::live::coding) fn fits(rows: &[String], width: usize, height: usize) -> bool {
    width >= 40 && rows.len() + 5 <= height && rows.iter().all(|s| clean(s).width() <= width)
}
