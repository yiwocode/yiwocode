//! The current snapshot owns visible messages. Contiguous, independently
//! authorized event pages can supply older messages and native activity.
use super::{Error, Snapshot, Wire, tr};
use serde_json::Value;
use yiwocode_protocol::events::{activity_attribution, snapshot::Attribution};

const LIMIT: usize = 512;
const BYTES: usize = 2 * 1024 * 1024;
const TOOL_BYTES: usize = 32 * 1024;
const PAGE: u64 = 100;
const PAGES_PER_POLL: u64 = 6;

#[derive(PartialEq)]
pub(super) enum Entry {
    Message {
        turn: String,
        id: String,
        sender: Option<(bool, String)>,
        text: String,
    },
    Tool {
        turn: String,
        id: String,
        seq: u64,
        name: Option<String>,
        text: String,
        truncated: bool,
        result: Option<String>,
    },
    Agent {
        turn: String,
        id: String,
        seq: u64,
        result: Option<String>,
    },
    Interaction {
        receipt: bool,
        turn: String,
        seq: u64,
        label: String,
    },
    Outcome {
        turn: String,
        kind: String,
        usage: Option<String>,
        permission_denied: bool,
        rate_limited: bool,
        context_overflow: bool,
    },
    Refused {
        interrupted: bool,
        turn: String,
        request: String,
    },
    Other,
}

impl Entry {
    fn bytes(&self) -> usize {
        match self {
            Self::Message { text, .. } => text.len(),
            Self::Tool { text, name, .. } => text.len() + name.as_ref().map_or(0, String::len),
            _ => 0,
        }
    }
}

#[derive(Default, PartialEq)]
pub(in crate::tui::live) struct History {
    after: u64,
    through: u64,
    covered: bool,
    pub(super) truncated: bool,
    pub(super) entries: Vec<Entry>,
}

impl History {
    pub(super) fn result(&self) -> Option<&str> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Outcome {
                kind,
                permission_denied: true,
                ..
            } if kind == "turn.completed" || kind == "turn.failed" => Some("permission.denied"),
            Entry::Outcome { kind, .. } => Some(kind.as_str()),
            Entry::Refused {
                interrupted: true, ..
            } => Some("turn.interrupted"),
            Entry::Refused { .. } => Some("turn.failed"),
            _ => None,
        })
    }

    pub(super) fn refused(&self, submitted: &crate::connections::SubmittedDraft) -> bool {
        self.entries.iter().any(|entry| matches!(entry,
            Entry::Refused { turn, request, .. } if turn == &submitted.turn && request == &submitted.request
        ))
    }

    pub(in crate::tui::live) fn needs_refresh(&self, high: u64) -> bool {
        // Oversized event pages can exhaust the poll budget before reaching
        // an already installed snapshot, even when no older pages are needed.
        self.through < high || self.pending()
    }

    pub(super) fn pending(&self) -> bool {
        self.after > 0 && !self.covered && !self.truncated
    }

    pub(super) fn older(&mut self) {
        self.covered = false;
    }

    // Merge the boundary as well as consecutive deltas in each page. An
    // interruption request carries no text and cannot start a new message.
    fn push(&mut self, mut entry: Entry) {
        use Entry::*;
        if let Tool {
            text, truncated, ..
        } = &mut entry
            && text.len() > TOOL_BYTES
        {
            *text = text[..text.floor_char_boundary(TOOL_BYTES)].to_owned();
            *truncated = true;
        }
        match &entry {
            Other => return,
            Outcome { turn, kind, .. } if kind == "turn.interrupted" => {
                for item in self.entries.iter_mut().rev().take(LIMIT) {
                    if let Tool {
                        turn: id,
                        name: Some(name),
                        result,
                        ..
                    } = item
                        && id == turn
                        && name == "Command"
                        && result.is_none()
                    {
                        *result = Some(
                            tr("Turn interrupted · Exit unknown", "轮次已中断 · 退出码未知").into(),
                        );
                    }
                }
            }
            Message {
                turn,
                id,
                sender: None,
                text: part,
            } => {
                // A tool or child starts a new presentation segment, while a
                // cancellation or a page boundary is transparent to the reader.
                if let Some(Message {
                    text,
                    turn: t,
                    id: i,
                    ..
                }) = self.entries.last_mut()
                    && t == turn
                    && i == id
                {
                    text.push_str(part);
                    return;
                }
            }
            Tool {
                turn,
                id,
                name: None,
                text: part,
                result: end,
                truncated: clipped,
                ..
            } => {
                // Legacy turn-tool records carry complete standalone lines,
                // unlike the chunks of one native tool stream.
                let legacy = id.strip_suffix("-tool") == Some(turn);
                let target = self
                    .entries
                    .iter_mut()
                    .rev()
                    .take(if legacy { 1 } else { LIMIT })
                    .find(|e| matches!(e,Tool {turn:t,id:i,..} if t == turn && i == id));
                if let Some(Tool {
                    text,
                    result,
                    truncated,
                    ..
                }) = target
                    && result.is_none()
                {
                    if !*truncated {
                        if legacy
                            && !part.is_empty()
                            && !text.is_empty()
                            && !text.ends_with('\n')
                            && !part.starts_with('\n')
                            && text.len() < TOOL_BYTES
                        {
                            text.push('\n');
                        }
                        let n = part.floor_char_boundary((TOOL_BYTES - text.len()).min(part.len()));
                        text.push_str(&part[..n]);
                        *truncated = *clipped || n < part.len();
                    }
                    result.clone_from(end);
                    return;
                }
            }
            Agent {
                turn,
                id,
                result: Some(end),
                ..
            } => {
                if let Some(Agent { result, .. }) = self
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|e| matches!(e,Agent {turn:t,id:i,..} if t == turn && i == id))
                    && result.is_none()
                {
                    *result = Some(end.clone());
                    return;
                }
            }
            _ => (),
        }
        self.entries.push(entry);
    }

    fn merge(&mut self, entries: Vec<Entry>, append: bool) {
        let newer = if append {
            Vec::new()
        } else {
            std::mem::take(&mut self.entries)
        };
        for entry in entries.into_iter().chain(newer) {
            self.push(entry);
        }
        let mut bytes = 0;
        let keep = self
            .entries
            .iter()
            .rev()
            .take(LIMIT)
            .take_while(|e| {
                bytes += e.bytes();
                bytes <= BYTES
            })
            .count();
        if keep < self.entries.len() {
            self.entries.drain(..self.entries.len() - keep);
            self.truncated = true;
        }
    }

    pub(in crate::tui::live) async fn update(
        mut self,
        wire: &Wire,
        token: &str,
        state: &Snapshot,
    ) -> Result<Self, Error> {
        let oldest = state
            .recent_items
            .first()
            .or(state.open_items.first())
            .map(|item| item.item_id.as_str());
        // Never splice old activity across an unverified range.
        if self.through == 0 || state.through_seq - self.through > PAGE * PAGES_PER_POLL {
            self = Self {
                after: state.through_seq,
                through: state.through_seq,
                ..Self::default()
            };
        }
        let mut size = PAGE;
        for _ in 0..PAGES_PER_POLL {
            let append = self.through < state.through_seq;
            let (mut after, mut through) = if append {
                (
                    self.through,
                    self.through.saturating_add(size).min(state.through_seq),
                )
            } else if self.pending() {
                (self.after.saturating_sub(size), self.after)
            } else {
                break;
            };
            // Keep the contiguous edge fixed. Only a successful but oversized
            // GET permits a narrower read. Never heal a gap by skipping data.
            let page = loop {
                match wire.event_range(token, state, true, after, through).await {
                    Err(Error::EventPageLimit) if through - after > 1 => {
                        size = (through - after) / 2;
                        if append {
                            through = after + size;
                        } else {
                            after = through - size;
                        }
                    }
                    result => break result?,
                }
            };
            let mut entries = Vec::with_capacity(page.len());
            for event in &page {
                let kind = event["type"].as_str().ok_or(Error::Protocol)?;
                crate::presentation::event_time(
                    event["timestamp"].as_str().ok_or(Error::Protocol)?,
                )?;
                if kind == "message.started" && event["itemId"].as_str() == oldest {
                    self.covered = true;
                }
                entries.push(entry(event, kind, state)?);
            }
            if append {
                self.through = through;
            } else {
                self.after = after;
            }
            self.merge(entries, append);
            self.covered |= oldest.is_none();
        }
        Ok(self)
    }
}

// A hidden execution group must never inherit the active model.
pub(super) fn sender(state: &Snapshot, user: bool, origin: Option<&Attribution>) -> String {
    if user {
        return tr("You", "你").into();
    }
    let Some(exec) = origin.and_then(|o| o.execution.as_ref()) else {
        return tr("Assistant · source unavailable", "助手 · 来源不可用").into();
    };
    let b = &state.binding;
    let provider = match exec.provider.as_str() {
        "codex" => "Codex",
        "rpi" => "RPi",
        "acp" => "ACP",
        "pi" => "Pi",
        "grok" => "Grok",
        "agy" => "AGY",
        "claude" => "Claude Code",
        other => other,
    };
    if matches!(exec.provider.as_str(), "pi" | "rpi" | "codex")
        && let Some(model) = &exec.turn_model
    {
        return format!("{provider} · {}", model.as_str());
    }
    if exec.binding_id == b.binding_id
        && exec.profile_id == b.profile_id
        && exec.profile_revision == b.profile_revision
        && Some(&exec.provider) == b.provider.as_ref()
        && let Some(model) = &b.model
    {
        return format!("{provider} · {}", model.as_str());
    }
    let unknown = tr("model unknown", "模型未知");
    format!(
        "{provider} · {}@{} · {unknown}",
        exec.profile_id.as_str(),
        exec.profile_revision
    )
}

fn entry(event: &Value, kind: &str, state: &Snapshot) -> Result<Entry, Error> {
    let body = &event["payload"];
    let value = |v: &Value| v.as_str().map(str::to_owned).ok_or(Error::Protocol);
    let key = |v: &Value| {
        v.as_str()
            .filter(|s| crate::sessions::key(s))
            .map(str::to_owned)
            .ok_or(Error::Protocol)
    };
    let turn = || key(&event["turnId"]);
    let id = || key(&event["itemId"]);
    let seq = || event["seq"].as_u64().ok_or(Error::Protocol);
    let origin = || activity_attribution(event).map_err(|_| Error::Protocol);
    Ok(match kind {
        "turn.cancelling" if body["unsupportedQuestion"] == true => Entry::Interaction {
            receipt:false,
            turn: turn()?,
            seq: seq()?,
            label: if super::rpi(state) {tr("RPi extension question unavailable. No answer sent.","RPi 扩展问题不可用。未发送回答。")} else if super::pi(state) {tr("Pi extension question unavailable. No answer sent.","Pi 扩展问题不可用。未发送回答。")} else if super::claude(state) {tr("Claude Code asked an unsupported question. No answer sent. Ask for a simpler question.", "Claude Code 的问题格式不受支持。未发送回答，请要求简化问题。")} else {tr(
                "Codex asked a question without a reply ID. No answer sent.",
                "Codex 提问缺少回复标识，未发送回答。",
            )}
            .into(),
        },
        "approval.resolved"
        | "approval.expired"
        | "approval.invalidated"
        | "input.resolved"
        | "input.expired"
        | "input.invalidated" => {
            let id = key(&body[if kind.starts_with("approval.") {
                "approvalId"
            } else {
                "inputId"
            }])?;
            let label = match kind {
                "approval.resolved" => tr("Service accepted decision", "服务已受理审批决定"),
                "approval.expired" => tr("Approval expired", "审批已过期"),
                "approval.invalidated" => tr("Approval withdrawn", "审批已撤回"),
                "input.resolved" => tr("Service accepted reply", "服务已受理回复"),
                "input.expired" => tr("Question expired", "问题已过期"),
                _ => tr("Question withdrawn", "问题已撤回"),
            };
            Entry::Interaction {
                receipt:kind.ends_with(".resolved"),
                turn: turn()?,
                seq: seq()?,
                label: format!("{label} · #{id:.8}"),
            }
        }
        "message.started" | "message.delta" => {
            let mut source = None;
            let mut text = String::new();
            if kind == "message.started" {
                let user = match body["role"].as_str() {
                    Some("user") => true,
                    Some("assistant") => false,
                    _ => return Err(Error::Protocol),
                };
                source = Some((user, sender(state, user, origin()?.as_ref())));
            } else {
                text = value(&body["text"])?;
            }
            Entry::Message {
                turn: turn()?,
                id: id()?,
                sender: source,
                text,
            }
        }
        "turn.failed" | "turn.interrupted" if body["notDispatched"] == true => {
            let interrupted = kind == "turn.interrupted";
            // An interruption's envelope identifies the stop command.
            let original = if interrupted {
                &body["startRequestId"]
            } else {
                &event["requestId"]
            };
            Entry::Refused {
                interrupted,
                turn: turn()?,
                request: key(original)?,
            }
        }
        "turn.completed" | "turn.failed" | "turn.interrupted" | "dispatch.unknown" => {
            let turn = turn()?;
            let usage = if kind == "turn.completed" {
                origin()?.and_then(|o| o.execution).and_then(|exec| {
                    crate::display::historical_usage(
                        &body["usage"],
                        exec.binding_id.as_str(),
                        &turn,
                    )
                })
            } else {
                None
            };
            Entry::Outcome {
                turn,
                kind: kind.into(),
                context_overflow: super::pi(state) && kind == "turn.failed" && body["contextOverflow"] == true,
                rate_limited:((super::grok(state) && kind=="dispatch.unknown") || (super::pi(state) && kind=="turn.failed")) && body["rateLimited"]==true,
                permission_denied: (((super::pi(state)||super::rpi(state)) && kind == "turn.failed") || super::acp(state) || super::agy(state) || super::grok(state)) && body["permissionDenied"] == true,
                usage,
            }
        }
        "tool.started" | "tool.delta" | "tool.completed" | "tool.failed" => {
            let mut name = None;
            let mut text = String::new();
            let mut result = None;
            match kind {
                "tool.started" => name = Some(value(&body["name"])?),
                "tool.delta" => text = value(&body["text"])?,
                "tool.completed" if body.get("notice").is_some() => {
                    if body["notice"]!="modelRetry" || !body.as_object().is_some_and(|fields|fields.len()==1) {return Err(Error::Protocol);}
                    result=Some(tr("Notice","通知").into());
                }
                "tool.completed" => {
                    result = Some(match body.get("exitCode") {
                        Some(v) => {
                            let code = v.as_i64().ok_or(Error::Protocol)?;
                            ui_format!("Exit {code}", "退出码 {code}")
                        }
                        None => tr("Completed", "已完成").into(),
                    });
                }
                _ => result = Some(tr("Failed", "失败").into()),
            }
            Entry::Tool {
                seq: seq()?,
                turn: turn()?,
                id: id()?,
                name,
                text,
                truncated: false,
                result,
            }
        }
        "agent.spawned" | "agent.completed" => {
            let result = if kind == "agent.spawned" {
                None
            } else {
                Some(
                    match body["state"].as_str() {
                        Some("completed") => tr("Completed", "已完成"),
                        Some("interrupted") => tr("Interrupted", "已中断"),
                        Some("failed") => tr("Failed", "失败"),
                        _ => tr("Unknown", "未知"),
                    }
                    .into(),
                )
            };
            Entry::Agent {
                seq: seq()?,
                turn: turn()?,
                id: key(&body["agentId"])?,
                result,
            }
        }
        _ => Entry::Other,
    })
}
#[test]
fn only_a_correlated_refusal_allows_draft_recovery() {
    let room = super::tests::room(1, "");
    let submitted = crate::connections::SubmittedDraft {
        turn: "turn".into(),
        request: "request".into(),
        text: "draft".into(),
        context: Default::default(),
    };
    let event = serde_json::json!({
        "turnId": "turn", "requestId": "request", "payload": {"notDispatched": true}
    });
    let refused = |kind: &str, event: &Value| {
        History {
            entries: vec![entry(event, kind, room.snapshot()).unwrap()],
            ..History::default()
        }
        .refused(&submitted)
    };
    assert!(refused("turn.failed", &event));
    assert!(!refused("dispatch.unknown", &event));
    let mut interrupted = serde_json::json!({
        "turnId":"turn", "requestId":"stop",
        "payload":{"notDispatched":true, "startRequestId":"request"}
    });
    assert!(refused("turn.interrupted", &interrupted));
    interrupted["turnId"] = Value::from("other");
    assert!(!refused("turn.interrupted", &interrupted));
    interrupted["turnId"] = Value::from("turn");
    interrupted["payload"]["startRequestId"] = Value::from("other");
    assert!(!refused("turn.interrupted", &interrupted));
    interrupted["payload"]["startRequestId"] = Value::from("request");
    interrupted["payload"]["notDispatched"] = Value::from(false);
    assert!(!refused("turn.interrupted", &interrupted));
    for field in ["turnId", "requestId", "payload"] {
        let mut stale = event.clone();
        stale[field] = Value::from("other");
        assert!(!refused("turn.failed", &stale));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{render, room};
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_reply_keeps_the_selected_model_when_reopened() {
        let room = room(11, "Answer");
        let event = json!({"attribution":{"execution":{"bindingId":"original","profileId":"codex",
            "provider":"codex","profileRevision":1,"turnModel":"local-next"}},"payload":{}});
        let origin = activity_attribution(&event).unwrap();
        assert_eq!(
            sender(room.snapshot(), false, origin.as_ref()),
            "Codex · local-next"
        );
    }

    #[test]
    fn pi_turn_model_survives_return_to_a_different_default() {
        let room = room(11, "Answer");
        let event = json!({"attribution":{"execution":{"bindingId":"pi","profileId":"pi",
            "provider":"pi","profileRevision":1,"turnModel":"local/second"}},"payload":{}});
        let origin = activity_attribution(&event).unwrap();
        assert_eq!(
            sender(room.snapshot(), false, origin.as_ref()),
            "Pi · local/second"
        );
    }

    #[test]
    fn commentary_keeps_its_place_before_tools_and_shares_one_source() {
        let mut room = room(11, "Before\n\nAfter");
        let mut log = History::default();
        for (seq, (kind, id, body)) in [
            ("message.started", "answer", json!({"role":"assistant"})),
            ("message.delta", "answer", json!({"text":"Before"})),
            ("tool.delta", "turn-tool", json!({"text":"Trace"})),
            ("tool.delta", "turn-tool", json!({"text":"Log"})),
            ("message.delta", "answer", json!({"text":"\n\nAfter"})),
        ]
        .into_iter()
        .enumerate()
        {
            log.merge(
                vec![
                    entry(
                        &json!({"turnId":"turn","itemId":id,"seq":seq+1,"payload":body}),
                        kind,
                        room.snapshot(),
                    )
                    .unwrap(),
                ],
                true,
            );
        }
        room.activity.history = log;
        room.position.expanded = true;
        let text = render(&mut room, 100, 28).rows.join("\n");
        assert!(text.find("Before").unwrap() < text.find("Trace").unwrap());
        assert!(text.find("Log").unwrap() < text.find("After").unwrap());
        assert_eq!(
            text.matches(tr("Assistant · source unavailable", "助手 · 来源不可用"))
                .count(),
            1
        );
        assert!(!text.contains("TraceLog"));
    }

    #[test]
    fn a_large_tool_keeps_its_identity_boundary_and_result() {
        let mut room = room(11, "answer");
        let mut log = History::default();
        for (seq, (kind, body)) in [
            ("tool.started", json!({"name":"Inspect"})),
            ("tool.delta", json!({"text":"界".repeat(BYTES/3+1)})),
            ("tool.completed", json!({"exitCode":0})),
        ]
        .into_iter()
        .enumerate()
        {
            log.merge(
                vec![
                    entry(
                        &json!({"turnId":"turn","itemId":"inspect","seq":seq+1,"payload":body}),
                        kind,
                        room.snapshot(),
                    )
                    .unwrap(),
                ],
                true,
            );
        }
        assert!(
            matches!(&log.entries[..],[Entry::Tool {seq:1,name:Some(_),result:Some(_),text,..}] if text.len()<BYTES)
        );
        room.activity.history = log;
        let text = render(&mut room, 100, 28).rows.join("\n");
        assert!(text.contains("Inspect") && text.contains(tr("Output truncated", "输出已截断")));
    }

    #[test]
    fn short_tool_lines_do_not_evict_the_preceding_commentary() {
        let mut room = room(12, "Before\nAfter");
        let mut log = History::default();
        let part = |kind, body| {
            let id = if kind == "tool.delta" {
                "trace"
            } else {
                "answer"
            };
            entry(
                &json!({"turnId":"turn","itemId":id,"seq":1,"payload":body}),
                kind,
                room.snapshot(),
            )
            .unwrap()
        };
        // On reopen pages arrive newest first, with both segments from one answer.
        log.merge(
            vec![part("message.delta", json!({"text":"\nAfter"}))],
            false,
        );
        log.merge(
            vec![part("tool.delta", json!({"text":"x\n".repeat(12000)}))],
            false,
        );
        log.merge(
            vec![
                part("message.started", json!({"role":"assistant"})),
                part("message.delta", json!({"text":"Before"})),
            ],
            false,
        );
        room.activity.history = log;
        room.position.expanded = true;
        render(&mut room, 77, 20);
        let rows = &room.coding.rows;
        assert!(rows.len() < 1050);
        let first = rows.iter().position(|r| r.text == "Before").unwrap();
        let end = rows.iter().position(|r| r.text == "After").unwrap();
        let omitted = rows
            .iter()
            .position(|r| r.text.contains(tr("Output truncated", "输出已截断")))
            .unwrap();
        assert!(first < omitted && omitted < end);
    }

    #[test]
    fn cancelled_message_joins_across_pages_after_leaving_the_snapshot() {
        let mut room = room(110, "current");
        let state = room.snapshot();
        let part = |kind, body| {
            entry(&json!({"turnId":"earlier","itemId":"old",
            "attribution":{"execution":{"bindingId":"old","provider":"rpi","profileId":"rpi","profileRevision":1}},
            "payload":body}),kind,state).unwrap()
        };
        let mut log = History::default();
        log.merge(
            vec![
                part("turn.cancelling", json!({})),
                part("message.delta", json!({"text":"tail"})),
                part("turn.interrupted", json!({})),
            ],
            false,
        );
        log.merge(
            vec![
                part("message.started", json!({"role":"assistant"})),
                part("message.delta", json!({"text":"partial-"})),
            ],
            false,
        );
        room.activity.history = log;
        let text = render(&mut room, 77, 20).rows.join("\n");
        assert_eq!(text.matches("RPi").count(), 1);
        assert_eq!(text.matches("partial-tail").count(), 1);
        assert!(text.contains("current") && text.contains(tr("Interrupted", "已中断")));
        assert!(!text.contains("RPi · model"));
    }

    #[test]
    fn interleaved_tools_and_children_keep_their_own_results_and_safe_details() {
        let mut room = room(11, "answer");
        let mut log = History::default();
        let events = [
            ("input.resolved", "", json!({"inputId":"reply"})),
            ("tool.started", "file", json!({"name":"File change"})),
            ("tool.started", "test", json!({"name":"Command"})),
            ("tool.delta", "test", json!({"text":"first\nnext\nthird\n"})),
            ("agent.spawned", "", json!({"agentId":"agent"})),
            ("tool.completed", "file", json!({})),
            (
                "tool.delta",
                "test",
                json!({"text":"last\u{1b}]52;c;eA==\u{7}"}),
            ),
            ("tool.completed", "test", json!({"exitCode":2})),
            (
                "agent.completed",
                "",
                json!({"agentId":"agent","state":"interrupted"}),
            ),
        ];
        for (seq, (kind, id, body)) in events.into_iter().enumerate() {
            log.push(
                entry(
                    &json!({"turnId":"turn","itemId":id,"seq":seq+1,"payload":body}),
                    kind,
                    room.snapshot(),
                )
                .unwrap(),
            );
        }
        room.activity.history = log;
        let summary = render(&mut room, 117, 32).rows.join("\n");
        assert!(
            summary.contains(tr("File change · Completed", "File change · 已完成"))
                && !summary.contains("Exit 0")
        );
        assert!(
            summary.contains(tr("Command · Exit 2", "Command · 退出码 2"))
                && summary.contains(tr(
                    "Subagent · agent · Interrupted",
                    "子 Agent · agent · 已中断"
                ))
        );
        assert!(!summary.contains("#reply"));
        assert!(!summary.contains("first"));
        room.position.expanded = true;
        let expanded = render(&mut room, 117, 32).rows.join("\n");
        assert!(expanded.contains(tr("History", "历史")) && expanded.contains("first"));
        assert!(expanded.contains("answer") && !expanded.contains(['\x1b', '\x07']));
        assert!(expanded.contains("#reply"));
        assert_eq!(expanded.matches("Command").count(), 1);
    }

    #[test]
    fn historical_usage_needs_the_completed_turn_and_original_binding() {
        let room = room(4, "");
        let parse = |binding, turn| {
            entry(&json!({
            "turnId":"turn",
            "attribution":{"execution":{"bindingId":"b","provider":"codex","profileId":"codex","profileRevision":1}},
            "payload":{"usage":{"bindingId":binding,"items":[{"key":"usage.cost","kind":"metric","scope":"turn","source":"native","unit":"USD","value":0,"turnId":turn}]}}
        }),"turn.completed",room.snapshot()).unwrap()
        };
        assert!(
            matches!(parse("b","turn"),Entry::Outcome{usage:Some(text),..} if text.contains("0 USD native"))
        );
        assert!(matches!(
            parse("other", "turn"),
            Entry::Outcome { usage: None, .. }
        ));
        assert!(matches!(
            parse("b", "other"),
            Entry::Outcome { usage: None, .. }
        ));
    }
}

#[test]
fn unsupported_question_is_visible_without_becoming_a_prompt() {
    let room = super::tests::room(1, "");
    let event = serde_json::json!({"turnId":"turn","seq":2,"payload":{"unsupportedQuestion":true}});
    assert!(matches!(
        entry(&event, "turn.cancelling", room.snapshot()).unwrap(),
        Entry::Interaction { .. }
    ));
}
