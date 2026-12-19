use super::*;
use crate::StreamEvent::*;

fn rpc() -> Rpi {
    Rpi::new(7.try_into().unwrap(), "node", "model-a").unwrap()
}

fn command(bytes: Zeroizing<Vec<u8>>) -> Value {
    assert!(bytes.ends_with(b"\n"));
    serde_json::from_slice(&bytes).unwrap()
}

fn frame(v: Value) -> Vec<u8> {
    format!("{v}\n").into_bytes()
}

fn reply(req: &Value, data: Value) -> Value {
    json!({"type":"response","id":req["id"],"command":req["type"],"success":true,"data":data})
}

fn state() -> Value {
    json!({"model":{"provider":"node","id":"model-a"},"sessionId":"native-a","isStreaming":false,"pendingMessageCount":0,"isCompacting":false})
}

fn ready() -> Rpi {
    let mut r = rpc();
    assert!(r.prompt("blocked").is_err());
    let req = command(r.probe().unwrap());
    assert_eq!(req["type"], "get_state");
    assert!(r.feed(7, &frame(reply(&req, state()))).unwrap().is_empty());
    assert!(r.ready());
    r
}

fn begin(r: &mut Rpi) {
    let req = command(r.prompt("synthetic").unwrap());
    assert_eq!(req["type"], "prompt");
    assert!(r.prompt("duplicate").is_err());
    let mut wire = frame(reply(&req, json!({"disposition":"started"})));
    for value in [
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"system","content":"private"}}),
        json!({"type":"message_end","message":{"role":"system","content":"private"}}),
        json!({"type":"message_start","message":{"role":"assistant","provider":"node","model":"model-a"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"hidden"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"é"}}),
    ] {
        wire.extend(frame(value));
    }
    let observations: Vec<_> = wire
        .chunks(1)
        .flat_map(|byte| r.feed(7, byte).unwrap())
        .collect();
    assert_eq!(
        observations,
        vec![TurnStarted, MessageStarted, Text("é".into())]
    );
}

fn end(aborted: bool, text: &str) -> Vec<u8> {
    let msg = json!({"role":"assistant","model":"model-a","provider":"node","content":[{"type":"text","text":text}],
        "stopReason":if aborted {"aborted"}else{"stop"}});
    [
        json!({"type":"message_end","message":msg}),
        json!({"type":"turn_end","message":msg,"toolResults":[]}),
        json!({"type":"agent_end","willRetry":false,"messages":[msg]}),
        json!({"type":"agent_settled","aborted":aborted}),
    ]
    .into_iter()
    .flat_map(frame)
    .collect()
}

#[test]
fn rpi_prompt_interrupt_history() {
    for early in [false, true] {
        let mut r = ready();
        begin(&mut r);
        assert_eq!(
            r.feed(7, &end(false, "é")).unwrap(),
            vec![MessageCompleted, TurnCompleted]
        );
        assert!(!r.ready());
        let probe = command(r.probe().unwrap());
        r.feed(7, &frame(reply(&probe, state()))).unwrap();
        begin(&mut r);
        let abort = command(r.interrupt().unwrap());
        assert_eq!(abort["type"], "abort");
        assert!(r.interrupt().is_err());
        let ack = frame(reply(&abort, Value::Null));
        if early {
            assert!(r.feed(7, &ack).unwrap().is_empty());
        }
        let mut result = r.feed(7, &end(true, "é")).unwrap();
        if !early {
            assert!(!result.contains(&TurnInterrupted));
            result.extend(r.feed(7, &ack).unwrap());
        }
        assert_eq!(result, vec![TurnInterrupted]);
        let probe = command(r.probe().unwrap());
        r.feed(7, &frame(reply(&probe, state()))).unwrap();
        assert_eq!(r.native_id(), Some("native-a"));
        let history = command(r.history().unwrap());
        assert_eq!(history["type"], "get_messages");
        assert!(
            r.feed(
                7,
                &frame(reply(
                    &history,
                    json!({"messages":[{"role":"system","content":"private"}]})
                ))
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(r.history_count(), Some(1));
        assert!(r.ready());
    }
}

#[test]
fn rpi_identity_model_and_exit() {
    for bad in [
        json!(null),
        json!({"provider":"other","id":"model-a"}),
        json!({"provider":"node","id":"fallback"}),
    ] {
        let mut r = rpc();
        let req = command(r.probe().unwrap());
        let mut data = state();
        data["model"] = bad;
        assert!(matches!(
            r.feed(7, &frame(reply(&req, data))),
            Err(RpiError::Model)
        ));
        assert!(r.prompt("blocked").is_err());
    }
    let mut r = ready();
    begin(&mut r);
    assert!(matches!(r.exited(false), RpiError::Unknown));
    assert!(r.probe().is_err() && r.prompt("duplicate").is_err());
    let mut r = rpc();
    assert!(matches!(r.exited(true), RpiError::Model));
    let mut r = ready();
    begin(&mut r);
    r.feed(7, &end(false, "é")).unwrap();
    let req = command(r.probe().unwrap());
    let mut data = state();
    data["sessionId"] = json!("different");
    assert!(r.feed(7, &frame(reply(&req, data))).is_err());
    assert_eq!(r.native_id(), Some("native-a"));
    assert!(r.prompt("blocked").is_err());
}

#[test]
fn rpi_rejects_malformed_and_ambiguous_results() {
    for invalid in [
        b"{\n".to_vec(),
        vec![b'x'; MAX_FRAME + 1],
        end(false, "different"),
        frame(json!({"type":"extension_ui_request"})),
        frame(json!({"type":"agent_settled","aborted":false})),
    ] {
        let mut r = ready();
        begin(&mut r);
        assert!(r.feed(7, &invalid).is_err());
        assert!(r.prompt("blocked").is_err() && r.probe().is_err());
        assert!(matches!(r.exited(false), RpiError::Unknown));
    }
    let mut r = rpc();
    let req = command(r.probe().unwrap());
    assert!(r.feed(6, &frame(reply(&req, state()))).is_err());
    assert!(!r.ready());
    let mut r = rpc();
    let req = command(r.probe().unwrap());
    let mut answer = reply(&req, state());
    answer["id"] = json!("old");
    assert!(r.feed(7, &frame(answer)).is_err());
    assert!(!r.ready());
}

#[test]
fn rpi_resume_failures_and_eof_after_submission() {
    let mut r = rpc().resume("another").unwrap();
    let req = command(r.probe().unwrap());
    assert!(r.feed(7, &frame(reply(&req, state()))).is_err());
    assert!(!r.ready());
    let mut r = rpc().resume("native-a").unwrap();
    let req = command(r.probe().unwrap());
    r.feed(7, &frame(reply(&req, state()))).unwrap();
    let req = command(r.prompt("synthetic").unwrap());
    let denied = json!({"type":"response","command":"prompt","id":req["id"],"success":false,"error":"private"});
    let e = r.feed(7, &frame(denied)).unwrap_err();
    assert!(!format!("{e:?}").contains("private"));
    assert!(r.outstanding());
    assert!(matches!(r.exited(false), RpiError::Unknown));
    let mut r = ready();
    begin(&mut r);
    let mut tail = end(false, "é");
    tail.pop();
    let observations = r.feed(7, &tail).unwrap();
    assert!(!observations.contains(&TurnCompleted));
    assert!(matches!(r.exited(false), RpiError::Unknown));
    assert!(r.prompt("retry").is_err());
}

#[test]
fn rpi_missing_model_before_resume_handshake() {
    let mut r = rpc().resume("native-a").unwrap();
    let _ = r.probe().unwrap();
    assert!(matches!(r.exited(true), RpiError::Model));
    let mut r = ready();
    begin(&mut r);
    assert!(matches!(r.exited(true), RpiError::Unknown));
}

#[test]
fn rpi_update_cannot_change_message_identity() {
    for snapshot in [
        json!({"role":"system"}),
        json!({"provider":"other"}),
        json!({"model":"other"}),
        Value::Null,
    ] {
        let mut r = ready();
        begin(&mut r);
        let wire = frame(
            json!({"type":"message_update","message":snapshot,"assistantMessageEvent":{"type":"text_delta","delta":"hidden"}}),
        );
        assert!(matches!(r.feed(7, &wire), Err(RpiError::Protocol)));
        assert_eq!(r.text.as_str(), "é");
        assert!(r.outstanding());
        assert!(r.prompt("blocked").is_err());
    }
}
