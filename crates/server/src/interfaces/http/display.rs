//! Explicit opt-in on both recovery transports. Never forward source structs.
use super::Result;
use crate::{
    application::login::replay::Recovery,
    domain::display::{Content, Item, Kind, Measurement, Scope, context::Coverage},
};
use serde_json::{Value, json};
use yiwocode_protocol::error::ErrorCode::{InvalidArgument, StorageUnavailable};

pub(super) fn kinds(names: &[String]) -> Result<Vec<Kind>> {
    if names.is_empty() || names.len() > 16 {
        return Err(InvalidArgument);
    }
    let mut kinds = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || names[..i].contains(name)
        {
            return Err(InvalidArgument);
        }
        match name.as_str() {
            yiwocode_protocol::display::THINKING => kinds.push(Kind::Thinking),
            "metric" => kinds.push(Kind::Metric),
            "status" => kinds.push(Kind::Status),
            "widget" => kinds.push(Kind::Widget),
            "badge" => kinds.push(Kind::Badge),
            "notification" => kinds.push(Kind::Notification),
            "progress" => kinds.push(Kind::Progress),
            _ => (),
        }
    }
    Ok(kinds)
}

fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::Thinking => yiwocode_protocol::display::THINKING,
        Kind::Metric => "metric",
        Kind::Status => "status",
        Kind::Widget => "widget",
        Kind::Badge => "badge",
        Kind::Progress => "progress",
        Kind::Panel => "panel",
        Kind::Notification => "notification",
    }
}

pub(super) fn names(kinds: &[Kind]) -> Vec<&'static str> {
    kinds.iter().map(|k| name(*k)).collect()
}

pub(super) fn items(items: &[Item]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|i| {
                let mut value = json!({"key":i.key,"kind":name(i.kind())});
                match &i.content {
                    Content::Text { text, .. } => value["text"] = json!(text),
                    Content::Metric {
                        value: number,
                        unit,
                        scope,
                        source,
                        window_ms,
                        label,
                    } => {
                        value["value"] = json!(number);
                        value["unit"] = json!(unit);
                        value["scope"] = json!(match scope {
                            Scope::Turn(id) => {
                                value["turnId"] = json!(id);
                                "turn"
                            }
                            Scope::Binding => "binding",
                            Scope::Session => "session",
                        });
                        value["source"] = json!(match source {
                            Measurement::Native => "native",
                            Measurement::Calculated => "calculated",
                            Measurement::Estimated => "estimated",
                        });
                        if let Some(ms) = window_ms {
                            value["windowMs"] = json!(ms)
                        }
                        if let Some(s) = label {
                            value["text"] = json!(s)
                        }
                    }
                }
                value
            })
            .collect(),
    )
}

pub(super) fn frame(r: &Recovery) -> Result<Value> {
    let view = r.display.as_ref().ok_or(StorageUnavailable)?;
    let mut frame = json!({"version":1,"kind":"display","type":"display.updated",
        "sessionId":r.session.encode(),"bindingId":view.binding,"serial":view.serial,
        "throughSeq":r.high,"items":items(&view.items)});
    if let Some(coverage) = view.coverage {
        frame["contextCoverage"] = json!(match coverage {
            Coverage::Partial => "partial",
            Coverage::Complete => "complete",
        });
    }
    if let Some(t) = &view.thinking {
        use yiwocode_protocol::display::{Thinking, ThinkingStatus};
        let view = Thinking {
            turn_id: t.turn.clone(),
            revision: t.revision,
            status: if t.inferred {
                ThinkingStatus::Receiving
            } else if t.active {
                ThinkingStatus::Active
            } else if t.ended {
                ThinkingStatus::Ended
            } else {
                ThinkingStatus::Idle
            },
            text: t.text.clone(),
            limited: t.limited,
        };
        if !view.valid() {
            return Err(StorageUnavailable);
        }
        frame["thinking"] = json!(view);
    }
    Ok(frame)
}

#[cfg(test)]
mod adapters;

#[test]
fn thinking_requires_its_own_negotiation() {
    assert_eq!(names(&kinds(&["thinking".into()]).unwrap()), ["thinking"]);
    assert_eq!(names(&kinds(&["status".into()]).unwrap()), ["status"]);
}
