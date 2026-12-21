//! A resize resets the read position. Only the last fully drawn page can consent.
use super::{Error, Frame, Key, Snapshot, Value};
use crate::presentation::text as tr;
use crate::tui::screen::wrap;
use std::cell::Cell;
use unicode_width::UnicodeWidthChar;

pub(super) struct Review {
    pub data: Value,
    expiry: String,
    page: Cell<usize>,
    layout: Cell<(usize, usize, usize)>,
}

// Keep the compact transfer recoverable as JSON even when a terminal would
// interpret directional or invisible control characters.
fn escaped(value: &Value) -> String {
    let mut out = String::new();
    for c in value.to_string().chars() {
        if !crate::inputs::visible(c.encode_utf8(&mut [0; 4])) || c.width() == Some(0) {
            for code in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{code:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

impl Review {
    pub fn new(data: Value) -> Result<Self, Error> {
        let expiry =
            crate::presentation::event_time(data["expiresAt"].as_str().ok_or(Error::Protocol)?)?;
        Ok(Self {
            expiry,
            data,
            page: Cell::default(),
            layout: Cell::default(),
        })
    }
    pub fn render(&self, frame: &mut Frame, s: &Snapshot) -> bool {
        let p = &self.data;
        let w = frame.width;
        let h = frame.height;
        frame.title = tr("Review transfer", "复核交接").into();
        if w < 68 || h < 10 {
            self.layout.set((0, 0, 0));
            frame.keys = tr(" Enlarge terminal   Esc cancel ", " 请放大终端   Esc 取消 ").into();
            return false;
        }
        let mut rows = Vec::new();
        for line in [
            ui_format!("Server  {}   Session  {}","服务  {}   会话  {}",s.server_id.as_str(),s.session_id.as_str()),
            ui_format!("Binding  {}   Through {}   Revision {}","绑定  {}   进度 {}   版本 {}",p["sourceBindingId"],p["sourceThroughSeq"],p["revision"]),
            ui_format!("From  {}@{}  {}  tools {}","来源  {}@{}  {}  工具 {}",p["sourceProfileId"],p["sourceProfileRevision"],p["sourceModel"],p["sourceTools"]),
            ui_format!("To  {}  {}  tools {}   {}","目标  {}  {}  工具 {}   {}",p["targetIdentity"],p["targetModel"],p["targetTools"],p["capabilityChanges"]),
            tr("New context without earlier history. Local Mock, no external account. Check private data.","新上下文不继承之前的历史。本地 Mock 不使用外部账号。请核对隐私数据。").into(),
            tr("Target can read the working directory and project settings. Extra usage possible. Cost and tokens unknown.","目标可读取工作目录和项目设置。可能产生额外用量，费用和令牌数未知。").into(),
            tr("Owner can execute. Shares keep view access. Control grants and approvals do not transfer.","所有者可执行操作，共享者保留查看权限。控制权与审批不会转移。").into(),
            ui_format!("Queue stays on source  {}","队列保留在来源端  {}",p["heldEntryIds"]),
            ui_format!("Last departure  {}   Unsynced turns  {}","上次离开  {}   未同步轮次  {}",p["previousCoverage"],p["missingTurnIds"]),
            ui_format!("Expires  {}   {} / {} bytes","到期原值  {}   {} / {} 字节",p["expiresAt"],p["transferBytes"],p["capacityBytes"]),
            ui_format!("Local expiry  {}","本地到期时间  {}",self.expiry),
            ui_format!("Exact transfer  {}","交接原文  {}",escaped(&p["transfer"])),
        ] {
            wrap(&mut rows,&line,w);
        }
        let pages = rows.len().div_ceil(h);
        if self.layout.replace((w, h, pages)) != (w, h, pages) {
            self.page.set(0);
        }
        let page = self.page.get();
        frame.title = ui_format!(
            "Review transfer   {} / {pages}",
            "复核交接   {} / {pages}",
            page + 1
        );
        frame.rows = rows.into_iter().skip(page * h).take(h).collect();
        let last = page + 1 == pages;
        frame.keys = if last {
            tr(
                " y confirm switch   PgUp previous   Esc cancel ",
                " y 确认切换   PgUp 上一页   Esc 取消 ",
            )
        } else {
            tr(
                " PgDn next   PgUp previous   Esc cancel ",
                " PgDn 下一页   PgUp 上一页   Esc 取消 ",
            )
        }
        .into();
        last
    }

    pub fn navigate(&self, key: Key) {
        let (_, _, pages) = self.layout.get();
        let page = self.page.get();
        match key {
            Key::PageDown if page + 1 < pages => self.page.set(page + 1),
            Key::PageUp => self.page.set(page.saturating_sub(1)),
            _ => (),
        }
    }

    pub fn ready(&self) -> std::io::Result<bool> {
        let frame = Frame::new()?;
        let (w, h, pages) = self.layout.get();
        Ok((w, h) == (frame.width, frame.height) && self.page.get() + 1 == pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrap_preserves_the_json_without_terminal_controls() {
        let value = serde_json::json!({"firstMessage":"新\n\u{202e}\u{1b} \u{301} \u{e0001}\\end"});
        let safe = escaped(&value);
        assert!(crate::inputs::visible(&safe));
        for width in [3, 12, 68] {
            let mut rows = Vec::new();
            wrap(&mut rows, &safe, width);
            assert_eq!(
                serde_json::from_str::<Value>(&rows.concat()).unwrap(),
                value
            );
            assert!(
                rows.iter()
                    .all(|s| s.chars().map(|c| c.width().unwrap_or(1)).sum::<usize>() <= width)
            );
        }
    }
}
