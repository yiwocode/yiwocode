//! Add bounded context above the current file without conferring authorship.
use super::{Access, Error, Page, Position, Query};
use crate::{presentation::text as tr, review::Reported};
use std::collections::HashSet;

pub(super) fn counts(patch: &str) -> String {
    let (added, removed) = crate::review::totals(patch);
    format!("+{added} −{removed}")
}

impl Access<'_> {
    pub(super) async fn overview(
        &self,
        position: &Position,
        page: &Page,
    ) -> Result<Vec<String>, Error> {
        let mut lines = Vec::new();
        let files: &[Reported] = match page {
            Page::Reports(rows, _) => rows,
            Page::Diff(diff) if !diff.report.is_empty() => &diff.report,
            Page::File(_) if position.quote.is_some() => {
                let path = position.folder();
                let Query::Read { path: current, .. } = &position.query else {
                    return Ok(lines);
                };
                let name = current.rsplit('/').next().unwrap_or(current);
                lines.push(ui_format!(
                    "  Workspace files  /{path}",
                    "  项目文件  /{path}"
                ));
                match self.load(&Query::Tree { path, cursor: None }).await {
                    Ok(Page::Tree(list)) => {
                        let start = list
                            .items
                            .iter()
                            .position(|e| e.name == name)
                            .unwrap_or(0)
                            .saturating_sub(2);
                        for entry in list.items.iter().skip(start).take(5) {
                            let prefix = if entry.name == name { ">" } else { " " };
                            let suffix = if entry.kind == "directory" { "/" } else { "" };
                            lines.push(format!("{prefix} {}{suffix}", entry.name));
                        }
                    }
                    Err(Error::Status(400 | 422) | Error::RateLimited) => self.verify().await?,
                    Err(e) => return Err(e),
                    _ => return Err(Error::Protocol),
                }
                lines.push(ui_format!("  Preview  {current}", "  只读预览  {current}"));
                return Ok(lines);
            }
            _ => return Ok(lines),
        };
        if files.is_empty() {
            return Ok(lines);
        }
        let status = match self.load(&Query::Status {}).await {
            Ok(Page::Status(status)) => Some(status),
            Err(Error::Status(400 | 422) | Error::RateLimited) => {
                self.verify().await?;
                None
            }
            Err(e) => return Err(e),
            _ => return Err(Error::Protocol),
        };
        for group in files.chunk_by(|a, b| a.seq == b.seq) {
            let total = group.len();
            let turn = &group[0].turn[..6];
            let other = if let Some(status) = &status {
                let other = status
                    .staged
                    .iter()
                    .chain(&status.changes)
                    .map(|item| &item.path)
                    .filter(|path| !group.iter().any(|f| &f.path == *path))
                    .collect::<HashSet<_>>()
                    .len();
                ui_format!("Other worktree paths: {other}", "工作树另有 {other} 项")
            } else {
                tr("Worktree unavailable", "工作树不可用").to_owned()
            };
            lines.push(ui_format!(
                "  Report #{turn} · {total} files   {other}",
                "  报告 #{turn} · {total} 个文件   {other}"
            ));
        }
        if let Page::Diff(diff) = page {
            let group = files;
            let total = group.len();
            let start = group
                .iter()
                .position(|f| f.path == diff.path)
                .unwrap_or(0)
                .saturating_sub(2);
            for (i, file) in group.iter().enumerate().skip(start).take(5) {
                let selected = file.path == diff.path;
                let marker = if selected { ">" } else { " " };
                let stats = counts(if selected {
                    diff.patch.as_deref().unwrap_or("")
                } else {
                    &file.patch
                });
                lines.push(format!(
                    "{marker} {}/{total} {}   {stats}",
                    i + 1,
                    file.path
                ));
            }
        }
        Ok(lines)
    }
}
