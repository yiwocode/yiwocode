//! AGY 1.5.30 synthetic NDJSON, scoped to a local binding.
use super::*;
use crate::{Agy, AgyError};

const ID: &str = "12345678-1234-4123-8123-123456789abc";
fn init(tools: Value) -> String {
    let frame = json!({"event":"init","conversation_id":ID,"init":{"cwd":"/work","permission_mode":"request-review","tools":tools}});
    format!("{frame}\n")
}

fn round(index: u64) -> [String; 3] {
    let input = json!({"event":"step_update","step_update":{"conversation_id":ID,"step_index":index,"step_type":"user_input","state":"DONE"}});
    let reply = json!({"event":"step_update","step_update":{"conversation_id":ID,"step_index":index+1,"step_type":"agent_response","state":"DONE","text_delta":"ok"}});
    let result = json!({"event":"result","result":{"conversation_id":ID,"status":"SUCCESS","response":"ok"}});
    [input, reply, result].map(|frame| format!("{frame}\n"))
}

fn check(case: &str, a: &Agy, events: &[StreamEvent]) {
    compare(case, a.capabilities(), events, a.step_reading().as_slice());
}

fn local(tools: Value) -> Agy {
    let mut a = Agy::local(7.try_into().unwrap(), "binding", "/work").unwrap();
    a.feed(7, init(tools).as_bytes()).unwrap();
    a
}

#[test]
fn agy_mapping_two_inputs_and_explicit_resume() {
    let mut a = local(json!(["Write"]));
    let mut events = vec![];
    for index in [0, 2] {
        a.prompt("synthetic").unwrap();
        assert!(a.prompt("duplicate").is_err());
        events.extend(a.feed(7, round(index).concat().as_bytes()).unwrap());
        assert_eq!(a.proven_reuse(), index == 2);
    }
    check("agy-1.5.30-full", &a, &events);
    let token = a.finish(true).unwrap();
    let mut resumed = token
        .resume(8.try_into().unwrap(), "binding", "/work")
        .unwrap();
    assert!(resumed.args().ends_with(&["--conversation", ID]));
    check("agy-1.5.30-unverified", &resumed, &[]);
    assert!(resumed.prompt("early").is_err());
    resumed.feed(8, init(json!([])).as_bytes()).unwrap();
    check("agy-1.5.30-resumed", &resumed, &[]);
    assert!(!resumed.proven_reuse());
    resumed.prompt("next").unwrap();
    let more = resumed.feed(8, round(4).concat().as_bytes()).unwrap();
    check("agy-1.5.30-continued", &resumed, &more);
    assert!(!resumed.proven_reuse());
}

#[test]
fn agy_mapping_cancellation_and_truncated_second_response() {
    for cancel in [true, false] {
        let mut a = local(json!([]));
        check("agy-1.5.30-reduced", &a, &[]);
        a.prompt("first").unwrap();
        let mut events = a.feed(7, round(0).concat().as_bytes()).unwrap();
        a.prompt("second").unwrap();
        let [input, reply, result] = round(2);
        events.extend(a.feed(7, input.as_bytes()).unwrap());
        assert!(a.feed(7, reply.trim_end().as_bytes()).unwrap().is_empty());
        assert_eq!(a.confirmed_step(), Some(2));
        check("agy-1.5.30-partial", &a, &events);
        if cancel {
            a.close();
            assert!(a.feed(7, format!("\n{result}").as_bytes()).is_err());
            check("agy-1.5.30-closed", &a, &events);
            assert!(a.prompt("retry").is_err());
        }
        assert!(matches!(a.finish(true), Err(AgyError::Uncertain)));
    }
}

#[test]
fn agy_mapping_does_not_commit_a_rejected_batch() {
    let mut a = local(json!([]));
    a.prompt("first").unwrap();
    a.feed(7, round(0).concat().as_bytes()).unwrap();
    assert_eq!(a.confirmed_step(), Some(1));
    a.prompt("second").unwrap();
    let mut batch = round(2).concat();
    batch.push_str("{}\n");
    assert!(a.feed(7, batch.as_bytes()).is_err());
    assert_eq!(a.confirmed_step(), Some(1));
    assert!(a.step_reading().is_none() && !a.proven_reuse());
    assert!(matches!(a.finish(true), Err(AgyError::Uncertain)));
}
