//! Grok Build 1.0.116 synthetic one-shot processes.
use super::*;
use crate::{Grok, GrokError, GrokResume, display::TurnMeter};

const SESSION: &str = "12345678-1234-4123-8123-123456789abc";
const FIRST: &str = "12345678-1234-4123-8123-123456789abd";
const SECOND: &str = "12345678-1234-4123-8123-123456789abe";

fn fresh() -> Grok {
    let mut g = Grok::new(7.try_into().unwrap(), "binding", "/work", SESSION).unwrap();
    g.prompt("one").unwrap();
    g
}

fn end(request: &str) -> Value {
    json!({"type":"end","sessionId":SESSION,"stopReason":"end_turn","requestId":request,"cwd":"/work"})
}

fn check(g: Grok, case: &str, expected: Option<&str>) -> Option<GrokResume> {
    let report = g.finish_report(true).unwrap();
    let flags = report.capabilities();
    let (events, usage, resume) = report.into_events();
    if let Some(text) = expected {
        assert!(matches!(&events[2],StreamEvent::Text(s) if s==text));
    }
    let mut meter = TurnMeter::dispatch("turn_1", 0).unwrap();
    if let Some(usage) = usage {
        assert!(meter.report(1, usage, None).unwrap());
    }
    compare(case, flags, &events, &meter.items());
    resume
}

fn next() -> Grok {
    let mut g = fresh();
    let counts = json!({"input_tokens":12,"output_tokens":7,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"reasoning_tokens":0});
    let notice = json!({"type":"usage","usage":counts});
    let mut result = end(FIRST);
    result["usage"] = counts;
    result["usage"]["total_tokens"] = json!(19);
    let first = json!({"type":"text","data":"first"});
    let stream = format!("{first}\n{notice}\n{notice}\n{result}\n");
    for part in stream.as_bytes().chunks(7) {
        g.feed(7, part).unwrap();
    }
    let token = check(g, "grok-1.0.116-full", Some("first")).unwrap();
    let mut resumed = token
        .resume(8.try_into().unwrap(), "binding", "/work")
        .unwrap();
    assert!(resumed.args().ends_with(&["--resume", SESSION]));
    resumed.prompt("two").unwrap();
    resumed
        .feed(8, b"{\"type\":\"text\",\"data\":\"second\"}\n")
        .unwrap();
    resumed
}

#[test]
fn grok_mapping_keeps_process_usage_separate() {
    for mode in ["reduced", "missing"] {
        let mut g = next();
        let mut result = end(SECOND);
        if mode == "reduced" {
            result["usage"] = json!({"output_tokens":3});
        }
        let notice = json!({"type":"usage","usage":{"input_tokens":13,"output_tokens":3}});
        g.feed(8, format!("{notice}\n{result}\n").as_bytes())
            .unwrap();
        assert!(check(g, &format!("grok-1.0.116-{mode}"), Some("second")).is_some());
    }
    let mut g = next();
    let mut result = end(SECOND);
    result["stopReason"] = json!("cancelled");
    result["usage"] = json!({"output_tokens":3});
    g.feed(8, format!("{result}\n").as_bytes()).unwrap();
    assert!(check(g, "grok-1.0.116-cancelled", None).is_none());
}

#[test]
fn grok_mapping_withholds_truncated_or_stale_readings() {
    for fault in [
        "partial", "session", "request", "foreign", "count", "conflict", "exit",
    ] {
        let mut g = next();
        let mut result = end(SECOND);
        result["usage"] = json!({"output_tokens":3});
        let mut notice = json!({"type":"usage","usage":{"output_tokens":3}});
        match fault {
            "session" => result["sessionId"] = json!(FIRST),
            "request" => result["requestId"] = json!(FIRST),
            "foreign" => notice["sessionId"] = json!(FIRST),
            "count" => result["usage"]["output_tokens"] = json!(-1),
            "conflict" => notice["usage"]["output_tokens"] = json!(40),
            _ => {}
        }
        let input = format!("{notice}\n{result}\n");
        let batch = if fault == "partial" {
            input.trim_end()
        } else {
            &input
        };
        let received = g.feed(8, batch.as_bytes());
        assert_eq!(
            received.is_ok(),
            matches!(fault, "partial" | "exit"),
            "{fault}"
        );
        assert!(matches!(
            g.finish_report(fault != "exit"),
            Err(GrokError::Uncertain)
        ));
    }
}
