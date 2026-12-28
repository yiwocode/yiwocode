//! Synthetic projections of Grok Build 1.0.116 streaming-json.
use super::*;
use serde_json::json;
const ID: &str = "12345678-1234-4123-8123-123456789abc";
const REQUEST: &str = "12345678-1234-4123-8123-123456789abd";

fn open() -> Grok {
    let mut g = Grok::new(NonZeroU64::MIN, "binding", "/work", ID).unwrap();
    assert!(g.args().ends_with(&["--session-id", ID]));
    assert!(!g.args().contains(&"secret"));
    assert_eq!(*g.prompt("secret").unwrap(), b"secret\n");
    assert!(g.prompt("duplicate").is_err());
    g
}
fn end(reason: &str) -> Value {
    json!({"type":"end","sessionId":ID,"cwd":"/work","requestId":REQUEST,"stopReason":reason})
}
fn send(g: &mut Grok, v: Value) -> Result<()> {
    g.feed(1, format!("{v}\n").as_bytes())
}
fn pending(g: &mut Grok) {
    send(g,json!({"type":"tool_call","toolCallId":"call","kind":"write","toolName":"write","status":"pending"})).unwrap();
    send(g,json!({"type":"tool_call_update","toolCallId":"call","status":null,"content":[{"type":"diff","path":"private"}]})).unwrap();
}
fn deny() -> Value {
    json!({"type":"tool_call_update","toolCallId":"call","status":"failed","rawOutput":null,"content":[{"type":"content","content":{"type":"text","text":"User cancelled the execution for tool `write`"}}]})
}
#[test]
fn delivery_requires_explicit_identity_and_clean_exit() {
    let mut g = open();
    for b in "{\"type\":\"text\",\"data\":\"一two\"}\n".as_bytes() {
        g.feed(1, &[*b]).unwrap();
    }
    send(&mut g, end("end_turn")).unwrap();
    let GrokOutcome::Completed { text, resume } = g.finish(true).unwrap() else {
        panic!("expected completion")
    };
    assert_eq!(text, "一two");
    let mut next = resume
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    assert!(next.args().ends_with(&["--resume", ID]));
    next.prompt("new").unwrap();
    assert!(next.feed(1, b"{}\n").is_err());
    assert!(next.finish(true).is_err());
}
#[test]
fn explicit_write_refusal_differs_from_exit_and_cancellation() {
    let mut g = open();
    pending(&mut g);
    send(&mut g, deny()).unwrap();
    send(&mut g, end("cancelled")).unwrap();
    assert!(matches!(g.finish(true).unwrap(), GrokOutcome::Denied));
    let mut g = open();
    send(&mut g, end("cancelled")).unwrap();
    assert!(matches!(g.finish(true).unwrap(), GrokOutcome::Cancelled));
    let mut g = open();
    pending(&mut g);
    let mut not_denied = deny();
    not_denied["content"][0]["content"]["text"] = json!("private");
    let err = send(&mut g, not_denied).unwrap_err();
    assert!(!format!("{err:?}").contains("private"));
    assert!(g.finish(true).is_err());
}
#[test]
fn terminal_failure_cannot_be_overwritten() {
    for field in ["sessionId", "cwd", "requestId", "stopReason", "error"] {
        let mut g = open();
        send(&mut g, json!({"type":"text","data":"ok"})).unwrap();
        let mut bad = end("end_turn");
        bad[field] = json!("invalid");
        assert!(send(&mut g, bad).is_err(), "{field}");
        assert!(send(&mut g, end("end_turn")).is_err());
        assert!(g.finish(true).is_err());
    }
    let mut g = open();
    pending(&mut g);
    let mut other = deny();
    other["toolCallId"] = json!("other");
    assert!(send(&mut g, other).is_err());
    assert!(g.finish(true).is_err());
}

#[test]
fn strict_framing_and_explicit_session_limits() {
    for data in [
        vec![0; MAX_LINE + 1],
        vec![255, 10],
        b"{\"type\":\"end\",\"\\u0074ype\":\"usage\"}\n".to_vec(),
    ] {
        let mut g = open();
        assert!(g.feed(1, &data).is_err());
        assert!(g.finish(true).is_err());
    }
    let mut g = open();
    assert!(send(&mut g, json!({"type":"text","data":"x".repeat(MAX_TEXT+1)})).is_err());
    let mut g = open();
    send(&mut g, json!({"type":"text","data":"ok"})).unwrap();
    send(&mut g, end("end_turn")).unwrap();
    assert!(g.feed(1, b"{").is_err());
    assert!(g.finish(true).is_err());
    let mut g = open();
    send(&mut g, json!({"type":"text","data":"ok"})).unwrap();
    send(&mut g, end("end_turn")).unwrap();
    let GrokOutcome::Completed { resume, .. } = g.finish(true).unwrap() else {
        panic!("expected confirmed turn")
    };
    assert!(
        resume
            .resume(NonZeroU64::new(2).unwrap(), "different", "/work")
            .is_err()
    );
}

#[test]
fn request_uuid_cannot_be_replayed_with_different_case() {
    for repeated in [REQUEST.to_owned(), REQUEST.to_ascii_uppercase()] {
        let mut g = open();
        send(&mut g, json!({"type":"text","data":"first"})).unwrap();
        send(&mut g, end("end_turn")).unwrap();
        let GrokOutcome::Completed { resume, .. } = g.finish(true).unwrap() else {
            panic!("expected completion")
        };
        let mut next = resume
            .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
            .unwrap();
        next.prompt("next").unwrap();
        let mut terminal = end("end_turn");
        terminal["requestId"] = json!(repeated);
        let response = json!({"type":"text","data":"second"});
        assert!(
            next.feed(2, format!("{response}\n{terminal}\n").as_bytes())
                .is_err()
        );
        assert!(next.finish(true).is_err());
    }
}

#[test]
fn large_then_small_records_obey_the_same_cumulative_budget() {
    let mut g = open();
    let usage = b"{\"type\":\"usage\"}\n";
    let mut large = vec![b' '; MAX_LINE - usage.len()];
    large.extend_from_slice(usage);
    g.feed(1, &large).unwrap();
    g.feed(1, &usage.repeat(4096)).unwrap();
    assert!(g.line.is_empty());
    assert_eq!(g.remaining, 1024 * 1024 - MAX_LINE - 4096 * usage.len());
    send(&mut g, json!({"type":"text","data":"ok"})).unwrap();
    send(&mut g, end("end_turn")).unwrap();
    assert!(matches!(g.finish(true), Ok(GrokOutcome::Completed { .. })));
}

#[test]
fn private_thoughts_are_validated_and_excluded_from_visible_text() {
    let mut g = open();
    send(&mut g, json!({"type":"thought","data":"private"})).unwrap();
    send(&mut g, json!({"type":"text","data":"public"})).unwrap();
    send(&mut g, end("end_turn")).unwrap();
    assert!(matches!(g.finish(true), Ok(GrokOutcome::Completed {text,..}) if text=="public"));
    assert!(send(&mut open(), json!({"type":"thought","data":{}})).is_err());
}

#[test]
fn manual_compaction_requires_live_offer_one_receipt_and_correlated_end() {
    let advertised = json!({"type":"available_commands","commands":["compact"]});
    let receipt = json!({"type":"auto_compact_completed"});
    let manual = || {
        let mut g = open();
        g.live_model = Some("example".into());
        g.compact = Some(false);
        g
    };
    let mut g = manual();
    send(&mut g, advertised.clone()).unwrap();
    send(&mut g, receipt.clone()).unwrap();
    send(&mut g, end("end_turn")).unwrap();
    assert!(matches!(g.finish(true), Ok(GrokOutcome::Completed { .. })));
    for frames in [
        vec![receipt.clone()],
        vec![advertised.clone(), end("end_turn")],
        vec![advertised.clone(), receipt.clone(), receipt.clone()],
        vec![
            advertised.clone(),
            receipt.clone(),
            json!({"type":"available_commands","commands":[]}),
            end("end_turn"),
        ],
        vec![advertised.clone(), receipt.clone(), end("cancelled")],
        vec![
            advertised.clone(),
            receipt.clone(),
            json!({"type":"text","data":"unexpected"}),
        ],
        vec![
            advertised,
            receipt.clone(),
            json!({"type":"end","sessionId":ID,"cwd":"/other","requestId":REQUEST,"stopReason":"end_turn"}),
        ],
    ] {
        let mut g = manual();
        assert!(frames.into_iter().any(|v| send(&mut g, v).is_err()));
    }
    assert!(send(&mut open(), receipt).is_err());
}
