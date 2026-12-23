//! Only private, authorized coding rooms retain a contiguous activity window.
//! The snapshot owns the message bodies. Consecutive deltas need one slot.
use super::{Error, Snapshot, Wire, tr};
use serde_json::Value;

const LIMIT: usize = 512;
const PAGE: u64 = 100;
const PAGES_PER_POLL: u64 = 6;

#[derive(PartialEq)]
enum Entry {
    Text(String, String),
    Tool(String, String),
    Outcome(String),
    Refused { turn: String, request: String },
    Other,
}

#[derive(Default, PartialEq)]
pub(in crate::tui::live) struct History {
    after: u64,
    through: u64,
    covered: bool,
    entries: Vec<Entry>,
}

impl History {
    pub(super) fn result(&self) -> Option<&str> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Outcome(kind) => Some(kind.as_str()),
            Entry::Refused { .. } => Some("turn.failed"),
            _ => None,
        })
    }

    pub(super) fn refused(&self, submitted: &crate::connections::SubmittedDraft) -> bool {
        self.entries.iter().any(|entry| matches!(entry,
            Entry::Refused { turn, request } if turn == &submitted.turn && request == &submitted.request
        ))
    }

    pub(super) fn tools(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().filter_map(|entry| match entry {
            Entry::Tool(turn, text) => Some((turn.as_str(), text.as_str())),
            _ => None,
        })
    }

    pub(in crate::tui::live) fn pending(&self) -> bool {
        self.after > 0 && !self.covered && self.entries.len() < LIMIT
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
        // Start at the newest page on reopen or after a large gap. Never
        // splice old activity across an unverified range.
        if self.through == 0 || state.through_seq - self.through > PAGE * PAGES_PER_POLL {
            self = Self {
                after: state.through_seq,
                through: state.through_seq,
                ..Self::default()
            };
        }
        for _ in 0..PAGES_PER_POLL {
            let append = self.through < state.through_seq;
            let (after, through) = if append {
                (
                    self.through,
                    self.through.saturating_add(PAGE).min(state.through_seq),
                )
            } else if self.pending() {
                (self.after.saturating_sub(PAGE), self.after)
            } else {
                break;
            };
            let page = wire.event_range(token, state, true, after, through).await?;
            let mut entries = Vec::with_capacity(page.len());
            for event in &page {
                let kind = event["type"].as_str().ok_or(Error::Protocol)?;
                crate::presentation::event_time(
                    event["timestamp"].as_str().ok_or(Error::Protocol)?,
                )?;
                if kind == "message.started"
                    && oldest.is_some()
                    && event["itemId"].as_str() == oldest
                {
                    self.covered = true;
                }
                entries.push(entry(event, kind)?);
            }
            if append {
                self.through = through;
                self.entries.append(&mut entries);
            } else {
                self.after = after;
                entries.append(&mut self.entries);
                self.entries = entries;
            }
            self.entries
                .dedup_by(|a, b| matches!(a, Entry::Text(..)) && a == b);
            self.entries
                .drain(..self.entries.len().saturating_sub(LIMIT));
            self.covered |= oldest.is_none() || self.entries.len() == LIMIT;
        }
        Ok(self)
    }
}

fn entry(event: &Value, kind: &str) -> Result<Entry, Error> {
    let body = &event["payload"];
    let turn = || {
        event["turnId"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Protocol)
    };
    Ok(match kind {
        "message.delta" => Entry::Text(
            turn()?,
            event["itemId"].as_str().ok_or(Error::Protocol)?.into(),
        ),
        "turn.failed" if body["notDispatched"] == true => Entry::Refused {
            turn: turn()?,
            request: event["requestId"].as_str().ok_or(Error::Protocol)?.into(),
        },
        "turn.completed" | "turn.failed" | "turn.interrupted" | "dispatch.unknown" => {
            Entry::Outcome(kind.into())
        }
        "tool.started" => Entry::Tool(
            turn()?,
            format!(
                "[{}] {}",
                tr("Tool", "工具"),
                body["name"].as_str().ok_or(Error::Protocol)?
            ),
        ),
        "tool.delta" => Entry::Tool(
            turn()?,
            body["text"].as_str().ok_or(Error::Protocol)?.into(),
        ),
        "tool.completed" => {
            let code = body["exitCode"].as_i64().ok_or(Error::Protocol)?;
            Entry::Tool(turn()?, ui_format!("[Exit {code}]", "[退出码 {code}]"))
        }
        "tool.failed" => Entry::Tool(turn()?, tr("[Tool failed]", "[工具失败]").into()),
        _ => Entry::Other,
    })
}

#[test]
fn only_a_correlated_refusal_allows_draft_recovery() {
    let submitted = crate::connections::SubmittedDraft {
        turn: "turn".into(),
        request: "request".into(),
        text: "draft".into(),
    };
    let event = serde_json::json!({
        "turnId": "turn", "requestId": "request", "payload": {"notDispatched": true}
    });
    let refused = |kind: &str, event: &Value| {
        History {
            entries: vec![entry(event, kind).unwrap()],
            ..History::default()
        }
        .refused(&submitted)
    };
    assert!(refused("turn.failed", &event));
    assert!(!refused("dispatch.unknown", &event));
    for field in ["turnId", "requestId", "payload"] {
        let mut stale = event.clone();
        stale[field] = Value::from("other");
        assert!(!refused("turn.failed", &stale));
    }
}
