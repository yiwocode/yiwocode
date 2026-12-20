//! Claude Code 2.1.353 print-mode replay with one refused Write.
use super::*;
use crate::{Claude, ClaudeError, ClaudeEvent, ClaudePermission, display::TurnMeter};

const SESSION: &str = "12345678-1234-4123-8123-123456789abc";

fn send(c: &mut Claude, mut frame: Value) -> Result<Option<ClaudeEvent>, ClaudeError> {
    if frame["type"] != "control_request" {
        frame["session_id"] = json!(SESSION);
    }
    c.receive(7, format!("{frame}\n").as_bytes())
}

fn stream(c: &mut Claude, events: &mut Vec<StreamEvent>, frame: Value) {
    let frame = match frame["type"].as_str() {
        Some("assistant" | "system" | "result") => frame,
        _ => json!({"type":"stream_event","event":frame}),
    };
    match send(c, frame).unwrap() {
        Some(ClaudeEvent::Stream(e)) => events.push(e),
        None => {}
        _ => panic!("unexpected permission event"),
    }
}

fn message(
    c: &mut Claude,
    events: &mut Vec<StreamEvent>,
    id: &str,
    blocks: &[Value],
    reason: &str,
) {
    stream(
        c,
        events,
        json!({"type":"message_start","message":{"id":id,"role":"assistant","content":[]}}),
    );
    for (index, block) in blocks.iter().enumerate() {
        let mut start = block.clone();
        let delta = if block["type"] == "text" {
            start["text"] = json!("");
            json!({"type":"text_delta","text":block["text"]})
        } else {
            start["input"] = json!({});
            json!({"type":"input_json_delta","partial_json":block["input"].to_string()})
        };
        stream(
            c,
            events,
            json!({"type":"content_block_start","index":index,"content_block":start}),
        );
        stream(
            c,
            events,
            json!({"type":"content_block_delta","index":index,"delta":delta}),
        );
        stream(
            c,
            events,
            json!({"type":"assistant","message":{"id":id,"role":"assistant","content":[block]}}),
        );
        stream(
            c,
            events,
            json!({"type":"content_block_stop","index":index}),
        );
    }
    stream(
        c,
        events,
        json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":99}}),
    );
    stream(c, events, json!({"type":"message_stop"}));
}

fn request() -> Value {
    json!({"type":"control_request","request_id":"req","request":{"subtype":"can_use_tool","tool_name":"Write","tool_use_id":"call","input":{"content":"private"}}})
}

fn denied() -> (Claude, ClaudePermission, Vec<StreamEvent>) {
    let mut c = Claude::new(7.try_into().unwrap(), SESSION, true).unwrap();
    let mut events = vec![];
    stream(
        &mut c,
        &mut events,
        json!({"type":"system","subtype":"init","claude_code_version":"2.1.353","tools":["Write"]}),
    );
    message(
        &mut c,
        &mut events,
        "first",
        &[json!({"type":"tool_use","id":"call","name":"Write","input":{"content":"private"}})],
        "tool_use",
    );
    let Some(ClaudeEvent::Permission(ticket)) = send(&mut c, request()).unwrap() else {
        panic!("missing ticket")
    };
    compare("claude-2.1.353-pending", c.capabilities(), &events, &[]);
    let response: Value = serde_json::from_slice(&c.deny(&ticket).unwrap()).unwrap();
    assert_eq!(response["response"]["response"]["behavior"], "deny");
    assert!(c.deny(&ticket).is_err());
    compare("claude-2.1.353-sent", c.capabilities(), &events, &[]);
    let outcome = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"Denied by user"}]}});
    assert!(matches!(send(&mut c,outcome).unwrap(),Some(ClaudeEvent::Denied(t)) if t==ticket));
    (c, ticket, events)
}

fn finish(c: &mut Claude, events: &mut Vec<StreamEvent>) -> Value {
    message(
        c,
        events,
        "last",
        &[
            json!({"type":"text","text":"no "}),
            json!({"type":"text","text":"write"}),
        ],
        "end_turn",
    );
    assert!(c.take_usage().is_none());
    json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","terminal_reason":"completed","result":"no write","permission_denials":[{"tool_name":"Write","tool_use_id":"call","tool_input":{"content":"private"}}],"usage":{"input_tokens":12,"output_tokens":7,"cache_read_input_tokens":0,"cache_creation_input_tokens":2}})
}

#[test]
fn claude_mapping_counts_only_the_verified_result_once() {
    for mode in ["full", "reduced", "missing"] {
        let (mut c, ticket, mut events) = denied();
        let mut result = finish(&mut c, &mut events);
        match mode {
            "missing" => {
                result.as_object_mut().unwrap().remove("usage");
            }
            "reduced" => {
                result["usage"]
                    .as_object_mut()
                    .unwrap()
                    .remove("output_tokens");
            }
            _ => {}
        }
        stream(&mut c, &mut events, result.clone());
        assert!(matches!(send(&mut c, result), Err(ClaudeError::State)));
        assert!(c.completed() && c.deny(&ticket).is_err());
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "no write");
        let offer = c.capabilities();
        let mut meter = TurnMeter::dispatch("turn_1", 0).unwrap();
        if let Some(usage) = c.take_usage() {
            assert!(meter.report(1, usage, None).unwrap());
        }
        assert!(c.take_usage().is_none());
        compare(
            &format!("claude-2.1.353-{mode}"),
            offer,
            &events,
            &meter.items(),
        );
    }
}

#[test]
fn claude_mapping_fences_replayed_requests_and_invalid_results() {
    let (mut c, ticket, _) = denied();
    assert!(send(&mut c, request()).is_err());
    assert!(c.deny(&ticket).is_err() && !c.completed());
    for field in ["count", "usage", "permission_denials", "result"] {
        let (mut c, ticket, mut events) = denied();
        let mut result = finish(&mut c, &mut events);
        let valid = result.clone();
        match field {
            "count" => result["usage"]["output_tokens"] = json!(-1),
            "usage" => result["usage"] = json!("private"),
            "permission_denials" => result[field] = json!([]),
            _ => result[field] = json!("wrong"),
        }
        assert!(matches!(send(&mut c, result), Err(ClaudeError::Protocol)));
        assert!(send(&mut c, valid).is_err() && !c.completed());
        assert!(c.take_usage().is_none() && c.deny(&ticket).is_err());
        compare("claude-2.1.353-failed", c.capabilities(), &events, &[]);
    }
}
