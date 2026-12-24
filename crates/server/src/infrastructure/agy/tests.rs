//! Synthetic AGY stream-json projections. No account, model or process.
use super::*;
use serde_json::{Value, json};
const ID: &str = "12345678-1234-4123-8123-123456789abc";

fn local() -> Agy {
    Agy::local(NonZeroU64::MIN, "binding", "/work").unwrap()
}
fn init() -> Value {
    json!({"event":"init","conversation_id":ID,"init":{"cwd":"/work","tools":[],"permission_mode":"request-review"}})
}
fn step(index: u32, kind: &str, state: &str) -> Value {
    json!({"event":"step_update","step_update":{"conversation_id":ID,"step_index":index,"state":state,"step_type":kind}})
}
fn result(text: &str) -> Value {
    json!({"event":"result","result":{"conversation_id":ID,"status":"SUCCESS","response":text}})
}
fn lines(frames: &[Value]) -> Vec<u8> {
    frames
        .iter()
        .flat_map(|v| format!("{v}\n").into_bytes())
        .collect()
}
fn round(index: u32) -> Vec<u8> {
    let mut first = step(index + 1, "agent_response", "ACTIVE");
    first["step_update"]["text_delta"] = json!("一");
    let mut last = step(index + 1, "agent_response", "DONE");
    last["step_update"]["text_delta"] = json!("two");
    lines(&[
        step(index, "user_input", "DONE"),
        first,
        last,
        step(index + 2, "checkpoint", "DONE"),
        result("一two"),
    ])
}
fn twice() -> Agy {
    let mut a = local();
    assert!(!a.proven_reuse());
    assert!(
        !a.args()
            .iter()
            .any(|s| s.starts_with("--remote") || *s == "--continue")
    );
    for i in [0, 3] {
        let prompt = format!("synthetic\n{i}");
        let bytes = a.prompt(&prompt).unwrap();
        assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"event":"user","message":{"content":prompt}})
        );
        assert!(a.prompt("duplicate").is_err());
        if i == 0 {
            a.feed(1, &lines(&[init()])).unwrap();
        }
        let mut events = vec![];
        for chunk in round(i).chunks(3) {
            events.extend(a.feed(1, chunk).unwrap());
        }
        assert_eq!(
            events,
            vec![
                StreamEvent::TurnStarted,
                StreamEvent::MessageStarted,
                StreamEvent::Text("一".into()),
                StreamEvent::Text("two".into()),
                StreamEvent::MessageCompleted,
                StreamEvent::TurnCompleted
            ]
        );
        assert_eq!(a.proven_reuse(), i == 3);
    }
    a
}
#[test]
fn two_inputs_then_consume_only_confirmed_local_identity() {
    let token = twice().finish(true).unwrap();
    let mut resumed = token
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    assert!(resumed.args().ends_with(&["--conversation", ID]));
    assert!(!resumed.proven_reuse());
    resumed.feed(2, &lines(&[init()])).unwrap();
    resumed.prompt("next").unwrap();
    let events = resumed.feed(2, &round(6)).unwrap();
    assert_eq!(events.last(), Some(&StreamEvent::TurnCompleted));
    for (g, b, cwd) in [
        (1, "binding", "/work"),
        (2, "other", "/work"),
        (2, "binding", "/other"),
    ] {
        let token = twice().finish(true).unwrap();
        assert!(token.resume(NonZeroU64::new(g).unwrap(), b, cwd).is_err());
    }
}
#[test]
fn partial_result_malformed_tail_and_timeout_have_no_resume() {
    let mut a = twice();
    a.prompt("uncertain").unwrap();
    let bytes = round(6);
    let events = a.feed(1, &bytes[..bytes.len() - 1]).unwrap();
    assert!(!events.contains(&StreamEvent::TurnCompleted));
    assert!(!a.proven_reuse());
    assert!(a.finish(true).is_err());
    let mut a = twice();
    a.prompt("uncertain").unwrap();
    a.close();
    assert!(a.prompt("automatic retry").is_err());
    assert!(a.feed(1, &round(6)).is_err());
    assert!(a.finish(true).is_err());
    let mut a = twice();
    a.prompt("third").unwrap();
    let mut bytes = round(6);
    bytes.extend_from_slice(b"{\"event\":");
    assert!(a.feed(1, &bytes).is_err());
    assert!(!a.proven_reuse());
    assert!(a.finish(true).is_err());
    assert!(twice().finish(false).is_err());
}

#[test]
fn reject_cross_binding_invalid_mode_and_duplicate_round() {
    let mut a = twice();
    a.prompt("third").unwrap();
    assert!(a.feed(1, &round(3)).is_err());
    for field in ["cwd", "permission_mode"] {
        let mut a = local();
        let mut msg = init();
        msg["init"][field] = json!("mismatch");
        assert!(a.feed(1, &lines(&[msg])).is_err());
        assert!(a.prompt("test").is_err());
    }
    let mut a = twice()
        .finish(true)
        .unwrap()
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    let mut v = init();
    v["conversation_id"] = json!("92345678-1234-4123-8123-123456789abc");
    assert!(a.feed(2, &lines(&[v])).is_err());
}

#[test]
fn conflicting_or_unbound_terminal_never_allows_continuation() {
    for field in ["response", "conversation_id", "finished_reason", "error"] {
        let mut a = local();
        a.prompt("first").unwrap();
        let mut reply = step(2, "agent_response", "DONE");
        reply["step_update"]["text_delta"] = json!("ok");
        let mut end = result("ok");
        end["result"][field] = json!("cancelled");
        let records = lines(&[init(), step(1, "user_input", "DONE"), reply, end]);
        assert!(a.feed(1, &records).is_err(), "{field}");
        assert!(a.prompt("second").is_err());
        assert!(a.finish(true).is_err());
    }
}

#[test]
fn fail_on_malformed_json_unknown_tools_and_limits() {
    let mut a = local();
    assert!(a.prompt(&"x".repeat(MAX_TEXT + 1)).is_err());
    a.prompt("first").unwrap();
    let mut tool = step(2, "tool", "DONE");
    tool["step_update"]["tool_info"] = json!({"content":"private"});
    let err = a
        .feed(1, &lines(&[init(), step(1, "user_input", "DONE"), tool]))
        .unwrap_err();
    assert!(!format!("{err:?}").contains("private"));
    for bad in [
        vec![0; MAX_FRAME + 1],
        b"{\"event\":\"result\",\"\\u0065vent\":\"result\"}\n".to_vec(),
        vec![255, b'\n'],
    ] {
        let mut a = twice();
        a.prompt("new").unwrap();
        assert!(a.feed(1, &bad).is_err());
        assert!(a.finish(true).is_err());
    }
}

#[test]
fn resume_waits_for_matching_init_and_honors_generation() {
    let mut a = twice()
        .finish(true)
        .unwrap()
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    assert!(a.prompt("early").is_err());
    assert!(a.feed(1, &lines(&[init()])).is_err());
    assert!(a.prompt("late").is_err());
    let mut a = twice();
    a.prompt("third").unwrap();
    let failure = json!({"event":"result","result":{"status":"ERROR","conversation_id":ID,"error":"private","response":""}});
    assert_eq!(
        a.feed(1, &lines(&[failure])).unwrap(),
        [StreamEvent::TurnFailed]
    );
    assert!(a.prompt("again").is_err());
    assert!(a.finish(true).is_err());
}

#[test]
fn contradictory_envelope_and_payload_ids_seal_the_peer() {
    for kind in ["init", "step_update", "result"] {
        let mut a = local();
        let mut records = vec![init()];
        if kind != "init" {
            a.prompt("first").unwrap();
            records.push(step(0, "user_input", "DONE"));
            let mut reply = step(1, "agent_response", "DONE");
            reply["step_update"]["text_delta"] = json!("ok");
            records.push(reply);
            if kind == "result" {
                records.push(result("ok"))
            }
        }
        let frame = records.last_mut().unwrap();
        let other = json!("92345678-1234-4123-8123-123456789abc");
        if kind == "init" {
            frame["init"]["conversation_id"] = other
        } else {
            frame["conversation_id"] = other
        }
        assert!(a.feed(1, &lines(&records)).is_err(), "{kind}");
        assert!(!a.proven_reuse());
        assert!(a.prompt("second").is_err());
        assert!(a.finish(true).is_err());
    }
}

#[test]
fn mixed_size_records_keep_the_result_and_reject_a_bad_tail() {
    let mut a = local();
    let header = lines(&[init()]);
    let padding = vec![b' '; MAX_FRAME - header.len()];
    assert!(a.feed(1, &padding).unwrap().is_empty());
    assert!(a.feed(1, &header).unwrap().is_empty());
    let _ = a.prompt("synthetic").unwrap();
    let events = a.feed(1, &round(0)).unwrap();
    assert!(matches!(events.last(), Some(StreamEvent::TurnCompleted)));
    let _ = a.prompt("next").unwrap();
    let mut invalid = round(3);
    invalid.extend_from_slice(b"{\n");
    assert!(a.feed(1, &invalid).is_err());
    assert!(a.line.is_empty());
    assert!(a.finish(true).is_err());
}

fn interrupted() -> Value {
    json!({"event":"result","result":{"conversation_id":ID,"status":"ERROR",
        "finished_reason":"interrupted","error":"interrupted","response":"partial"}})
}

fn active() -> Agy {
    let mut a = local();
    a.prompt("first").unwrap();
    let mut partial = step(1, "agent_response", "ACTIVE");
    partial["step_update"]["text_delta"] = json!("partial");
    a.feed(1, &lines(&[init(), step(0, "user_input", "DONE"), partial]))
        .unwrap();
    a
}

#[test]
fn interrupt_needs_bound_receipt_then_explicit_recovery() {
    for code in [0, 1, 130] {
        let mut a = active();
        assert!(a.request_interrupt(2).is_err());
        a.request_interrupt(1).unwrap();
        assert!(a.request_interrupt(1).is_err());
        assert!(a.prompt("duplicate").is_err());
        let frame = lines(&[interrupted()]);
        let (head, tail) = frame.split_at(frame.len() - 1);
        assert!(a.feed(1, head).unwrap().is_empty());
        assert_eq!(a.feed(1, tail).unwrap(), [StreamEvent::TurnInterrupted]);
        assert_eq!(a.confirmed_step(), Some(0));
        assert!(a.step_reading().is_none());
        assert!(!a.proven_reuse());
        assert!(a.prompt("duplicate").is_err());
        let token = a.finish_interrupted(code);
        if code != 1 {
            assert!(token.is_err());
            continue;
        }
        let mut b = token
            .unwrap()
            .resume(2.try_into().unwrap(), "binding", "/work")
            .unwrap();
        assert!(b.args().ends_with(&["--conversation", ID]));
        assert!(b.prompt("early").is_err());
        b.feed(2, &lines(&[init()])).unwrap();
        assert_eq!(b.confirmed_step(), Some(0));
        b.prompt("new").unwrap();
        assert!(b.feed(2, &round(1)).is_err());
    }
}

#[test]
fn interrupt_does_not_turn_unrelated_failures_or_exit_into_confirmation() {
    let mut a = active();
    assert_eq!(
        a.feed(1, &lines(&[interrupted()])).unwrap(),
        [StreamEvent::TurnFailed]
    );
    assert!(a.finish_interrupted(1).is_err());
    for field in [
        "error",
        "finished_reason",
        "response",
        "conversation_id",
        "status",
    ] {
        let mut row = interrupted();
        row["result"][field] = json!("other");
        let mut a = active();
        a.request_interrupt(1).unwrap();
        assert!(
            !a.feed(1, &lines(&[row]))
                .unwrap_or_default()
                .contains(&StreamEvent::TurnInterrupted)
        );
        assert!(a.finish_interrupted(1).is_err());
    }
    for bytes in [
        vec![],
        b"{".to_vec(),
        lines(&[interrupted(), interrupted()]),
    ] {
        let mut a = active();
        a.request_interrupt(1).unwrap();
        assert!(a.feed(1, &bytes).unwrap_or_default().is_empty());
        assert!(a.finish_interrupted(1).is_err());
    }
}

#[test]
fn interrupt_can_lose_the_race_to_success() {
    let mut a = active();
    a.request_interrupt(1).unwrap();
    let events = a
        .feed(
            1,
            &lines(&[step(1, "agent_response", "DONE"), result("partial")]),
        )
        .unwrap();
    assert_eq!(
        events,
        [StreamEvent::MessageCompleted, StreamEvent::TurnCompleted]
    );
    assert!(a.request_interrupt(1).is_err());
    assert!(a.prompt("again").is_err());
    assert!(a.finish_interrupted(1).is_err());
}

#[test]
fn resumed_system_notice_is_not_exposed_as_a_reply() {
    let mut instance = local();
    instance.feed(1, &lines(&[init()])).unwrap();
    let _wire = instance.prompt("next").unwrap();
    instance
        .feed(1, &lines(&[step(0, "user_input", "DONE")]))
        .unwrap();
    assert!(
        instance
            .feed(1, &lines(&[step(1, "system_message", "DONE")]))
            .unwrap()
            .is_empty()
    );
    let mut wrong = step(2, "system_message", "DONE");
    wrong["step_update"]["text_delta"] = json!("private");
    assert!(instance.feed(1, &lines(&[wrong])).is_err());
}
