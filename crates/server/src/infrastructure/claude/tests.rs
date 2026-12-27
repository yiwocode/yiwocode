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

fn write_request(c: &mut Claude) {
    tool_request(c, "Write");
}
fn tool_request(c: &mut Claude, name: &str) {
    begin(c, "tool").unwrap();
    let block = json!({"type":"tool_use","name":name,"id":"call","input":{}});
    open(c, 0, block.clone());
    event(c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}})).unwrap();
    finalize(c, "tool", 0, block);
    stop(c, "tool_use");
}
fn permission(c: &mut Claude) -> ClaudePermission {
    write_request(c);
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
fn claude_deny_duplicate_timer_actions_without_a_second_prompt() {
    for name in ["CronCreate", "CronDelete", "CronList"] {
        let mut c = started();
        tool_request(&mut c, name);
        let Some(ClaudeEvent::Permission(ticket))=send(&mut c,json!({"type":"control_request","request_id":"repeat","request":{"subtype":"can_use_tool","tool_name":name,"tool_use_id":"call","input":{}}})).unwrap() else {panic!("missing repeated request")};
        let wire = c.block_extra_wake(&ticket).unwrap();
        assert!(c.block_extra_wake(&ticket).is_err());
        let response: Value = serde_json::from_slice(&wire).unwrap();
        assert_eq!(response["response"]["response"]["behavior"], "deny");
        let reason = &response["response"]["response"]["message"];
        assert_ne!(reason, "Denied by user");
        send(&mut c,json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":reason}]}})).unwrap();
    }
}

#[test]
fn claude_second_result_must_not_reuse_the_first_denial() {
    let mut c = started();
    tool_request(&mut c, "ScheduleWakeup");
    let Some(ClaudeEvent::Permission(ticket)) = send(&mut c,json!({"type":"control_request","request_id":"repeat","request":{"subtype":"can_use_tool","tool_name":"ScheduleWakeup","tool_use_id":"call","input":{}}})).unwrap() else { panic!("missing repeated request") };
    let wire = c.block_extra_wake(&ticket).unwrap();
    assert!(c.block_extra_wake(&ticket).is_err());
    let response: Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(response["response"]["request_id"], "repeat");
    assert_eq!(response["response"]["response"]["behavior"], "deny");
    send(&mut c, json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"Only one approved wake-up per turn"}]}})).unwrap();
    let mut first = result("ok");
    first["permission_denials"] =
        json!([{"tool_name":"ScheduleWakeup","tool_use_id":"call","tool_input":{}}]);
    for (id, receipt) in [("first", first), ("woken", result("ok"))] {
        begin(&mut c, id).unwrap();
        start_text(&mut c, 0);
        text(&mut c, 0, "ok").unwrap();
        confirm_text(&mut c, id, 0, "ok");
        stop(&mut c, "end_turn");
        send(&mut c, receipt).unwrap();
        assert!(c.completed());
        assert_eq!(c.settled.len(), 1);
        c.phase = Phase::Init;
        init(&mut c);
    }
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

#[test]
fn write_requires_matching_input_and_verified_create_result() {
    let mut c = started();
    let ticket = permission(&mut c);
    let input = json!({"file_path":"/work/report.txt","content":"draft"});
    assert!(c.allow(&ticket, &input).is_err());
    assert!(c.deny(&ticket).is_ok());

    for changed in [true, false] {
        let mut c = started();
        begin(&mut c, "tool").unwrap();
        let mut block = json!({"type":"tool_use","name":"Write","id":"call","input":{}});
        open(&mut c, 0, block.clone());
        event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":input.to_string()}})).unwrap();
        block["input"] = input.clone();
        finalize(&mut c, "tool", 0, block);
        stop(&mut c, "tool_use");
        let Some(ClaudeEvent::Permission(ticket))=send(&mut c,json!({"type":"control_request","request_id":"req","request":{"subtype":"can_use_tool","tool_name":"Write","tool_use_id":"call","input":input}})).unwrap() else { panic!("missing request") };
        let response: Value = serde_json::from_slice(&c.allow(&ticket, &input).unwrap()).unwrap();
        assert!(c.tool.as_ref().unwrap().unconfirmed());
        assert_eq!(response["response"]["response"]["updatedInput"], input);
        assert!(c.allow(&ticket, &input).is_err());
        assert!(c.deny(&ticket).is_err());
        let received = send(
            &mut c,
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call"}]},
            "tool_use_result":{"type":"create","filePath":"/work/report.txt","content":if changed {"other"} else {"draft"},"userModified":false}}),
        );
        if changed {
            assert!(received.is_err());
        } else {
            assert!(matches!(received,Ok(Some(ClaudeEvent::Written(t))) if t==ticket));
            assert!(!c.tool.as_ref().unwrap().unconfirmed());
        }
    }
}

#[test]
fn native_read_requirement_cannot_fabricate_a_permission() {
    let mut c = started();
    write_request(&mut c);
    let refusal = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true}]},
        "tool_result_meta":[{"id":"call","file_refusal":{"reason":"not_read"}}]});
    assert!(matches!(
        send(&mut c, refusal.clone()),
        Ok(Some(ClaudeEvent::Stream(StreamEvent::ToolFailed)))
    ));
    assert!(send(&mut c, refusal.clone()).is_err());
    let mut c = started();
    write_request(&mut c);
    let mut invalid = refusal;
    invalid["tool_result_meta"][0]["id"] = json!("other");
    assert!(send(&mut c, invalid).is_err());
}

#[test]
fn private_thinking_never_becomes_assistant_text() {
    let mut c = started();
    begin(&mut c, "a").unwrap();
    open(&mut c, 0, json!({"type":"thinking","thinking":""}));
    assert!(
        send(
            &mut c,
            json!({"type":"system","subtype":"thinking_tokens","estimated_tokens":1})
        )
        .unwrap()
        .is_none()
    );
    assert!(event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"private"}})).unwrap().is_none());
    assert!(event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque"}})).unwrap().is_none());
    finalize(
        &mut c,
        "a",
        0,
        json!({"type":"thinking","thinking":"private","signature":""}),
    );
    start_text(&mut c, 1);
    text(&mut c, 1, "answer").unwrap();
    confirm_text(&mut c, "a", 1, "answer");
    stop(&mut c, "end_turn");
    send(&mut c, result("answer")).unwrap();
    assert!(c.completed());

    let mut c = started();
    begin(&mut c, "b").unwrap();
    open(&mut c, 0, json!({"type":"thinking","thinking":""}));
    assert!(text(&mut c, 0, "injected").is_err());
}

#[test]
fn early_tool_control_waits_for_the_verified_message_end() {
    for case in ["ok", "misbound", "duplicate", "wrong_stop", "early_refusal"] {
        let mut c = started();
        begin(&mut c, "tool").unwrap();
        let block = json!({"type":"tool_use","name":"Write","id":"call","input":{}});
        open(&mut c, 0, block.clone());
        event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}})).unwrap();
        finalize(&mut c, "tool", 0, block);
        let mut held = std::collections::VecDeque::new();
        let mut frame = if case == "early_refusal" {
            json!({"type":"user","session_id":SESSION,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true}]},
                "tool_result_meta":[{"id":"call","file_refusal":{"reason":"not_read"}}]})
        } else {
            json!({"type":"control_request","request_id":"req","request":{"subtype":"can_use_tool","tool_name":"Write","tool_use_id":if case=="misbound" {"other"} else {"call"},"input":{}}})
        };
        let mut copy = frame.clone();
        assert!(
            live::ordered(&mut c, &mut held, &mut frame)
                .unwrap()
                .is_none()
        );
        if case == "duplicate" {
            assert!(live::ordered(&mut c, &mut held, &mut copy).is_err());
            continue;
        }
        if case == "wrong_stop" {
            assert!(
                event(
                    &mut c,
                    json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}})
                )
                .is_err()
            );
            continue;
        }
        event(
            &mut c,
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
        )
        .unwrap();
        let mut end =
            json!({"type":"stream_event","session_id":SESSION,"event":{"type":"message_stop"}});
        let received = live::ordered(&mut c, &mut held, &mut end);
        match case {
            "ok" => {
                let Some(ClaudeEvent::Permission(ticket)) = received.unwrap() else {
                    panic!("missing decision")
                };
                assert_eq!(end["request"]["input"], json!({}));
                assert!(c.deny(&ticket).is_ok());
            }
            "early_refusal" => assert!(matches!(
                received,
                Ok(Some(ClaudeEvent::Stream(StreamEvent::ToolFailed)))
            )),
            _ => assert!(received.is_err()),
        }
    }
}

#[test]
fn multiple_native_requests_must_bind_their_own_tool_and_decision() {
    let mut c = started();
    begin(&mut c, "pair").unwrap();
    for i in 0..2 {
        let mut b = json!({"type":"tool_use","id":format!("r{i}"),"name":"Read","input":{}});
        open(&mut c, i, b.clone());
        b["input"] = json!({"file_path":format!("/repo/{i}")});
        event(&mut c,json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":b["input"].to_string()}})).unwrap();
        finalize(&mut c, "pair", i, b);
    }
    stop(&mut c, "tool_use");
    let mut old = None;
    for i in 0..2 {
        let input = json!({"file_path":format!("/repo/{i}")});
        let Some(ClaudeEvent::Permission(ticket))=send(&mut c,json!({"type":"control_request","request_id":format!("req{i}"),"request":{"subtype":"can_use_tool","tool_name":"Read","tool_use_id":format!("r{i}"),"input":input}})).unwrap() else { panic!("expected read permission") };
        if let Some(prior) = old {
            assert!(c.deny(&prior).is_err());
        }
        assert!(c.allow(&ticket, &input).is_ok());
        let result = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("r{i}"),"content":"test"}]},"tool_use_result":{"type":"text","file":{"filePath":input["file_path"],"content":"test"}}});
        assert!(send(&mut c, result).unwrap().is_some());
        old = Some(ticket);
    }
    begin(&mut c, "answer").unwrap();
}

#[test]
fn only_the_observed_safe_edit_default_may_be_inserted() {
    let empty = json!({"id":"edit","name":"Edit","input":{}});
    for (streamed, confirmed, ok) in [
        (json!({}), false, true),
        (json!({}), true, false),
        (json!({"replace_all":null}), false, false),
        (json!({"replace_all":true}), false, false),
    ] {
        let mut tool = Tool::new(&empty).unwrap();
        let mut block = empty.clone();
        block["input"]["replace_all"] = json!(confirmed);
        assert_eq!(tool.confirm(&block, &streamed.to_string()).is_ok(), ok);
    }
}

#[test]
fn reject_a_misbound_batch_before_offering_the_first_decision() {
    let mut c = started();
    begin(&mut c, "tool").unwrap();
    let block = json!({"type":"tool_use","name":"Write","id":"call","input":{}});
    open(&mut c, 0, block.clone());
    event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}})).unwrap();
    finalize(&mut c, "tool", 0, block);
    let mut held = std::collections::VecDeque::new();
    for id in ["call", "unknown"] {
        let mut frame = json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool","tool_name":"Write","tool_use_id":id,"input":{}}});
        assert!(
            live::ordered(&mut c, &mut held, &mut frame)
                .unwrap()
                .is_none()
        );
    }
    event(
        &mut c,
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
    )
    .unwrap();
    let mut end =
        json!({"type":"stream_event","session_id":SESSION,"event":{"type":"message_stop"}});
    assert!(live::ordered(&mut c, &mut held, &mut end).is_err());
}

#[test]
fn structured_output_requires_the_requested_shape_and_correlated_receipts() {
    for n in 0..5 {
        let mut c = started();
        c.output = Some(serde_json::from_value(json!({"count":"integer"})).unwrap());
        begin(&mut c, "structured").unwrap();
        let mut block = json!({"type":"tool_use","name":"StructuredOutput","id":"call","input":{}});
        open(&mut c, 0, block.clone());
        block["input"] = if n == 4 {
            json!({"count":true})
        } else {
            json!({"count":2})
        };
        let raw = block["input"].to_string();
        event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":raw}})).unwrap();
        finalize(&mut c, "structured", 0, block.clone());
        stop(&mut c, "tool_use");
        let ack = "Structured output provided successfully";
        let receipt = send(
            &mut c,
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","content":ack}]},"tool_use_result":if n==3 {"other"} else {ack}}),
        );
        if n == 3 {
            assert!(receipt.is_err());
            continue;
        }
        assert!(receipt.unwrap().is_none());
        let mut frame = result(if n == 1 { "{}" } else { &raw });
        frame["stop_reason"] = json!("tool_use");
        frame["structured_output"] = if n == 2 {
            json!({"count":3})
        } else {
            block["input"].take()
        };
        assert_eq!(send(&mut c, frame).is_ok(), n == 0);
        assert_eq!(c.structured.is_some(), n == 0);
    }
}

#[test]
fn claude_missing_timer_requires_matching_input_and_both_error_fields() {
    for changed in ["", "id", "result", "content", "flag", "metadata"] {
        let mut c = started();
        begin(&mut c, "tool").unwrap();
        let mut block = json!({"type":"tool_use","name":"CronDelete","id":"call","input":{}});
        open(&mut c, 0, block.clone());
        block["input"] = json!({"id":"aabbccdd"});
        event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":block["input"].to_string()}})).unwrap();
        finalize(&mut c, "tool", 0, block);
        stop(&mut c, "tool_use");
        let id = if changed == "id" {
            "1234aaaa"
        } else {
            "aabbccdd"
        };
        let error = format!("No scheduled job with id '{id}'");
        let mut frame = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","is_error":true,"tool_use_id":"call","content":format!("<tool_use_error>{error}</tool_use_error>")}]},"tool_use_result":format!("Error: {error}")});
        match changed {
            "content" => frame["message"]["content"][0]["content"] = json!("invalid"),
            "result" => frame["tool_use_result"] = Value::Null,
            "flag" => frame["message"]["content"][0]["is_error"] = json!(false),
            "metadata" => frame["tool_result_meta"] = json!([]),
            _ => {}
        }
        if changed.is_empty() {
            assert!(matches!(
                send(&mut c, frame),
                Ok(Some(ClaudeEvent::MissingReminder))
            ));
            begin(&mut c, "after").unwrap();
            start_text(&mut c, 0);
            text(&mut c, 0, "ok").unwrap();
            confirm_text(&mut c, "after", 0, "ok");
            stop(&mut c, "end_turn");
            send(&mut c, result("ok")).unwrap();
            assert!(c.completed());
        } else {
            assert!(send(&mut c, frame).is_err());
        }
    }
}

#[test]
fn claude_notebook_invalid_input_is_a_correlated_preapproval_refusal() {
    for changed in ["", "id", "result", "content", "flag", "metadata", "tool"] {
        let mut c = started();
        begin(&mut c, "tool").unwrap();
        let name = if changed == "tool" {
            "Write"
        } else {
            "NotebookEdit"
        };
        let mut block = json!({"type":"tool_use","name":name,"id":"call","input":{}});
        open(&mut c, 0, block.clone());
        block["input"] =
            json!({"notebook_path":"/repo/report.ipynb","cell_id":"a","edit_mode":"delete"});
        event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":block["input"].to_string()}})).unwrap();
        finalize(&mut c, "tool", 0, block);
        stop(&mut c, "tool_use");
        let mut refusal = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"<tool_use_error>InputValidationError: NotebookEdit failed due to the following issue:\nThe required parameter `new_source` is missing</tool_use_error>"}]},"tool_use_result":"InputValidationError: [\n  {\n    \"expected\": \"string\",\n    \"code\": \"invalid_type\",\n    \"path\": [\n      \"new_source\"\n    ],\n    \"message\": \"Invalid input: expected string, received undefined\"\n  }\n]","tool_result_meta":[{"id":"call","remedy":{"kind":"advice_to_claude"},"input_invalid":true}]});
        match changed {
            "id" => refusal["tool_result_meta"][0]["id"] = json!("another"),
            "result" => refusal["tool_use_result"] = Value::Null,
            "content" => refusal["message"]["content"][0]["content"] = json!("ok"),
            "flag" => refusal["message"]["content"][0]["is_error"] = json!(false),
            "metadata" => refusal["tool_result_meta"][0]["input_invalid"] = json!(false),
            _ => {}
        }
        if changed.is_empty() {
            assert!(matches!(
                send(&mut c, refusal.clone()),
                Ok(Some(ClaudeEvent::InvalidNotebookInput))
            ));
            assert!(send(&mut c, refusal).is_err());
        } else {
            assert!(send(&mut c, refusal).is_err());
        }
    }
}

#[test]
fn claude_monitor_invalid_input_is_a_correlated_preapproval_refusal() {
    for changed in ["", "id", "result", "content", "flag", "metadata", "tool"] {
        let mut c = started();
        begin(&mut c, "tool").unwrap();
        let name = if changed == "tool" {
            "Write"
        } else {
            "Monitor"
        };
        let mut block = json!({"type":"tool_use","name":name,"id":"call","input":{}});
        open(&mut c, 0, block.clone());
        block["input"] = json!({"command":"echo test","timeout_ms":5000});
        event(&mut c,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":block["input"].to_string()}})).unwrap();
        finalize(&mut c, "tool", 0, block);
        stop(&mut c, "tool_use");
        let mut refusal = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","is_error":true,"content":"<tool_use_error>InputValidationError: Monitor failed due to the following issue:\nThe required parameter `description` is missing</tool_use_error>"}]},"tool_use_result":"InputValidationError: [\n  {\n    \"expected\": \"string\",\n    \"code\": \"invalid_type\",\n    \"path\": [\n      \"description\"\n    ],\n    \"message\": \"Invalid input: expected string, received undefined\"\n  }\n]","tool_result_meta":[{"id":"call","remedy":{"kind":"advice_to_claude"},"input_invalid":true}]});
        match changed {
            "id" => refusal["tool_result_meta"][0]["id"] = json!("another"),
            "result" => refusal["tool_use_result"] = Value::Null,
            "content" => refusal["message"]["content"][0]["content"] = json!("ok"),
            "flag" => refusal["message"]["content"][0]["is_error"] = json!(false),
            "metadata" => refusal["tool_result_meta"][0]["input_invalid"] = json!(false),
            _ => {}
        }
        if changed.is_empty() {
            assert!(matches!(
                send(&mut c, refusal.clone()),
                Ok(Some(ClaudeEvent::InvalidMonitorInput))
            ));
            assert!(send(&mut c, refusal).is_err());
        } else {
            assert!(send(&mut c, refusal).is_err());
        }
    }
}
