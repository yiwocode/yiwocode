//! Pin the public result of adapter replay independently of native frames.
//! The Web and Rust decoders consume the same display projections.
use super::items;
use crate::{StreamEvent, display::Item};
use serde_json::{Value, json};
use yiwocode_protocol::capabilities::{Decision, Offer, Reason, Sources};

mod acp;
mod agy;
mod claude;
mod codex;
mod grok;
mod pi;
mod rpi;

fn compare(case: &str, adapter: Offer, events: &[StreamEvent], readings: &[Item]) {
    let samples: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/tests/fixtures/adapter-views-v1.json"
    ))
    .unwrap();
    let sample = &samples[case];
    let trace: Vec<_> = events
        .iter()
        .map(|event| {
            use StreamEvent::*;
            match event {
                TurnStarted => "turn.started",
                MessageStarted => "message.started",
                Text(_) => "message.delta",
                MessageCompleted => "message.completed",
                ToolStarted(_) => "tool.started",
                ToolOutput(_) => "tool.delta",
                ToolCompleted(_) => "tool.completed",
                ToolFailed => "tool.failed",
                ChildSpawned => "agent.spawned",
                ChildCompleted | ChildInterrupted => "agent.completed",
                TurnCompleted => "turn.completed",
                TurnInterrupted => "turn.interrupted",
                TurnFailed => "turn.failed",
            }
        })
        .collect();
    assert!(
        sample["events"] == json!(trace),
        "Lifecycle mismatch for {case}"
    );
    assert!(
        sample["items"] == items(readings),
        "Reading mismatch for {case}"
    );
    let expected = sample["flags"].as_object().unwrap();
    let names: Vec<_> = expected.keys().map(String::as_str).collect();
    let enabled = || Offer::support(&names, &[]);
    let mut sources = Sources {
        server: enabled(),
        adapter,
        model: enabled(),
        policy: enabled(),
        client: enabled(),
    };
    for (name, state) in expected {
        let actual = match sources.decision(name) {
            Decision::Available => "available",
            Decision::Unavailable {
                reason: Reason::Unsupported,
            } => "unsupported",
            Decision::Unknown {
                reason: Reason::NotProbed,
            } => "unknown",
            _ => panic!("unexpected reason"),
        };
        assert!(state == actual, "Flag mismatch for {case} {name}");
    }
    sources.policy = Offer::support(&[], &[]);
    for name in names {
        assert_ne!(sources.decision(name), Decision::Available);
    }
}
