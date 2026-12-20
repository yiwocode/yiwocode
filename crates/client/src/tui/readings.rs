//! Local layout never holds the underlying readings. Text inside the
//! details panel cannot become an action or a terminal command.
use super::{Frame, Key};
use crate::display::{Item, View};
use std::hash::{DefaultHasher, Hash, Hasher};
use unicode_width::UnicodeWidthChar;

use crate::connections::DisplayLayout as Layout;

fn slot(item: &Item) -> u64 {
    let mut hasher = DefaultHasher::new();
    item.identity().hash(&mut hasher);
    hasher.finish()
}

#[derive(Default)]
pub(super) struct Panel {
    view: Option<View>,
    serial: u64,
    pub open: bool,
    index: usize,
    offset: usize,
    limit: std::cell::Cell<usize>,
}

fn value(item: &Item) -> String {
    if let (Some(n), Some(unit), Some(source)) = (item.value, &item.unit, &item.source) {
        let window = item
            .window_ms
            .map_or(String::new(), |ms| format!(" / {ms} ms"));
        format!("{n} {unit} {source}{window}")
    } else {
        item.text.as_deref().unwrap_or_default().replace('\t', " ")
    }
}

impl Panel {
    pub fn replace(&mut self, view: Option<View>, reset: bool) -> bool {
        if reset {
            self.serial = 0;
        }
        let next = view.filter(|d| d.serial >= self.serial);
        if let Some(v) = &next {
            self.serial = v.serial;
        }
        let changed = next != self.view;
        if changed || reset {
            let old = self
                .view
                .as_ref()
                .map(|d| d.items.iter().map(slot).collect::<Vec<_>>());
            let new = next
                .as_ref()
                .map(|d| d.items.iter().map(slot).collect::<Vec<_>>());
            if reset || old != new {
                self.index = 0;
                self.offset = 0;
            }
            self.view = next;
        }
        changed
    }

    fn rows(&self, layout: &Layout) -> Vec<(u64, &Item)> {
        let mut rows: Vec<_> = self
            .view
            .iter()
            .flat_map(|d| &d.items)
            .map(|i| (slot(i), i))
            .collect();
        rows.sort_by_key(|(key, _)| {
            layout
                .order
                .iter()
                .position(|k| k == key)
                .unwrap_or(usize::MAX)
        });
        rows
    }

    pub fn summary(&self, layout: &Layout) -> Option<String> {
        let view = self.view.as_ref()?;
        let rows = self.rows(layout);
        let Some((_, item)) = rows.iter().find(|(k, _)| !layout.hidden.contains(k)) else {
            return Some(
                if view.items.is_empty() {
                    "u details  Unknown"
                } else {
                    "u details  All hidden"
                }
                .into(),
            );
        };
        let (key, scope, _) = item.identity();
        let label = key.strip_prefix("usage.").unwrap_or(key);
        let reading = value(item);
        Some(format!(
            "u details  {label}  {}  {scope}",
            reading.lines().next().unwrap_or_default()
        ))
    }

    pub fn input(&mut self, key: Key, layout: &mut Layout) {
        if key == Key::Esc || key == Key::Char('u') {
            self.open = false;
            return;
        }
        let mut ids: Vec<_> = self.rows(layout).iter().map(|(id, _)| *id).collect();
        let Some(&id) = ids.get(self.index) else {
            return;
        };
        match key {
            Key::PageDown => {
                self.offset = self.offset.saturating_add(1).min(self.limit.get());
                return;
            }
            Key::PageUp => {
                self.offset = self.offset.min(self.limit.get()).saturating_sub(1);
                return;
            }
            Key::Char('j') | Key::Down => self.index = (self.index + 1) % ids.len(),
            Key::Char('k') | Key::Up => self.index = (self.index + ids.len() - 1) % ids.len(),
            Key::Char('h') => {
                if layout.hidden.contains(&id) {
                    layout.hidden.retain(|k| *k != id)
                } else {
                    layout.hidden.insert(0, id);
                    layout.hidden.truncate(512);
                }
            }
            Key::Char('J' | 'K') => {
                let next = if key == Key::Char('J') {
                    (self.index + 1).min(ids.len() - 1)
                } else {
                    self.index.saturating_sub(1)
                };
                ids.swap(self.index, next);
                self.index = next;
                layout.order.retain(|k| !ids.contains(k));
                ids.append(&mut layout.order);
                ids.truncate(512);
                layout.order = ids;
            }
            _ => return,
        }
        self.offset = 0;
    }

    pub fn render(&self, frame: &mut Frame, layout: &Layout) -> bool {
        frame.title = "Run details".into();
        frame.keys = " Esc back  h hide/show  j/k select  J/K move  PgUp/PgDn scroll ".into();
        let Some(view) = &self.view else {
            frame.rows.push("Unavailable".into());
            return false;
        };
        if view.items.is_empty() {
            frame.rows.push("Unknown".into());
            return false;
        }
        let rows = self.rows(layout);
        let mut lines = Vec::new();
        if let Some(c) = &view.context_coverage {
            let hidden = rows
                .iter()
                .any(|(k, i)| i.key.starts_with("context.") && layout.hidden.contains(k));
            lines.push(format!(
                "Context composition: {}",
                if hidden { "partial" } else { c }
            ));
        }
        let mut selected = 0;
        for (index, (id, item)) in rows.iter().enumerate() {
            let active = index == self.index;
            if active {
                selected = lines.len();
            }
            let prefix = if active { "> " } else { "  " };
            let (key, scope, turn) = item.identity();
            if layout.hidden.contains(id) {
                wrap(&mut lines, &format!("{prefix}{key}  hidden"), frame.width);
                continue;
            }
            let mut label = format!("{prefix}{key}  {}  {scope}", item.kind);
            if let Some(turn) = turn {
                label.push_str(&format!(" {turn}"));
            }
            if item.value.is_some() {
                label.push_str(&format!("  {}", value(item)));
            }
            wrap(&mut lines, &label, frame.width);
            if let Some(text) = &item.text {
                for line in text.lines() {
                    wrap(
                        &mut lines,
                        &format!("  | {}", line.replace('\t', " ")),
                        frame.width,
                    );
                }
            }
        }
        let max = lines.len().saturating_sub(frame.height);
        let anchor = selected.saturating_sub(frame.height / 3).min(max);
        self.limit.set(max - anchor);
        let start = anchor + self.offset.min(self.limit.get());
        frame
            .rows
            .extend(lines.into_iter().skip(start).take(frame.height));
        false
    }
}

fn wrap(lines: &mut Vec<String>, text: &str, width: usize) {
    let mut line = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(1);
        if used + w > width {
            lines.push(line);
            line = String::new();
            used = 0;
        }
        line.push(ch);
        used += w;
    }
    lines.push(line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn display_empty_and_late_replacements() {
        fn view(serial: u64, binding: &str, cleared: bool) -> View {
            let mut items = vec![];
            if !cleared {
                items.push(json!({"key":"ext.unknown.note","kind":"status","text":"marker"}))
            }
            serde_json::from_value(json!({"version":1,"kind":"display","type":"display.updated","sessionId":"s","bindingId":binding,"serial":serial,"throughSeq":42,"items":items})).unwrap()
        }
        let mut panel = Panel::default();
        let layout = Layout::default();
        panel.replace(Some(view(12, "b", false)), true);
        assert!(panel.summary(&layout).unwrap().contains("marker"));
        panel.replace(Some(view(12, "b", true)), false);
        assert!(!panel.summary(&layout).unwrap().contains("marker"));
        panel.replace(Some(view(11, "b", false)), false);
        assert!(panel.summary(&layout).is_none());
        panel.replace(Some(view(1, "next", true)), true);
        assert!(panel.summary(&layout).unwrap().contains("Unknown"));
        panel.replace(None, false);
        assert!(panel.summary(&layout).is_none());
    }
}
