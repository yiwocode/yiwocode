//! Synthetic projections of Claude Code 2.1.353 print-mode records.
use super::*;
use serde_json::json;

const SESSION: &str = "12345678-1234-4123-8123-123456789abc";
fn send(c: &mut Claude, mut frame: Value) -> Result<Option<ClaudeEvent>> {
    if frame["type"] != "control_request" {
        frame["session_id"] = json!(SESSION);
    }
    c.receive(c.generation.get(), format!("{frame}\n").as_bytes())
}
fn event(c: &mut Claude, v: Value) -> Result<Option<ClaudeEvent>> {
    send(
        c,
        json!({"type":"stream_event","parent_tool_use_id":null,"event":v}),
    )
}
fn init(c: &mut Claude) {
    send(
        c,
        json!({"type":"system","subtype":"init","claude_code_version":"2.1.353"}),
    )
    .unwrap();
}
fn started() -> Claude {
    let mut c = Claude::new(NonZeroU64::MIN, SESSION, true).unwrap();
    assert_eq!(c.session_args(), ["--session-id", SESSION]);
    init(&mut c);
    c
}
fn begin(c: &mut Claude, id: &str) -> Result<Option<ClaudeEvent>> {
    event(
        c,
        json!({"type":"message_start","message":{"id":id,"role":"assistant","content":[]}}),
    )
}
fn open(c: &mut Claude, i: u32, block: Value) {
    event(
        c,
        json!({"type":"content_block_start","index":i,"content_block":block}),
    )
    .unwrap();
}
fn text(c: &mut Claude, i: u32, text: &str) -> Result<Option<ClaudeEvent>> {
    event(
        c,
        json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":text}}),
    )
}
fn finalize(c: &mut Claude, id: &str, i: u32, block: Value) {
    assert!(send(c,json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":id,"role":"assistant","content":[block]}})).unwrap().is_none());
    event(c, json!({"type":"content_block_stop","index":i})).unwrap();
}
fn stop(c: &mut Claude, reason: &str) {
    event(
        c,
        json!({"type":"message_delta","delta":{"stop_reason":reason}}),
    )
    .unwrap();
    assert!(matches!(
        event(c, json!({"type":"message_stop"})).unwrap(),
        Some(ClaudeEvent::Stream(StreamEvent::MessageCompleted))
    ));
}
fn result(text: &str) -> Value {
    json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","stop_reason":"end_turn","result":text,"permission_denials":[]})
}
fn start_text(c: &mut Claude, i: u32) {
    open(c, i, json!({"type":"text","text":""}));
}
fn confirm_text(c: &mut Claude, id: &str, i: u32, t: &str) {
    finalize(c, id, i, json!({"type":"text","text":t}));
}

#[test]
fn partial_blocks_resume_at_exact_prefix_only() {
    let mut c = started();
    begin(&mut c, "a").unwrap();
    start_text(&mut c, 0);
    assert!(
        matches!(text(&mut c,0,"one").unwrap(),Some(ClaudeEvent::Stream(StreamEvent::Text(s))) if s=="one")
    );
    confirm_text(&mut c, "a", 0, "one");
    start_text(&mut c, 1);
    text(&mut c, 1, "二").unwrap();
    c.disconnected();
    assert!(!c.completed());
    assert!(c.resume(NonZeroU64::MIN, SESSION, true).is_err());
    assert!(
        c.resume(NonZeroU64::new(2).unwrap(), "other", true)
            .is_err()
    );
    c.resume(NonZeroU64::new(2).unwrap(), SESSION, true)
        .unwrap();
    assert_eq!(c.session_args(), ["--resume", SESSION]);
    init(&mut c);
    assert!(begin(&mut c, "a").unwrap().is_none());
    start_text(&mut c, 0);
    assert!(text(&mut c, 0, "o").unwrap().is_none());
    assert!(text(&mut c, 0, "ne").unwrap().is_none());
    confirm_text(&mut c, "a", 0, "one");
    start_text(&mut c, 1);
    assert!(
        matches!(text(&mut c,1,"二!").unwrap(),Some(ClaudeEvent::Stream(StreamEvent::Text(s))) if s=="!")
    );
    confirm_text(&mut c, "a", 1, "二!");
    stop(&mut c, "end_turn");
    assert!(!c.completed());
    let mut end = result("one二!");
    end["usage"] = json!({"output_tokens":1});
    assert!(matches!(
        send(&mut c, end).unwrap(),
        Some(ClaudeEvent::Stream(StreamEvent::TurnCompleted))
    ));
    assert!(c.take_usage().is_none());
    assert!(c.completed());
}

fn permission(c: &mut Claude) -> ClaudePermission {
    begin(c, "tool").unwrap();
    let block = json!({"type":"tool_use","name":"Write","id":"call","input":{}});
    open(c, 0, block.clone());
    event(c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}})).unwrap();
    finalize(c, "tool", 0, block);
    stop(c, "tool_use");
    let Some(ClaudeEvent::Permission(t))=send(c,json!({"type":"control_request","request_id":"req","request":{"subtype":"can_use_tool","tool_name":"Write","tool_use_id":"call","input":{}}})).unwrap() else{panic!("expected permission")};
    t
}
#[test]
fn permission_is_one_shot_and_invalid_after_loss() {
    let mut c = started();
    let mut other = started();
    let ticket = permission(&mut c);
    let second = permission(&mut other);
    assert!(other.deny(&ticket).is_err());
    other.disconnected();
    assert!(other.deny(&second).is_err());
    assert!(!other.completed());
    let response: Value = serde_json::from_slice(&c.deny(&ticket).unwrap()).unwrap();
    assert_eq!(response["response"]["request_id"], "req");
    assert_eq!(response["response"]["response"]["behavior"], "deny");
    assert_eq!(response["response"]["response"]["toolUseID"], "call");
    assert!(c.deny(&ticket).is_err());
    let outcome = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"Denied by user"}]}});
    assert!(matches!(send(&mut c,outcome).unwrap(),Some(ClaudeEvent::Denied(t)) if t==ticket));
    begin(&mut c, "next").unwrap();
    start_text(&mut c, 0);
    text(&mut c, 0, "ok").unwrap();
    confirm_text(&mut c, "next", 0, "ok");
    stop(&mut c, "end_turn");
    let mut end = result("ok");
    end["permission_denials"] = json!([{"tool_name":"Write","tool_use_id":"call","tool_input":{}}]);
    send(&mut c, end).unwrap();
    assert!(c.completed());
}

#[test]
fn missing_login_and_unconfirmed_result() {
    let Err(e) = Claude::new(NonZeroU64::MIN, SESSION, false) else {
        panic!("login required")
    };
    assert!(e.to_string().contains("claude auth login"));
    let mut c = started();
    begin(&mut c, "a").unwrap();
    start_text(&mut c, 0);
    text(&mut c, 0, "partial").unwrap();
    assert!(send(&mut c, result("partial")).is_err());
    assert!(!c.completed());
}

#[test]
fn partial_text_after_denial_never_replays_the_tool() {
    let mut c = started();
    let ticket = permission(&mut c);
    c.deny(&ticket).unwrap();
    let denied = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"Denied by user"}]}});
    send(&mut c, denied).unwrap();
    begin(&mut c, "next").unwrap();
    start_text(&mut c, 0);
    text(&mut c, 0, "ok").unwrap();
    c.disconnected();
    c.disconnected();
    let generation = NonZeroU64::new(2).unwrap();
    assert!(matches!(
        c.resume(generation, SESSION, false),
        Err(ClaudeError::Login)
    ));
    c.resume(generation, SESSION, true).unwrap();
    assert!(c.deny(&ticket).is_err());
    init(&mut c);
    assert!(begin(&mut c, "next").unwrap().is_none());
    start_text(&mut c, 0);
    assert!(text(&mut c, 0, "ok").unwrap().is_none());
    confirm_text(&mut c, "next", 0, "ok");
    stop(&mut c, "end_turn");
    let mut end = result("ok");
    end["permission_denials"] = json!([{"tool_name":"Write","tool_use_id":"call","tool_input":{}}]);
    send(&mut c, end).unwrap();
    assert!(c.completed());
}

#[test]
fn mismatched_replay_or_final_block_fails_closed() {
    for case in 0..5 {
        let mut c = started();
        begin(&mut c, "a").unwrap();
        start_text(&mut c, 0);
        text(&mut c, 0, "prefix").unwrap();
        c.disconnected();
        c.resume(NonZeroU64::new(2).unwrap(), SESSION, true)
            .unwrap();
        init(&mut c);
        if case == 0 {
            assert!(begin(&mut c, "different").is_err());
        } else {
            begin(&mut c, "a").unwrap();
            start_text(&mut c, 0);
            match case {
                1 => assert!(text(&mut c, 1, "prefix").is_err()),
                2 => assert!(text(&mut c, 0, "other").is_err()),
                3 => {
                    text(&mut c, 0, "pre").unwrap();
                    assert!(send(&mut c,json!({"type":"assistant","message":{"role":"assistant","id":"a","content":[{"type":"text","text":"pre"}]}})).is_err());
                }
                _ => assert!(c.receive(1, b"{}\n").is_err()),
            }
        }
        assert!(!c.completed());
        assert!(text(&mut c, 0, "prefix").is_err());
    }
}

#[test]
fn malformed_or_unrelated_records_expire_tickets() {
    for frame in [
        b"{}\n{}\n".to_vec(),
        vec![0; MAX_FRAME + 1],
        b"{\"type\":\"system\",\"\\u0074ype\":\"system\"}\n".to_vec(),
        b"{\"type\":\"control_cancel_request\",\"request_id\":\"req\"}\n".to_vec(),
    ] {
        let mut c = started();
        let ticket = permission(&mut c);
        assert!(c.receive(1, &frame).is_err());
        assert!(c.deny(&ticket).is_err());
    }
    for field in ["tool_use_id", "is_error", "content"] {
        let mut c = started();
        let ticket = permission(&mut c);
        c.deny(&ticket).unwrap();
        let mut bad = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"Denied by user"}]}});
        bad["message"]["content"][0][field] = json!("private");
        let Err(error) = send(&mut c, bad) else {
            panic!("expected invalid denial")
        };
        assert!(!format!("{error:?}").contains("private"));
        assert!(!c.completed());
    }
}

#[test]
fn final_result_requires_matching_text_and_unambiguous_success() {
    for field in [
        "terminal_reason",
        "stop_reason",
        "result",
        "api_error_status",
        "is_error",
        "permission_denials",
    ] {
        let mut c = started();
        begin(&mut c, "a").unwrap();
        start_text(&mut c, 0);
        text(&mut c, 0, "ok").unwrap();
        confirm_text(&mut c, "a", 0, "ok");
        stop(&mut c, "end_turn");
        let mut bad = result("ok");
        bad[field] = json!("conflict");
        assert!(send(&mut c, bad).is_err(), "{field}");
        assert!(!c.completed());
    }
}

#[test]
fn premature_stop_evidence_invalidates_all_later_success() {
    for initial in [true, false] {
        let mut c = started();
        let mut message =
            json!({"id":"a","role":"assistant","content":[],"stop_reason":"max_tokens"});
        let premature = if initial {
            event(&mut c, json!({"type":"message_start","message":message}))
        } else {
            begin(&mut c, "a").unwrap();
            start_text(&mut c, 0);
            text(&mut c, 0, "ok").unwrap();
            message["content"] = json!([{"type":"text","text":"ok"}]);
            send(&mut c, json!({"type":"assistant","message":message}))
        };
        assert!(premature.is_err());
        assert!(event(&mut c, json!({"type":"content_block_stop","index":0})).is_err());
        assert!(
            event(
                &mut c,
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}})
            )
            .is_err()
        );
        assert!(event(&mut c, json!({"type":"message_stop"})).is_err());
        assert!(send(&mut c, result("ok")).is_err());
        assert!(!c.completed());
    }
}
