//! A resize resets the read position. Only the last fully drawn page can consent.
use super::{Frame, Key, Snapshot, Value};
use std::cell::Cell;
use unicode_width::UnicodeWidthChar;

pub(super) struct Review {
    pub data: Value,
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

fn wrap(rows: &mut Vec<String>, line: &str, width: usize) {
    let mut remaining = width;
    let mut row = String::new();
    for c in line.chars() {
        let n = c.width().unwrap_or(1);
        if remaining < n {
            rows.push(std::mem::take(&mut row));
            remaining = width;
        }
        row.push(c);
        remaining -= n;
    }
    rows.push(row);
}

impl Review {
    pub fn new(data: Value) -> Self {
        Self {
            data,
            page: Cell::default(),
            layout: Cell::default(),
        }
    }
    pub fn render(&self, frame: &mut Frame, s: &Snapshot) -> bool {
        let p = &self.data;
        let w = frame.width;
        let h = frame.height;
        frame.title = "Review transfer".into();
        if w < 68 || h < 10 {
            self.layout.set((0, 0, 0));
            frame.keys = " Enlarge terminal   Esc cancel ".into();
            return false;
        }
        let mut rows = Vec::new();
        for line in [
            format!("Server  {}   Session  {}",s.server_id.as_str(),s.session_id.as_str()),
            format!("Binding  {}   Through {}   Revision {}",p["sourceBindingId"],p["sourceThroughSeq"],p["revision"]),
            format!("From  {}@{}  {}  tools {}",p["sourceProfileId"],p["sourceProfileRevision"],p["sourceModel"],p["sourceTools"]),
            format!("To  {}  {}  tools {}   {}",p["targetIdentity"],p["targetModel"],p["targetTools"],p["capabilityChanges"]),
            "New context without earlier history. Local Mock, no external account. Check private data.".into(),
            "Target can read the working directory and project settings. Extra usage possible. Cost and tokens unknown.".into(),
            "Owner can execute. Shares keep view access. Control grants and approvals do not transfer.".into(),
            format!("Queue stays on source  {}",p["heldEntryIds"]),
            format!("Last departure  {}   Unsynced turns  {}",p["previousCoverage"],p["missingTurnIds"]),
            format!("Expires  {}   {} / {} bytes",p["expiresAt"],p["transferBytes"],p["capacityBytes"]),
            format!("Exact transfer  {}",escaped(&p["transfer"])),
        ]{wrap(&mut rows,&line,w);}
        let pages = rows.len().div_ceil(h);
        if self.layout.replace((w, h, pages)) != (w, h, pages) {
            self.page.set(0);
        }
        let page = self.page.get();
        frame.title = format!("Review transfer   {} / {pages}", page + 1);
        frame.rows = rows.into_iter().skip(page * h).take(h).collect();
        let last = page + 1 == pages;
        frame.keys = if last {
            " y confirm switch   PgUp previous   Esc cancel "
        } else {
            " PgDn next   PgUp previous   Esc cancel "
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
