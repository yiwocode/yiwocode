//! Local layout never holds the underlying readings. Text inside the
//! details panel cannot become an action or a terminal command.
use super::screen::wrap;
use super::{Frame, Key};
use crate::display::{Item, View};
use crate::presentation::text as tr;
use std::hash::{DefaultHasher, Hash, Hasher};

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

fn metric(key: &str) -> &str {
    match key {
        k if k.starts_with("ext.rpi.status.") => tr("RPi status", "RPi 状态"),
        k if k.starts_with("ext.rpi.widget.") => tr("RPi widget", "RPi 组件"),
        k if k.starts_with("ext.rpi.title.") => tr("RPi title", "RPi 标题"),
        k if k.starts_with("ext.rpi.notification.") => tr("RPi notice", "RPi 通知"),
        "ext.rpi.editor.0" => tr("RPi draft suggestion", "RPi 草稿建议"),
        k if k.starts_with("ext.pi.status.") => tr("Pi status", "Pi 状态"),
        k if k.starts_with("ext.pi.widget.") => tr("Pi widget", "Pi 组件"),
        k if k.starts_with("ext.pi.title.") => tr("Pi title", "Pi 标题"),
        k if k.starts_with("ext.pi.notification.") => tr("Pi notice", "Pi 通知"),
        "ext.pi.retry" => tr("Pi retry", "Pi 重试"),
        "ext.pi.queue.steering" => tr("Pi steering", "Pi 引导"),
        "ext.pi.queue.follow_up" => tr("Pi follow-up", "Pi 后续消息"),
        "ext.pi.editor.0" => tr("Pi draft suggestion", "Pi 草稿建议"),
        "usage.input" => tr("Input", "输入"),
        "usage.output" => tr("Output", "输出"),
        "usage.reasoning" => tr("Reasoning", "推理"),
        "usage.cache_read" => tr("Cache read", "缓存读取"),
        "usage.cache_write" => tr("Cache write", "缓存写入"),
        "usage.cost" => tr("Cost", "费用"),
        "usage.total" => tr("Total usage", "累计用量"),
        "context.used" => tr("Context used", "已用上下文"),
        "context.limit" => tr("Context limit", "上下文容量"),
        "context.remaining" => tr("Context remaining", "剩余上下文"),
        "context.percent" => tr("Context", "上下文"),
        "context.state" => tr("Context state", "上下文状态"),
        "context.part.tools" => tr("Tools", "工具"),
        "context.part.system" => tr("System", "系统"),
        "context.part.user" => tr("User messages", "用户消息"),
        "context.part.assistant" => tr("Agent messages", "助手消息"),
        "context.part.attachments" => tr("Attachments", "附件"),
        "context.part.results" => tr("Results", "结果"),
        "context.part.skills" => tr("Skills", "技能"),
        "rate.output" => tr("Output speed", "输出速度"),
        "rate.average" => tr("Average speed", "平均速度"),
        "latency.ttft" => tr("First token", "首个词元"),
        "turn.duration" => tr("Duration", "耗时"),
        _ => key,
    }
}

fn scope_label(scope: &str, turn: Option<&str>, active: Option<&str>) -> &'static str {
    match turn {
        Some(t) if Some(t) == active => tr("Current turn", "当前轮次"),
        Some(_) => tr("Previous turn", "历史轮次"),
        None if scope == "session" => tr("Session", "会话"),
        _ => tr("Current binding", "当前绑定"),
    }
}

fn value(item: &Item) -> String {
    if let (Some(n), Some(unit), Some(source)) = (item.value, &item.unit, &item.source) {
        let window = item
            .window_ms
            .map_or(String::new(), |ms| format!(" / {ms} ms"));
        let source = match source.as_str() {
            "native" => tr("native", "原生"),
            "calculated" => tr("calculated", "计算"),
            "estimated" => tr("estimated", "估算"),
            _ => tr("unknown", "未知"),
        };
        let amount = if item.key != "context.percent" {
            n.to_string()
        } else if n > 0.0 && n < 0.0001 {
            "<0.0001".into()
        } else {
            format!("{n:.4}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned()
        };
        format!("{amount} {unit} {source}{window}")
    } else {
        item.text.as_deref().unwrap_or_default().replace('\t', " ")
    }
}

impl Panel {
    pub fn thinking(&self) -> Option<&crate::display::Thinking> {
        self.view.as_ref()?.thinking.as_ref()
    }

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

    pub fn suggestion(&self, layout: &Layout) -> Option<&str> {
        let (slot, item) = *self.rows(layout).get(self.index)?;
        if layout.hidden.contains(&slot)
            || !matches!(item.key.as_str(), "ext.pi.editor.0" | "ext.rpi.editor.0")
            || item.kind != "widget"
        {
            return None;
        }
        item.text.as_deref()
    }

    pub fn coding_summary(
        &self,
        layout: &Layout,
        state: &yiwocode_protocol::events::snapshot::Snapshot,
    ) -> Option<String> {
        let view = self.view.as_ref()?;
        let active = state.active_turn.as_ref().map(|t| t.turn_id.as_str());
        let rows = self.rows(layout);
        let visible = rows.iter().filter(|(k, _)| !layout.hidden.contains(k));
        if visible.clone().any(|(_, i)| {
            matches!(i.key.as_str(), "ext.pi.editor.0" | "ext.rpi.editor.0") && i.kind == "widget"
        }) {
            return Some(
                tr(
                    "  Tab → u · Draft suggestion available",
                    "  Tab → u · 有草稿建议",
                )
                .into(),
            );
        }
        let first = visible
            .clone()
            .find(|(_, i)| i.key.starts_with("context."))
            .or_else(|| {
                visible
                    .clone()
                    .find(|(_, i)| i.turn_id.as_deref() == active)
            })
            .or_else(|| visible.into_iter().next());
        let hint = tr("Tab → u details", "Tab → u 详情");
        let Some((_, item)) = first else {
            let status = if view.items.is_empty() {
                tr("Unknown", "未知")
            } else {
                tr("All hidden", "全部隐藏")
            };
            return Some(format!("  {hint} · {status}"));
        };
        let (key, scope, turn) = item.identity();
        let label = scope_label(scope, turn, active);
        let key = metric(key);
        let reading = value(item);
        Some(format!(
            "  {hint} · {label} · {key}  {}",
            reading.lines().next().unwrap_or_default()
        ))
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
        match key {
            Key::PageDown => {
                self.offset = self.offset.saturating_add(1).min(self.limit.get());
                return;
            }
            Key::PageUp => {
                self.offset = self.offset.min(self.limit.get()).saturating_sub(1);
                return;
            }
            _ if self.index >= ids.len() => return,
            Key::Char('j') | Key::Down => self.index = (self.index + 1) % ids.len(),
            Key::Char('k') | Key::Up => self.index = (self.index + ids.len() - 1) % ids.len(),
            Key::Char('h') => {
                let id = ids[self.index];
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

    pub fn render<'a>(
        &self,
        frame: &mut Frame,
        layout: &Layout,
        active_turn: Option<&str>,
        receipts: impl Iterator<Item = &'a crate::connections::PiDelivery>,
    ) -> bool {
        frame.title = tr("Run details", "运行详情").into();
        frame.keys = tr(
            " Esc back  h hide/show  j/k select  J/K move  PgUp/PgDn scroll ",
            " Esc 返回  h 隐藏/显示  j/k 选择  J/K 移动  PgUp/PgDn 滚动 ",
        )
        .into();
        let rows = self.rows(layout);
        let mut lines = Vec::new();
        if rows.is_empty() {
            lines.push(
                if self.view.is_none() {
                    tr(
                        "Readings unavailable for this session",
                        "当前会话暂无可用读数",
                    )
                } else {
                    tr("Unknown", "未知")
                }
                .into(),
            );
        }
        if let Some(c) = self.view.as_ref().and_then(|v| v.context_coverage.as_ref()) {
            let hidden = rows
                .iter()
                .any(|(k, i)| i.key.starts_with("context.") && layout.hidden.contains(k));
            let coverage = if hidden || c == "partial" {
                tr("partial", "部分")
            } else {
                tr("complete", "完整")
            };
            lines.push(ui_format!(
                "Context composition · {coverage}",
                "上下文组成 · {coverage}"
            ));
        }
        if self.suggestion(layout).is_some() {
            frame.keys = tr(
                " d copy to empty draft   j/k select   PgUp/PgDn scroll   Esc back ",
                " d 复制到空草稿   j/k 选择   PgUp/PgDn 滚动   Esc 返回 ",
            )
            .into();
        }
        let mut selected = 0;
        for (index, (id, item)) in rows.iter().enumerate() {
            let active = index == self.index;
            if active {
                selected = lines.len();
            }
            let prefix = if active { "> " } else { "  " };
            let (key, scope, turn) = item.identity();
            let key = metric(key);
            if layout.hidden.contains(id) {
                wrap(
                    &mut lines,
                    &ui_format!("{prefix}{key}  hidden", "{prefix}{key}  已隐藏"),
                    frame.width,
                );
                continue;
            }
            let mut label = if item.value.is_some() {
                let phase = scope_label(scope, turn, active_turn);
                format!("{prefix}{key}  {} · {phase}", value(item))
            } else {
                format!("{prefix}{key}  {}", item.kind)
            };
            if let Some(turn) = turn {
                label.push_str(&format!(" #{turn:.8}"));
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
        for (i, receipt) in receipts.enumerate() {
            let kind = if receipt.follow_up {
                tr("Follow-up", "后续输入")
            } else {
                tr("Steer", "引导")
            };
            let number = i + 1;
            wrap(
                &mut lines,
                &ui_format!(
                    "  {number} · {kind} · Awaiting receipt",
                    "  {number} · {kind} · 等待回执"
                ),
                frame.width,
            );
            for line in receipt.text.lines() {
                wrap(&mut lines, &format!("  | {line}"), frame.width);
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn context_share_is_readable_even_with_large_windows() {
        for (n, expected) in [(0.12639999999999998, "0.1264 %"), (0.000001, "<0.0001 %")] {
            let item:Item = serde_json::from_value(json!({"key":"context.percent","kind":"metric","scope":"binding","source":"estimated","unit":"%","value":n})).unwrap();
            assert!(value(&item).starts_with(expected));
        }
    }

    #[test]
    fn display_observer_projections_and_compression() {
        use serde_json::Value;
        use yiwocode_protocol::events::snapshot::Snapshot;
        let data: Value = serde_json::from_str(include_str!(
            "../../../protocol/tests/fixtures/display-stream.json"
        ))
        .unwrap();
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../protocol/tests/fixtures/events-v1.json"
        ))
        .unwrap();
        let state: Snapshot = serde_json::from_value(fixture["snapshot"].clone()).unwrap();
        for member in ["A", "B"] {
            let mut panel = Panel::default();
            let layout = Layout::default();
            for (n, projection) in data["projections"].as_array().unwrap().iter().enumerate() {
                let keys = projection[member].as_array().unwrap();
                let items = keys
                    .iter()
                    .map(|k| data["sources"][k.as_str().unwrap()]["item"].clone())
                    .collect::<Vec<_>>();
                let mut body = json!({"display":{"version":1,"kind":"display","type":"display.updated","sessionId":state.session_id.as_str(),"bindingId":state.binding.binding_id.as_str(),"throughSeq":state.through_seq,"serial":n+1,"items":items}});
                let mut frame = Frame {
                    width: 114,
                    height: 28,
                    title: String::new(),
                    keys: String::new(),
                    rows: vec![],
                };
                panel.replace(
                    View::snapshot(&serde_json::to_vec(&body).unwrap(), &state),
                    false,
                );
                panel.render(&mut frame, &layout, None, std::iter::empty());
                let text = frame.rows.join("\n");
                assert_eq!(text.contains(tr("Unknown", "未知")), items.is_empty());
                for (key, label) in [
                    ("aNote", "A only"),
                    ("bNote", "B only"),
                    ("updated", "Finished"),
                    ("status", "Reviewing"),
                    ("tools", "8000 tokens"),
                    ("zero", "0 USD"),
                ] {
                    assert_eq!(text.contains(label), keys.iter().any(|k| k == key));
                }
                if n == 0 {
                    body["display"]["items"] =
                        json!([{"key":"context.state","kind":"status","text":"compressing"}]);
                    panel.replace(
                        View::snapshot(&serde_json::to_vec(&body).unwrap(), &state),
                        false,
                    );
                    frame.rows.clear();
                    panel.render(&mut frame, &layout, None, std::iter::empty());
                    assert!(frame.rows.iter().any(|r| r.contains("compressing")));
                    assert!(
                        !frame
                            .rows
                            .iter()
                            .any(|r| r.contains("tokens") || r.contains("only"))
                    );
                }
            }
        }
    }

    #[test]
    fn pi_extension_labels_hide_transport_slots() {
        assert_eq!(metric("ext.pi.status.0"), tr("Pi status", "Pi 状态"));
        assert_eq!(metric("ext.pi.status.127"), metric("ext.pi.status.0"));
    }

    #[test]
    fn pi_draft_suggestions_require_current_visible_text() {
        let mut panel = Panel::default();
        let mut layout = Layout::default();
        let view=serde_json::from_value(json!({"version":1,"kind":"display","type":"display.updated","sessionId":"s","bindingId":"b","serial":1,"throughSeq":42,"items":[{"key":"ext.pi.editor.0","kind":"widget","text":"sample"}]})).unwrap();
        panel.replace(Some(view), true);
        assert_eq!(panel.suggestion(&layout), Some("sample"));
        panel.input(Key::Char('h'), &mut layout);
        assert!(panel.suggestion(&layout).is_none());
        panel.input(Key::Char('h'), &mut layout);
        panel.replace(None, true);
        assert!(panel.suggestion(&layout).is_none());
    }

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

    #[test]
    fn pending_input_details_scroll_without_agent_metrics() {
        let mut panel = Panel::default();
        let inputs = ["first", "second", "third"].map(|value| crate::connections::PiDelivery {
            text: value.into(),
            admitted: true,
            request: "private-id".into(),
            turn: "turn".into(),
            revision: 1,
            follow_up: value == "second",
            checked: None,
            missing: false,
        });
        let mut frame = Frame {
            width: 80,
            height: 3,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        let mut layout = Layout::default();
        for value in ["first", "second", "third"] {
            frame.rows.clear();
            panel.render(&mut frame, &layout, None, inputs.iter());
            assert!(frame.rows.iter().any(|line| line.ends_with(value)));
            assert!(!frame.rows.join("").contains("private-id"));
            for _ in 0..2 {
                panel.input(Key::PageDown, &mut layout);
            }
        }
    }

    #[test]
    fn readings_keep_values_visible_with_explicit_sources_and_short_turns() {
        let turn = "a".repeat(32);
        let view:View = serde_json::from_value(json!({"version":1,"kind":"display","type":"display.updated","sessionId":"s","bindingId":"b","serial":1,"throughSeq":42,"items":[
            {"key":"usage.input","kind":"metric","scope":"turn","turnId":turn,"source":"native","unit":"tokens","value":185},
            {"key":"usage.output","kind":"metric","scope":"turn","turnId":"active","source":"native","unit":"tokens","value":0},
            {"key":"context.used","kind":"metric","scope":"binding","source":"estimated","unit":"tokens","value":500}
        ]})).unwrap();
        let mut panel = Panel::default();
        panel.replace(Some(view), true);
        let mut frame = Frame {
            width: 77,
            height: 20,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        panel.render(
            &mut frame,
            &Layout::default(),
            Some("active"),
            std::iter::empty(),
        );
        assert_eq!(frame.rows.len(), 3);
        assert!(frame.rows[0].contains(tr(
            "Input  185 tokens native · Previous turn #aaaaaaaa",
            "输入  185 tokens 原生 · 历史轮次 #aaaaaaaa"
        )));
        assert!(frame.rows[1].contains(tr(
            "Output  0 tokens native · Current turn",
            "输出  0 tokens 原生 · 当前轮次"
        )));
        assert!(frame.rows[2].contains(tr(
            "Context used  500 tokens estimated",
            "已用上下文  500 tokens 估算"
        )));
        assert!(!frame.rows.join("").contains(&turn));
    }
}
