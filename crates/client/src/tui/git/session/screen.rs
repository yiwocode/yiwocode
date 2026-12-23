//! Show the active checkout and separate staged entries from remaining edits.
use super::{Board, Error, Mode, tr};
use crate::tui::{Frame, screen::wrap};
pub(super) fn changed(old: &super::Status, new: &super::Status) -> String {
    if let Some(row) = new.staged.iter().find(|r| !old.staged.contains(r)) {
        let path = &row.path;
        return ui_format!(
            "New or changed in index: {path}",
            "新增或变更的暂存项：{path}"
        );
    }
    if let Some(row) = old.staged.iter().find(|r| !new.staged.contains(r)) {
        let path = &row.path;
        return ui_format!("No longer staged: {path}", "已移出暂存区：{path}");
    }
    tr("Branch or parent changed.", "分支或父提交已变化。").into()
}
impl Board<'_> {
    pub(super) fn render(&mut self) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        if let Some((key, _)) = &self.draft.pending {
            frame.title = tr("Git result unknown", "Git 结果未知").into();
            frame.rows.push(
                tr(
                    "May have taken effect. Restore access and check the receipt.",
                    "写入可能已生效。请恢复访问后核对原回执。",
                )
                .into(),
            );
            wrap(&mut frame.rows, key, frame.width);
            frame.keys = tr(" r check receipt   Esc return", " r 核对回执   Esc 返回").into();
        } else if let Mode::Review(pages) = &mut self.view.mode {
            let ready = pages.render(&mut frame);
            frame.draw_setup()?;
            return Ok(ready);
        } else if let Mode::Edit(action, input) = &self.view.mode {
            frame.title = match action {
                'e' => tr("Commit message", "提交说明"),
                'b' => tr("New branch from HEAD", "从 HEAD 创建分支"),
                _ => tr("Switch to local branch", "切换至本地分支"),
            }
            .into();
            wrap(&mut frame.rows, &format!("> {input}▏"), frame.width);
            frame.keys = if *action == 'e' {
                tr(
                    " Enter keep message   Esc cancel",
                    " Enter 保留说明   Esc 取消",
                )
            } else {
                tr(" Enter preview   Esc cancel", " Enter 预览   Esc 取消")
            }
            .into();
        } else {
            let status = &self.view.status;
            let branch = status.branch.as_deref().unwrap_or("HEAD");
            let head = status.head.as_deref().unwrap_or("—");
            frame.title = if self.stale {
                tr("Preview invalidated", "提交预览失效")
            } else {
                tr("Review worktree commit", "核对工作树提交")
            }
            .into();
            frame.rows.push(ui_format!(
                "  {} / {branch}   Parent {head}",
                "  {} / {branch}   父提交 {head}",
                self.project
            ));
            if !self.view.notice.is_empty() {
                wrap(&mut frame.rows, &self.view.notice, frame.width)
            }
            if self.stale {
                frame.rows.push(
                    tr(
                        "  No write from this preview. Refresh and confirm a new plan.",
                        "  旧预览未执行，须刷新并重新确认。",
                    )
                    .into(),
                );
            }
            if self.overlap {
                frame
                    .rows
                    .push(tr("Writable projects may overlap.", "可写项目可能重叠。").into());
            }
            let count = status.staged.len();
            frame.rows.push(ui_format!(
                "  Staged {count} · No push · Unstaged changes stay here.",
                "  已暂存 {count} 项 · 不推送，保留未暂存内容。"
            ));
            if !self.stale && self.foreign() {
                frame.rows.push(
                    tr(
                        "  Existing staged rows locked · a review all or Esc coordinate first",
                        "  他人暂存已锁定 · a 重新核对全部或 Esc 先协调处理",
                    )
                    .into(),
                );
            }
            if !self.stale && !self.managed {
                frame.rows.push(
                    tr(
                        "  b create branch   w switch branch",
                        "  b 新建分支   w 切换分支",
                    )
                    .into(),
                )
            }
            let available = frame.height.saturating_sub(frame.rows.len() + 4).max(1);
            let start = (self.view.cursor + 1).saturating_sub(available);
            let mut focus = None;
            for (i, item) in status
                .staged
                .iter()
                .chain(&status.changes)
                .enumerate()
                .skip(start)
                .take(available)
            {
                let cursor = if i == self.view.cursor {
                    focus = Some(frame.rows.len());
                    ">"
                } else {
                    " "
                };
                let mark = if self.view.selected.contains(&i) {
                    "x"
                } else {
                    " "
                };
                let scope = if self.locked(i) {
                    tr("Locked", "锁定")
                } else if self.partial(i) {
                    tr("Partial", "部分暂存")
                } else if i < count {
                    tr("Staged", "已暂存")
                } else {
                    tr("Working", "工作区")
                };
                let stats = self
                    .patches
                    .get(&i)
                    .map(|p| {
                        let (a, b) = crate::review::totals(p);
                        format!("+{a} −{b}")
                    })
                    .unwrap_or_else(|| tr("Binary or limited", "二进制或受限").into());
                frame
                    .rows
                    .push(format!("{cursor} [{mark}] {scope}  {stats}  {}", item.path));
            }
            frame.rows.push(String::new());
            frame.rows.push(tr("  Commit message", "  提交说明").into());
            frame.rows.push(format!("    {}", self.draft.message));
            frame.keys = if self.stale {
                tr(
                    " r refresh and review   Esc coordinate first",
                    " r 刷新并核对差异   Esc 先协调处理",
                )
            } else {
                tr(
                    " j/k move Space select s stage u unstage e edit c preview r refresh Esc back",
                    " j/k 移动 空格选择 s 暂存 u 取消暂存 e 说明 c 预览 r 刷新 Esc 返回",
                )
            }
            .into();
            if let Some(i) = focus {
                frame.draw_focused(i..i + 1)?;
                return Ok(false);
            }
        }
        frame.draw_setup()?;
        Ok(false)
    }
}
