//! A resize resets the read position. Only the last fully drawn page can consent.
use super::{Error, Frame, Key, Mode, Snapshot, Value};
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

fn provider(id: &str) -> &str {
    match id {
        "claude" => "Claude Code",
        "rpi" => "RPi",
        _ => id,
    }
}

pub(super) fn context(
    rows: &mut Vec<String>,
    width: usize,
    state: &Snapshot,
    title: &str,
    target: &str,
    mode: Mode,
) {
    let b = &state.binding;
    let (Some(host), Some(root)) = (&b.host, &b.root) else {
        return;
    };
    let source = provider(b.profile_id.as_str());
    let target = provider(target);
    wrap(
        rows,
        &ui_format!(
            "! Same platform session   {source} → {target}",
            "! 同一平台会话   {source} → {target}"
        ),
        width,
    );
    wrap(
        rows,
        &format!(
            "  {} / {}  ·  {} #{:.6}",
            host.as_str(),
            root.as_str(),
            title,
            state.session_id.as_str()
        ),
        width,
    );
    let mark = |m| if mode == m { "[x]" } else { "[ ]" };
    wrap(
        rows,
        &format!(
            "  {}    {} Summary    {} Empty    {} Full",
            tr("Scope", "范围"),
            mark(Mode::Summary),
            mark(Mode::Empty),
            mark(Mode::Full)
        ),
        width,
    );
}

fn list(value: &Value) -> String {
    let values: Vec<_> = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if values.is_empty() {
        tr("None", "无").into()
    } else {
        values.join(", ")
    }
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
    pub fn render(&self, frame: &mut Frame, s: &Snapshot, title: &str) -> bool {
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
        let native = p["targetEffort"].is_string();
        if native {
            let mode = match p["transfer"]["mode"].as_str() {
                Some("Full") => Mode::Full,
                Some("Empty") => Mode::Empty,
                _ => Mode::Summary,
            };
            context(
                &mut rows,
                w,
                s,
                title,
                p["targetIdentity"].as_str().unwrap_or_default(),
                mode,
            );
            rows.push(String::new());
            rows.push(tr("Exact transfer", "即将发送的全部内容").into());
            wrap(&mut rows, &escaped(&p["transfer"]), w);
            rows.push(tr("[End of preview]", "[预览结束]").into());
            for line in [
                ui_format!("Current  {} · tools {}","当前  {} · 工具 {}",p["sourceModel"].as_str().unwrap_or_default(),list(&p["sourceTools"])),
                ui_format!("Target   {} / {} · tools {}","目标  {} / {} · 工具 {}",p["targetModel"].as_str().unwrap_or_default(),p["targetEffort"].as_str().unwrap_or_default(),list(&p["targetTools"])),
                tr("New context without history. Target can read working files and project settings.","全新上下文，不继承历史。目标可读取工作目录和项目设置。").into(),
                tr("Owner can execute. Shares retain view access. No approvals or control transfer.","所有者可执行，共享者保留查看权。不转交审批和控制权。").into(),
                ui_format!("Queue stays on source · {}","队列保留在来源端 · {}",list(&p["heldEntryIds"])),
                tr("Check private data. Host account usage may incur fees. Cost and tokens unknown.","请检查隐私数据。使用主机账号，可能产生费用。费用和令牌数未知。").into(),
            ]{wrap(&mut rows,&line,w);}
            if let Some(last) = p["previousCoverage"].as_u64() {
                wrap(
                    &mut rows,
                    &ui_format!(
                        "Last departure #{last} · Unsynced turns  {}",
                        "上次离开 #{last} · 未同步轮次  {}",
                        list(&p["missingTurnIds"])
                    ),
                    w,
                );
            }
            wrap(
                &mut rows,
                &ui_format!(
                    "Expires {} · {} / {} bytes",
                    "到期 {} · {} / {} 字节",
                    self.expiry,
                    p["transferBytes"],
                    p["capacityBytes"]
                ),
                w,
            );
            wrap(
                &mut rows,
                tr(
                    "Nothing sent. Cancel keeps the current provider. Changes need a new preview.",
                    "尚未发送。取消保留当前绑定。范围改变后需重新预览。",
                ),
                w,
            );
        } else {
            for line in [
            ui_format!("Server  {}   Session  {}","服务  {}   会话  {}",s.server_id.as_str(),s.session_id.as_str()),
            ui_format!("Binding  {}   Through {}   Revision {}","绑定  {}   进度 {}   版本 {}",p["sourceBindingId"],p["sourceThroughSeq"],p["revision"]),
            ui_format!("From  {}@{}  {}  tools {}","来源  {}@{}  {}  工具 {}",p["sourceProfileId"],p["sourceProfileRevision"],p["sourceModel"],p["sourceTools"]),
            ui_format!("To  {}  {}  tools {}   {}","目标  {}  {}  工具 {}   {}",p["targetIdentity"],p["targetModel"],p["targetTools"],p["capabilityChanges"]),
            if let Some(effort)=p["targetEffort"].as_str(){ui_format!("New context · host account · {effort}. Check private data. No tools approved.","新上下文 · 主机账号 · {effort}。请核对隐私数据。不批准任何工具。")}else{tr("New context without earlier history. Local Mock, no external account. Check private data.","新上下文不继承之前的历史。本地 Mock 不使用外部账号。请核对隐私数据。").into()},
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
        frame.keys = if native && last {
            tr(
                " m scope   j/k scroll   c confirm switch   Esc cancel ",
                " m 切换范围   j/k 滚动   c 确认切换   Esc 取消 ",
            )
        } else if native {
            tr(
                " m scope   j/k scroll   PgDn next   Esc cancel ",
                " m 切换范围   j/k 滚动   PgDn 下一页   Esc 取消 ",
            )
        } else if last {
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
            Key::PageDown | Key::Char('j') if page + 1 < pages => self.page.set(page + 1),
            Key::PageUp | Key::Char('k') => self.page.set(page.saturating_sub(1)),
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
