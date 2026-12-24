//! Keep only local reading coordinates. Content comes from the latest grant.
use super::{Key, tr, wrap};
use crate::{
    display::Thinking,
    presentation::{ThinkingMode, current},
    tui::screen::visible,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Viewport {
    pub(super) focused: bool,
    turn: String,
    top: Option<usize>,
    last: usize,
    height: usize,
}

impl Viewport {
    pub(super) fn input(&mut self, key: Key, value: Option<&Thinking>) -> bool {
        if current().thinking == ThinkingMode::Status || value.is_none_or(|v| v.text.is_empty()) {
            self.focused = false;
            return false;
        }
        if key == Key::F(6) {
            self.focused = !self.focused;
            self.top = None;
            return true;
        }
        if !self.focused {
            return false;
        }
        let start = self.top.unwrap_or(self.last);
        let page = self.height.saturating_sub(1).max(1);
        let top = match key {
            Key::Home => 0,
            Key::Up => start.saturating_sub(1),
            Key::PageUp => start.saturating_sub(page),
            Key::Down => start + 1,
            Key::PageDown => start + page,
            Key::End => self.last,
            Key::Esc => {
                self.focused = false;
                self.top = None;
                return true;
            }
            _ => {
                self.focused = false;
                self.top = None;
                return false;
            }
        };
        self.top = (top < self.last).then_some(top);
        true
    }

    pub(super) fn render(
        &mut self,
        rows: &mut Vec<String>,
        value: Option<&Thinking>,
        width: usize,
        available: usize,
    ) {
        let Some(v) = value else {
            *self = Self::default();
            return;
        };
        if self.turn != v.turn_id {
            *self = Self {
                turn: v.turn_id.clone(),
                ..Self::default()
            };
        }
        let mode = current().thinking;
        let label = if v.status == yiwocode_protocol::display::ThinkingStatus::Receiving {
            tr("Receiving thinking…", "正在接收思考…")
        } else if v.active() {
            tr("Thinking…", "思考中…")
        } else {
            tr("Thinking", "思考内容")
        };
        let room = available.saturating_sub(rows.len());
        if mode == ThinkingMode::Status || v.text.is_empty() || room == 0 {
            self.focused = false;
            self.top = None;
            if v.active() && room > 0 {
                rows.push(format!("  {label}"));
            }
            return;
        }
        let partial = if v.limited {
            tr(" · Partial", " · 部分内容")
        } else {
            ""
        };
        if mode == ThinkingMode::Compact && !self.focused || room < 2 {
            let mut prefix = format!(" ▸ F6 {label}{partial}  ");
            let mut space = width.saturating_sub(prefix.width());
            let mut start = v.text.len();
            for (index, g) in v.text.grapheme_indices(true).rev() {
                let Some(left) = space.checked_sub(g.width().max(1)) else {
                    break;
                };
                space = left;
                start = index;
            }
            prefix.push_str(&v.text[start..].replace(['\n', '\t'], " "));
            rows.push(visible(&prefix, width));
            return;
        }
        let mut lines = Vec::new();
        let inner = width.saturating_sub(5).max(2);
        for line in v.text.split('\n') {
            wrap(&mut lines, &line.replace('\t', "    "), inner);
        }
        self.height = (room - 1).min(if mode == ThinkingMode::Fixed { 5 } else { 12 });
        self.last = lines.len().saturating_sub(self.height);
        let start = self.top.unwrap_or(self.last).min(self.last);
        let hint = if self.focused {
            tr(
                "↑↓ PgUp/Dn · End latest · F6 close",
                "↑↓ 翻页 · End 最新 · F6 收起",
            )
        } else {
            tr("F6 scroll", "F6 滚动")
        };
        rows.push(visible(&format!(" ▾ {label}{partial}  {hint}"), width));
        let thumb = start * (self.height - 1) / self.last.max(1);
        for i in 0..self.height {
            let line = lines.get(start + i).map_or("", String::as_str);
            let bar = if self.last > 0 && thumb == i {
                "█"
            } else {
                "│"
            };
            let pad = " ".repeat(inner.saturating_sub(line.width()));
            rows.push(format!("   {line}{pad} {bar}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::{Preferences, Scope};
    fn sample(active: bool, text: &str) -> Thinking {
        serde_json::from_value(serde_json::json!({"turnId":"a".repeat(32),"revision":1,"status":if active {"active"}else{"idle"},"limited":false,"text":text})).unwrap()
    }
    #[test]
    fn migrated_modes_preserve_draft_space_and_keep_signals_separate() {
        let guard = Scope::enter();
        let mut prefs: Preferences =
            serde_json::from_str(r#"{"theme":"Dark","chinese":false,"plain":false}"#).unwrap();
        assert!(prefs.thinking == ThinkingMode::Compact);
        for mode in [
            ThinkingMode::Compact,
            ThinkingMode::Fixed,
            ThinkingMode::Status,
        ] {
            prefs.thinking = mode;
            guard.apply(prefs);
            for active in [false, true] {
                for text in ["", "visible"] {
                    let mut view = Viewport::default();
                    let mut rows = vec![];
                    view.render(&mut rows, Some(&sample(active, text)), 78, 12);
                    let show = mode != ThinkingMode::Status && !text.is_empty();
                    assert_eq!(rows.join(" ").contains("visible"), show);
                    assert_eq!(rows.join(" ").contains("Thinking…"), active);
                    assert_eq!(
                        rows.len(),
                        if show && mode == ThinkingMode::Fixed {
                            6
                        } else {
                            usize::from(active || show)
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn fixed_scroll_is_stable_until_end_and_clears_on_loss() {
        let guard = Scope::enter();
        let mut prefs = current();
        prefs.thinking = ThinkingMode::Fixed;
        guard.apply(prefs);
        let mut view = Viewport::default();
        let mut v = sample(true, "one\ntwo\nthree\nfour\nfive\nsix");
        let mut rows = vec![];
        view.render(&mut rows, Some(&v), 78, 12);
        assert!(rows[1].contains("two"));
        assert!(view.input(Key::F(6), Some(&v)));
        assert!(view.input(Key::Home, Some(&v)));
        v.text.push_str("\nseven");
        rows.clear();
        view.render(&mut rows, Some(&v), 78, 12);
        assert!(rows[1].contains("one"));
        assert!(view.input(Key::End, Some(&v)));
        rows.clear();
        view.render(&mut rows, Some(&v), 78, 12);
        assert!(rows[5].contains("seven"));
        rows.clear();
        view.render(&mut rows, None, 78, 12);
        assert!(rows.is_empty() && !view.focused);
    }
}
