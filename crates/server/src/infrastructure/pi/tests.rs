//! Redacted Pi 1.10.0 line records, never an external model call.
use super::*;
use serde_json::{Value, json};

fn start() -> Pi {
    let mut pi = Pi::new(NonZeroU64::new(7).unwrap());
    let line = pi.prompt("synthetic", Route::Direct).unwrap();
    assert!(line.ends_with(b"\n"));
    let cmd: Value = serde_json::from_slice(&line).unwrap();
    assert_eq!(cmd["id"], "7-1");
    assert_eq!(cmd["type"], "prompt");
    assert!(pi.prompt("duplicate", Route::Direct).is_err());
    pi
}

fn send(pi: &mut Pi, data: Value) -> Result<Vec<PiEvent>> {
    pi.feed(7, format!("{data}\n").as_bytes())
}

fn accepted(pi: &mut Pi, disposition: &str) -> Vec<PiEvent> {
    send(pi,json!({"id":"7-1","type":"response","command":"prompt","success":true,"data":{"disposition":disposition}})).unwrap()
}

fn dialog(pi: &mut Pi) -> PiDialog {
    let mut events=send(pi,json!({"type":"extension_ui_request","id":"native-private","method":"select","title":"Choose","options":["A","B"]})).unwrap();
    let PiEvent::Dialog(dialog) = events.pop().unwrap() else {
        panic!("missing dialog")
    };
    dialog
}

#[test]
fn pi_ack_extension_and_settlement_are_independent() {
    let mut pi = start();
    assert!(matches!(
        accepted(&mut pi, "started").as_slice(),
        [PiEvent::Accepted(Disposition::Started)]
    ));
    assert!(
        send(&mut pi, json!({"type":"agent_start"}))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        send(&mut pi, json!({"type":"turn_start"}))
            .unwrap()
            .as_slice(),
        [PiEvent::Stream(StreamEvent::TurnStarted)]
    ));
    let question = dialog(&mut pi);
    assert!(pi.answer(&question, Reply::Text("C")).is_err());
    let output = pi.answer(&question, Reply::Text("B")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&output).unwrap(),
        json!({"type":"extension_ui_response","id":"native-private","value":"B"})
    );
    assert!(pi.answer(&question, Reply::Text("B")).is_err());
    let msg = json!({"role":"assistant","provider":"peer","model":"sample","stopReason":"stop","content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"é"}]});
    let mut records = String::new();
    for v in [
        json!({"type":"message_start","message":{"role":"assistant","provider":"peer","model":"sample"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"é"}}),
        json!({"type":"message_end","message":msg}),
        json!({"type":"turn_end","message":msg,"toolResults":[]}),
        json!({"type":"agent_end","willRetry":false,"messages":[msg]}),
    ] {
        records.push_str(&format!("{v}\r\n"));
    }
    let mut stream = Vec::new();
    for byte in records.bytes() {
        for event in pi.feed(7, &[byte]).unwrap() {
            let PiEvent::Stream(value) = event else {
                panic!("unexpected interaction")
            };
            stream.push(value);
        }
    }
    assert_eq!(
        stream,
        vec![
            StreamEvent::MessageStarted,
            StreamEvent::Text("é".into()),
            StreamEvent::MessageCompleted
        ]
    );
    let end = json!({"type":"agent_settled","aborted":false});
    assert!(matches!(
        send(&mut pi, end.clone()).unwrap().as_slice(),
        [PiEvent::Stream(StreamEvent::TurnCompleted)]
    ));
    assert!(send(&mut pi, end).is_err());
}

#[test]
fn pi_queue_receipt_does_not_complete_or_resubmit() {
    let mut pi = Pi::new(NonZeroU64::new(7).unwrap());
    assert!(matches!(
        pi.prompt("one", Route::FollowUp),
        Err(PiError::Unsupported)
    ));
    pi.prompt("one", Route::Direct).unwrap();
    assert!(matches!(
        accepted(&mut pi, "queued").as_slice(),
        [PiEvent::Accepted(Disposition::Queued)]
    ));
    assert!(pi.prompt("duplicate", Route::Direct).is_err());
    assert!(send(&mut pi, json!({"type":"agent_settled","aborted":false})).is_err());
    let mut pi = start();
    assert!(matches!(
        accepted(&mut pi, "handled").as_slice(),
        [PiEvent::Accepted(Disposition::Handled)]
    ));
    assert!(pi.prompt("duplicate", Route::Direct).is_err());
}

#[test]
fn pi_inquiry_is_one_shot_and_belongs_to_its_process() {
    let mut first = start();
    let mut second = start();
    let owned = dialog(&mut first);
    let other = dialog(&mut second);
    assert!(first.answer(&other, Reply::Text("A")).is_err());
    assert!(first.answer(&owned, Reply::Confirm(true)).is_err());
    let cancel = first.answer(&owned, Reply::Cancel).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&cancel).unwrap()["cancelled"],
        true
    );
    assert!(first.answer(&owned, Reply::Text("A")).is_err());
    assert!(send(&mut first,json!({"type":"extension_ui_request","id":"native-private","method":"input","title":"Repeat"})).is_err());
    let abort = second.abort().unwrap();
    let frames = serde_json::Deserializer::from_slice(&abort)
        .into_iter::<Value>()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["cancelled"], true);
    assert_eq!(frames[1]["type"], "abort");
    assert!(second.answer(&other, Reply::Text("A")).is_err());
    assert!(
        send(
            &mut second,
            json!({"type":"response","command":"abort","id":"7-2","success":true})
        )
        .unwrap()
        .is_empty()
    );
    assert!(send(&mut second,json!({"type":"response","command":"prompt","id":"7-1","success":true,"data":{"disposition":"started"}})).is_err());
}

#[test]
fn pi_invalid_records_seal_the_pending_request() {
    for bad in [
        json!({"type":"extension_ui_request","id":"other","method":"unknown"}),
        json!({"type":"response","id":"wrong","command":"prompt","success":true}),
        json!({"type":"agent_settled","aborted":false}),
    ] {
        let mut pi = start();
        let old = dialog(&mut pi);
        assert!(send(&mut pi, bad).is_err());
        assert!(pi.answer(&old, Reply::Text("B")).is_err());
    }
    let mut pi = start();
    assert!(pi.feed(8, b"{}\n").is_err());
    let mut pi = start();
    assert!(pi.feed(7, &vec![b' '; MAX_FRAME + 1]).is_err());
    let mut pi = start();
    assert!(
        pi.feed(7, b"{\"type\":\"response\",\"type\":\"agent_start\"}\n")
            .is_err()
    );
}

#[test]
fn pi_stop_needs_exact_settlement_and_abort_reply() {
    for early in [false, true] {
        let mut pi = start();
        accepted(&mut pi, "started");
        for v in [
            json!({"type":"agent_start"}),
            json!({"type":"turn_start"}),
            json!({"type":"message_start","message":{"role":"assistant","provider":"p","model":"m"}}),
        ] {
            send(&mut pi, v).unwrap();
        }
        pi.abort().unwrap();
        let ack = json!({"type":"response","id":"7-2","command":"abort","success":true});
        if early {
            assert!(send(&mut pi, ack.clone()).unwrap().is_empty())
        }
        let msg = json!({"role":"assistant","provider":"p","model":"m","stopReason":"aborted","content":[]});
        for v in [
            json!({"type":"message_end","message":msg}),
            json!({"type":"turn_end","message":msg,"toolResults":[]}),
            json!({"type":"agent_end","willRetry":false,"messages":[msg]}),
        ] {
            assert!(
                !send(&mut pi, v)
                    .unwrap()
                    .iter()
                    .any(|e| matches!(e, PiEvent::Stream(StreamEvent::TurnInterrupted)))
            );
        }
        let mut events = send(&mut pi, json!({"type":"agent_settled","aborted":true})).unwrap();
        if !early {
            assert!(events.is_empty());
            events = send(&mut pi, ack).unwrap()
        }
        assert!(matches!(
            events.as_slice(),
            [PiEvent::Stream(StreamEvent::TurnInterrupted)]
        ));
    }
}

#[test]
fn pi_deadline_notification_and_unknown_method() {
    let mut pi = start();
    assert!(send(&mut pi,json!({"type":"extension_ui_request","id":"notice","method":"notify","message":"private"})).unwrap().is_empty());
    let q = dialog(&mut pi);
    assert!(pi.answer_at(&q, Reply::Text("A"), q.deadline()).is_err());
    assert!(pi.answer(&q, Reply::Text("A")).is_err());
    let mut pi = start();
    assert!(matches!(
        send(
            &mut pi,
            json!({"type":"extension_ui_request","id":"new","method":"custom"})
        ),
        Err(PiError::Unsupported)
    ));
    let mut pi = start();
    let error=pi.feed(7,b"{\"type\":\"response\",\"id\":\"7-1\",\"command\":\"prompt\",\"success\":true,\"data\":{\"disposition\":\"started\"}}\n{\"type\":\"secret\",\"type\":\"agent_start\"}\n");
    assert!(matches!(error, Err(PiError::Json(_))));
    assert!(pi.feed(7, b"{\"type\":\"agent_start\"}\n").is_err());
}

#[test]
fn pi_queue_update_in_same_read_has_no_second_effect() {
    let mut pi = Pi::new(NonZeroU64::new(7).unwrap());
    pi.prompt("one", Route::Direct).unwrap();
    let batch=b"{\"type\":\"response\",\"id\":\"7-1\",\"command\":\"prompt\",\"success\":true,\"data\":{\"disposition\":\"queued\"}}\n{\"type\":\"queue_update\",\"steering\":[\"private\"],\"followUp\":[]}\n";
    assert!(matches!(
        pi.feed(7, batch).unwrap().as_slice(),
        [PiEvent::Accepted(Disposition::Queued)]
    ));
    assert!(pi.abort().is_err());
    assert!(pi.prompt("again", Route::Direct).is_err());
}

#[test]
fn pi_abort_never_answers_an_expired_dialog() {
    let mut pi = start();
    let q = dialog(&mut pi);
    assert!(pi.abort_at(q.deadline()).is_err());
    assert!(pi.answer(&q, Reply::Cancel).is_err());
}

#[test]
fn pi_unanswered_preflight_dialog_cannot_survive_acceptance() {
    let mut pi = start();
    let q = dialog(&mut pi);
    let _ = send(
        &mut pi,
        json!({"type":"response","id":"7-1","command":"prompt","success":true,"data":{"disposition":"started"}}),
    );
    assert!(pi.answer(&q, Reply::Text("B")).is_err());
    assert!(pi.abort().is_err());
}

#[test]
fn pi_ambiguous_ack_is_never_a_definite_rejection() {
    let mut pi = start();
    let mut ack = json!({"id":"7-1","type":"response","command":"prompt","success":false,"error":"private-rejection"});
    let rejected = send(&mut pi, ack.clone()).unwrap();
    assert!(matches!(rejected.as_slice(), [PiEvent::Rejected]));
    ack["data"] = json!({"disposition":"queued"});
    for invalid in [
        ack.clone(),
        json!({"id":"7-1","type":"response","command":"prompt","success":false}),
        json!({"id":"7-1","type":"response","command":"prompt","success":false,"error":false}),
        json!({"id":"7-1","type":"response","command":"prompt","success":true,"error":"private-rejection","data":{"disposition":"started"}}),
    ] {
        let mut pi = start();
        let Err(error) = send(&mut pi, invalid) else {
            panic!("ambiguous receipt accepted")
        };
        assert!(!format!("{error:?} {error}").contains("private-rejection"));
        assert!(pi.prompt("again", Route::Direct).is_err());
    }
    let mut pi = start();
    pi.abort().unwrap();
    assert!(send(&mut pi,json!({"id":"7-2","type":"response","command":"abort","success":true,"error":"private-rejection"})).is_err());
}

#[test]
fn mixed_size_records_keep_the_ack_and_reject_a_bad_tail() {
    let mut pi = start();
    let queue = b"{\"type\":\"queue_update\",\"steering\":[\"private\"],\"followUp\":[]}\n";
    let padding = vec![b' '; MAX_FRAME - queue.len()];
    assert!(pi.feed(7, &padding).unwrap().is_empty());
    assert!(pi.feed(7, &queue.repeat(32)).unwrap().is_empty());
    assert!(matches!(
        accepted(&mut pi, "started").as_slice(),
        [PiEvent::Accepted(Disposition::Started)]
    ));
    assert!(pi.feed(7, b"{\"type\":\"agent_start\"}\n{\n").is_err());
    assert!(pi.line.is_empty());
    assert!(pi.feed(7, queue).is_err());
}

#[test]
fn pi_status_widget_replacements_and_late_clear() {
    use crate::display::{Content, Kind};
    let mut pi = start();
    let records = include_bytes!("extensions.jsonl");
    let mut lines = records.split_inclusive(|b| *b == b'\n');
    let first = lines.next().unwrap();
    for part in first.chunks(3) {
        assert!(pi.feed(7, part).unwrap().is_empty());
    }
    let key = pi.extensions().unwrap().items[0].key.clone();
    assert!(key.starts_with("ext.pi.status.") && !key.contains("private-key"));
    let widget = lines.next().unwrap();
    assert!(pi.feed(7, widget).unwrap().is_empty());
    let v = pi.extensions().unwrap();
    assert_eq!((v.serial, v.generation, v.items.len()), (2, 7, 2));
    let second = v.items[1].key.clone();
    assert!(second.starts_with("ext.pi.widget."));
    assert!(
        v.items[1].content
            == Content::Text {
                kind: Kind::Widget,
                text: "First\nSecond".into()
            }
    );
    for line in lines.by_ref().take(2) {
        assert!(pi.feed(7, line).unwrap().is_empty());
    }
    let v = pi.extensions().unwrap();
    assert_eq!(v.items.len(), 2);
    assert!(v.items.iter().any(|i| i.key == key
        && i.content
            == Content::Text {
                kind: Kind::Status,
                text: "ready".into()
            }));
    assert!(v.items.iter().any(|i| i.key == second
        && i.content
            == Content::Text {
                kind: Kind::Widget,
                text: "Approval requested".into()
            }));
    assert!(pi.feed(7, lines.next().unwrap()).unwrap().is_empty());
    let v = pi.extensions().unwrap();
    assert_eq!(v.items.len(), 1);
    assert_eq!(v.items[0].key, second);
    assert!(pi.feed(7, lines.next().unwrap()).unwrap().is_empty());
    assert!(pi.feed(7, first).unwrap().is_empty());
    assert!(pi.feed(7, widget).unwrap().is_empty());
    let v = pi.extensions().unwrap();
    assert!(v.items.is_empty());
    assert_eq!(v.serial, 6);
    assert!(pi.pending.is_none());
    assert_eq!(
        pi.abort().unwrap().iter().filter(|b| **b == b'\n').count(),
        1
    );
    assert!(pi.extensions().is_none());
}

#[test]
fn pi_extension_support_and_dialog_isolation() {
    use crate::display::Kind;
    assert!(Pi::extension_kind("setStatus").unwrap() == Kind::Status);
    assert!(Pi::extension_kind("setWidget").unwrap() == Kind::Widget);
    for method in ["setFooter", "custom"] {
        assert!(matches!(
            Pi::extension_kind(method),
            Err(PiError::Unsupported)
        ));
        let mut pi = start();
        assert!(matches!(
            send(
                &mut pi,
                json!({"type":"extension_ui_request","method":method,"id":"synthetic"})
            ),
            Err(PiError::Unsupported)
        ));
        assert!(pi.extensions().is_none());
    }
    let mut pi = start();
    let q = dialog(&mut pi);
    let frame = json!({"type":"extension_ui_request","method":"setWidget","widgetKey":"note","widgetLines":["confirm","allow"],"id":"fake"});
    assert!(send(&mut pi, frame).unwrap().is_empty());
    assert_eq!(pi.extensions().unwrap().items.len(), 1);
    let bytes = pi.answer(&q, Reply::Text("A")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["id"],
        "native-private"
    );
    assert!(pi.answer(&q, Reply::Text("A")).is_err());
    pi.close();
    assert!(pi.extensions().is_none());
}

#[test]
fn pi_extension_unsafe_replacement_clears_and_failed_batches_close() {
    let mut pi = start();
    let status = |id: &str, text: &str| json!({"type":"extension_ui_request","method":"setStatus","id":id,"statusKey":"s","statusText":text});
    for (id, text) in [
        ("1", "Bearer marker"),
        ("2", "bad\u{1b}"),
        ("3", &"x".repeat(4097)),
    ] {
        send(&mut pi, status(&format!("ok-{id}"), "working")).unwrap();
        assert_eq!(pi.extensions().unwrap().items.len(), 1);
        assert!(send(&mut pi, status(id, text)).unwrap().is_empty());
        assert!(pi.extensions().unwrap().items.is_empty());
    }
    let data = format!(
        "{}\n{}\n",
        status("new", "ok"),
        status("new", "private-marker")
    );
    let Err(e) = pi.feed(7, data.as_bytes()) else {
        panic!("conflicting display id accepted")
    };
    assert!(!format!("{e:?} {e}").contains("private-marker"));
    assert!(pi.extensions().is_none());

    for bad in [
        json!({"method":"setWidget","widgetKey":"k","widgetLines":[12]}),
        json!({"method":"setWidget","widgetKey":"k","widgetLines":vec!["a";257]}),
        json!({"method":"setWidget","widgetKey":"k","widgetLines":["a"],"widgetPlacement":"other"}),
        json!({"method":"setStatus","statusKey":"k","statusText":null}),
        json!({"method":"setStatus","statusKey":"\u{1b}","statusText":"x"}),
    ] {
        let mut pi = start();
        let q = dialog(&mut pi);
        let mut bad = bad;
        bad["type"] = json!("extension_ui_request");
        bad["id"] = json!("invalid");
        assert!(send(&mut pi, bad).is_err());
        assert!(pi.extensions().is_none());
        assert!(pi.answer(&q, Reply::Text("A")).is_err());
    }
}

#[test]
fn pi_extension_lifetime_and_identity_bounds() {
    let mut pi = start();
    let update = |i: usize, k: usize| {
        json!({"type":"extension_ui_request","method":"setStatus",
        "id":format!("record-{i}"),"statusKey":format!("key-{k}"),"statusText":"ok"})
    };
    for i in 0..128 {
        send(&mut pi, update(i, i)).unwrap();
    }
    assert_eq!(pi.extensions().unwrap().items.len(), 128);
    assert!(matches!(
        send(&mut pi, update(128, 128)),
        Err(PiError::Limit)
    ));
    assert!(pi.extensions().is_none());
    let mut pi = start();
    for i in 0..1024 {
        send(&mut pi, update(i, 0)).unwrap();
    }
    assert_eq!(pi.extensions().unwrap().serial, 1024);
    assert!(matches!(
        send(&mut pi, update(1024, 0)),
        Err(PiError::Limit)
    ));
    assert!(pi.extensions().is_none());
    let mut pi = start();
    send(&mut pi, update(0, 0)).unwrap();
    let mut forged = update(1, 0);
    forged["method"] = json!("confirm");
    forged["id"] = json!("record-0");
    forged["title"] = json!("Proceed?");
    assert!(matches!(send(&mut pi, forged), Err(PiError::Protocol)));
    assert!(pi.pending.is_none() && pi.extensions().is_none());
    let mut pi = start();
    send(&mut pi, update(0, 0)).unwrap();
    assert!(pi.feed(6, include_bytes!("extensions.jsonl")).is_err());
    assert!(pi.extensions().is_none());
}

#[test]
fn pi_extension_aggregate_bytes_are_released_on_clear() {
    let mut pi = start();
    let set = |n: usize| json!({"type":"extension_ui_request","method":"setWidget","widgetKey":format!("k{n}"),"widgetLines":["x".repeat(4096)],"id":format!("record-{n}")});
    for i in 0..15 {
        send(&mut pi, set(i)).unwrap();
    }
    send(
        &mut pi,
        json!({"type":"extension_ui_request","method":"setWidget","widgetKey":"k0","id":"clear"}),
    )
    .unwrap();
    send(&mut pi, set(15)).unwrap();
    let items = pi.extensions().unwrap().items;
    assert_eq!(items.len(), 15);
    assert!(crate::domain::display::project(items.iter()).is_some());
    assert!(matches!(send(&mut pi, set(16)), Err(PiError::Limit)));
    assert!(pi.extensions().is_none());
}

fn before_messages() -> Pi {
    let mut pi = start();
    accepted(&mut pi, "started");
    send(&mut pi, json!({"type":"agent_start"})).unwrap();
    send(&mut pi, json!({"type":"turn_start"})).unwrap();
    pi
}

fn system(kind: &str) -> Value {
    json!({"type":kind,"message":{"role":"system","content":"private","sections":{},"timestamp":1}})
}

#[test]
fn native_system_pair_is_private_and_single_use() {
    let mut pi = before_messages();
    for kind in ["message_start", "message_end"] {
        assert!(send(&mut pi, system(kind)).unwrap().is_empty());
    }
    let user = json!({"type":"message_start","message":{"role":"user"}});
    assert!(send(&mut pi, user.clone()).unwrap().is_empty());
    let assistant = json!({"type":"message_start","message":{"role":"assistant","provider":"native","model":"synthetic"}});
    assert!(matches!(
        send(&mut pi, assistant).unwrap().as_slice(),
        [PiEvent::Stream(StreamEvent::MessageStarted)]
    ));
    for early in [
        vec![user],
        vec![system("message_start"), system("message_end")],
    ] {
        let mut pi = before_messages();
        for frame in early {
            send(&mut pi, frame).unwrap();
        }
        assert!(send(&mut pi, system("message_start")).is_err());
    }
}

#[test]
fn malformed_system_pair_seals_the_reader() {
    let mut bad = system("message_start");
    bad["message"]["content"] = json!([{"type":"toolCall"}]);
    let mut changed = system("message_end");
    changed["message"]["content"] = json!("other");
    for frames in [
        vec![bad],
        vec![system("message_end")],
        vec![system("message_start"), changed],
        vec![system("message_start"), system("message_start")],
        vec![
            system("message_start"),
            json!({"type":"message_start","message":{"role":"assistant","model":"m","provider":"p"}}),
        ],
    ] {
        let mut pi = before_messages();
        let bytes = frames.iter().map(|v| format!("{v}\n")).collect::<String>();
        let Err(error) = pi.feed(7, bytes.as_bytes()) else {
            panic!("accepted invalid system message")
        };
        assert!(!format!("{error:?}").contains("private"));
        assert!(send(&mut pi, system("message_end")).is_err());
    }
}

#[test]
fn pi_editor_suggestions_are_private_replaceable_text() {
    let mut pi = start();
    let editor = |id: &str, text: &str| json!({"type":"extension_ui_request","method":"set_editor_text","id":id,"text":text});
    send(&mut pi, json!({"type":"extension_ui_request","method":"setWidget","id":"widget","widgetKey":"set_editor_text","widgetLines":["title"]})).unwrap();
    for (id, text) in [("one", "Draft"), ("two", "Changed")] {
        send(&mut pi, editor(id, text)).unwrap();
        let items = pi.extensions().unwrap().items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].key, "ext.pi.editor.0");
        assert!(
            matches!(&items[1].content,crate::display::Content::Text { text: value, .. } if value==text)
        );
    }
    for (id, text) in [("three", ""), ("four", "Authorization: private")] {
        send(&mut pi, editor(id, text)).unwrap();
        assert_eq!(pi.extensions().unwrap().items.len(), 1);
    }
}
