//! Synthetic 0.179.0 stdio records for a single resumed thread.
use super::*;
use serde_json::json;

fn receive(rpc: &mut Codex, data: Value) -> Result<Option<CodexEvent>> {
    rpc.receive(7, format!("{data}\n").as_bytes())
}

fn request(line: &[u8]) -> Value {
    assert!(line.ends_with(b"\n"));
    serde_json::from_slice(line).unwrap()
}

fn initialized() -> Codex {
    let mut rpc = Codex::new(NonZeroU64::new(7).unwrap(), "0.179.0").unwrap();
    let first = request(&rpc.initialize().unwrap());
    assert_eq!(first["method"], "initialize");
    let response = json!({"id":first["id"],"result":{"userAgent":"yiwocode/0.179.0 (Linux Unknown; x86_64) unknown (yiwocode; 0.1.0)","platformFamily":"unix","platformOs":"linux","codexHome":"/private"}});
    receive(&mut rpc, response).unwrap();
    assert_eq!(
        request(&rpc.initialized().unwrap())["method"],
        "initialized"
    );
    rpc
}

fn active(thread: &str) -> Codex {
    let mut rpc = initialized();
    let resume = request(&rpc.resume(thread).unwrap());
    assert_eq!(resume["params"]["threadId"], thread);
    assert_eq!(resume["params"]["sandbox"], "read-only");
    let result = json!({"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false},
        "thread":{"id":thread,"status":{"type":"idle"},"turns":[]}});
    receive(&mut rpc, json!({"id":resume["id"],"result":result})).unwrap();
    let submit = request(&rpc.start("synthetic").unwrap());
    let turn = json!({"id":"turn","items":[],"status":"inProgress"});
    receive(&mut rpc, json!({"id":submit["id"],"result":{"turn":turn}})).unwrap();
    let start = json!({"method":"turn/started","params":{"threadId":thread,"turn":turn}});
    assert!(matches!(
        receive(&mut rpc, start).unwrap(),
        Some(CodexEvent::Stream(StreamEvent::TurnStarted))
    ));
    rpc
}

fn item(method: &str, thread: &str, item: Value) -> Value {
    json!({"method":method,"params":{"threadId":thread,"turnId":"turn","startedAtMs":1,"completedAtMs":2,"item":item}})
}

fn command(status: &str) -> Value {
    json!({"id":"call","type":"commandExecution","status":status,"command":"synthetic","cwd":"/private","commandActions":[]})
}

fn approval(thread: &str) -> Value {
    json!({"id":19,"method":"item/commandExecution/requestApproval",
      "params":{"threadId":thread,"turnId":"turn","itemId":"call","startedAtMs":1,"approvalId":"attempt","reason":"private"}})
}

fn pending(rpc: &mut Codex, thread: &str) -> CodexApproval {
    receive(rpc, item("item/started", thread, command("inProgress"))).unwrap();
    let Some(CodexEvent::Approval(ticket)) = receive(rpc, approval(thread)).unwrap() else {
        panic!("expected decision")
    };
    ticket
}

#[test]
fn codex_deny_only_the_original_approval() {
    let mut first = active("first");
    let mut other = active("second");
    let a = pending(&mut first, "first");
    let b = pending(&mut other, "second");
    let unknown = json!({"method":"future/resolved","params":{"threadId":"first","requestId":19,"version":"new"}});
    assert!(receive(&mut first, unknown).unwrap().is_none());
    assert!(other.decline(&a).is_err());
    let reply = request(&first.decline(&a).unwrap());
    assert_eq!(reply, json!({"id":19,"result":{"decision":"decline"}}));
    assert!(first.decline(&a).is_err());
    assert!(other.decline(&a).is_err());
    let resolved =
        json!({"method":"serverRequest/resolved","params":{"threadId":"first","requestId":19}});
    assert!(receive(&mut other, resolved.clone()).unwrap().is_none());
    assert!(other.decline(&b).is_ok());
    receive(&mut first, resolved).unwrap();
    assert!(first.decline(&a).is_err());
    let done = item("item/completed", "first", command("declined"));
    assert!(matches!(
        receive(&mut first, done).unwrap(),
        Some(CodexEvent::Declined(done)) if done == a
    ));
    let mut msg = json!({"id":"response","type":"agentMessage","text":""});
    receive(&mut first, item("item/started", "first", msg.clone())).unwrap();
    let delta = json!({"method":"item/agentMessage/delta","params":{"threadId":"first","turnId":"turn","itemId":"response","delta":"ok"}});
    assert!(
        matches!(receive(&mut first,delta).unwrap(),Some(CodexEvent::Stream(StreamEvent::Text(t))) if t=="ok")
    );
    msg["text"] = json!("ok");
    receive(&mut first, item("item/completed", "first", msg)).unwrap();
    let end = json!({"method":"turn/completed","params":{"threadId":"first","turn":{"id":"turn","items":[],"status":"completed"}}});
    assert!(matches!(
        receive(&mut first, end).unwrap(),
        Some(CodexEvent::Stream(StreamEvent::TurnCompleted))
    ));
}

#[test]
fn codex_wrong_thread_turn_item_and_request_are_isolated() {
    for field in ["threadId", "turnId", "itemId"] {
        let mut rpc = active("first");
        receive(
            &mut rpc,
            item("item/started", "first", command("inProgress")),
        )
        .unwrap();
        let mut incoming = approval("first");
        incoming["params"][field] = json!("mismatch");
        assert!(receive(&mut rpc, incoming).is_err());
    }
    let mut rpc = active("first");
    let a = pending(&mut rpc, "first");
    assert!(receive(&mut rpc, approval("first")).is_err());
    assert!(rpc.decline(&a).is_err());
}

#[test]
fn codex_no_upgrade_or_implicit_resume() {
    assert!(matches!(
        Codex::new(NonZeroU64::MIN, "future"),
        Err(CodexError::Unsupported)
    ));
    let mut rpc = Codex::new(NonZeroU64::new(7).unwrap(), "0.179.0").unwrap();
    let init = request(&rpc.initialize().unwrap());
    assert!(matches!(
        receive(
            &mut rpc,
            json!({"id":init["id"],"result":{"userAgent":"yiwocode/0.179.01 (Linux)"}})
        ),
        Err(CodexError::Unsupported)
    ));
    assert!(rpc.initialized().is_err());
    let mut rpc = initialized();
    let req = request(&rpc.resume("first").unwrap());
    assert!(
        receive(
            &mut rpc,
            json!({"id":req["id"],"result":{"thread":{"id":"second"}}})
        )
        .is_err()
    );
    assert!(rpc.start("private").is_err());
}

#[test]
fn codex_stale_request_cannot_be_answered() {
    let mut rpc = active("first");
    let ticket = pending(&mut rpc, "first");
    let resolved =
        json!({"method":"serverRequest/resolved","params":{"threadId":"first","requestId":19}});
    assert!(
        matches!(receive(&mut rpc, resolved).unwrap(),Some(CodexEvent::Withdrawn(r)) if r==ticket)
    );
    assert!(rpc.decline(&ticket).is_err());
    let mut rpc = active("first");
    let ticket = pending(&mut rpc, "first");
    assert!(rpc.receive(6, b"{}\n").is_err());
    assert!(rpc.decline(&ticket).is_err());
}

#[test]
fn file_and_command_decisions_survive_interleaving_without_id_coercion() {
    let mut rpc = active("first");
    let cmd = pending(&mut rpc, "first");
    let mut file = json!({"type":"fileChange","status":"inProgress","id":"edit","changes":[]});
    receive(&mut rpc, item("item/started", "first", file.clone())).unwrap();
    let incoming = json!({"method":"item/fileChange/requestApproval","id":"19","params":{"itemId":"edit","threadId":"first","turnId":"turn","startedAtMs":1}});
    let Some(CodexEvent::Approval(edit)) = receive(&mut rpc, incoming).unwrap() else {
        panic!("expected edit")
    };
    assert_eq!(request(&rpc.decline(&cmd).unwrap())["id"], 19);
    assert_eq!(request(&rpc.decline(&edit).unwrap())["id"], "19");
    let resolved =
        json!({"method":"serverRequest/resolved","params":{"threadId":"first","requestId":"19"}});
    assert!(
        matches!(receive(&mut rpc, resolved).unwrap(), Some(CodexEvent::Resolved(r)) if r==edit && r!=cmd)
    );
    file["status"] = json!("declined");
    assert!(matches!(
        receive(&mut rpc, item("item/completed", "first", file)).unwrap(),
        Some(CodexEvent::Declined(r)) if r==edit
    ));
    let resolved =
        json!({"method":"serverRequest/resolved","params":{"threadId":"first","requestId":19}});
    assert!(
        matches!(receive(&mut rpc, resolved).unwrap(), Some(CodexEvent::Resolved(r)) if r==cmd && r!=edit)
    );
    let done = item("item/completed", "first", command("declined"));
    assert!(matches!(receive(&mut rpc,done).unwrap(),Some(CodexEvent::Declined(r)) if r==cmd));
    assert!(matches!(
        receive(&mut rpc, finish("completed")).unwrap(),
        Some(CodexEvent::Stream(StreamEvent::TurnCompleted))
    ));
    assert!(rpc.decline(&edit).is_err());
}

#[test]
fn never_answer_another_owner_or_an_unsupported_decision() {
    let mut rpc = active("first");
    let a = pending(&mut rpc, "first");
    let mut other = active("first");
    let b = pending(&mut other, "first");
    assert!(a != b);
    assert!(other.decline(&a).is_err());
    assert!(other.decline(&b).is_ok());
    rpc.close();
    assert!(rpc.decline(&a).is_err());
    for invalid in 0..3 {
        let mut rpc = active("first");
        receive(
            &mut rpc,
            item("item/started", "first", command("inProgress")),
        )
        .unwrap();
        let mut v = approval("first");
        match invalid {
            0 => v["method"] = json!("item/fileChange/requestApproval"),
            1 => v["params"]["availableDecisions"] = json!(["accept"]),
            _ => v["method"] = json!("future/approval"),
        }
        assert!(receive(&mut rpc, v).is_err());
    }
}

fn finish(status: &str) -> Value {
    json!({"method":"turn/completed","params":{"threadId":"first","turn":{"id":"turn","status":status,"items":[]}}})
}

#[test]
fn incomplete_or_conflicting_outcomes_never_complete_a_turn() {
    for status in ["completed", "failed", "interrupted"] {
        let mut rpc = active("first");
        let ticket = pending(&mut rpc, "first");
        let outcome = receive(&mut rpc, finish(status));
        match status {
            "failed" => assert!(matches!(
                outcome,
                Ok(Some(CodexEvent::Stream(StreamEvent::TurnFailed)))
            )),
            "interrupted" => assert!(matches!(
                outcome,
                Ok(Some(CodexEvent::Stream(StreamEvent::TurnInterrupted)))
            )),
            _ => assert!(outcome.is_err()),
        }
        assert!(rpc.decline(&ticket).is_err());
    }
    let mut rpc = active("first");
    let ticket = pending(&mut rpc, "first");
    rpc.decline(&ticket).unwrap();
    let resolved =
        json!({"method":"serverRequest/resolved","params":{"threadId":"first","requestId":19}});
    receive(&mut rpc, resolved).unwrap();
    assert!(
        receive(
            &mut rpc,
            item("item/completed", "first", command("completed"))
        )
        .is_err()
    );
    let mut rpc = active("first");
    let mut msg = json!({"type":"agentMessage","id":"m","text":""});
    receive(&mut rpc, item("item/started", "first", msg.clone())).unwrap();
    msg["text"] = json!("different");
    assert!(receive(&mut rpc, item("item/completed", "first", msg)).is_err());
}

#[test]
fn strict_framing_limits_and_redacted_failures() {
    for bytes in [
        b"{}\n{}\n".to_vec(),
        b"{}".to_vec(),
        vec![0; MAX_FRAME + 1],
        b"{\"method\":\"future\",\"params\":{\"id\":1,\"\\u0069d\":2}}\n".to_vec(),
    ] {
        let mut rpc = active("first");
        let ticket = pending(&mut rpc, "first");
        assert!(rpc.receive(7, &bytes).is_err());
        assert!(rpc.decline(&ticket).is_err());
    }
    let mut rpc = initialized();
    rpc.resume("first").unwrap();
    let Err(error) = receive(
        &mut rpc,
        json!({"id":2,"error":{"code":-1,"message":"private"}}),
    ) else {
        panic!("expected error")
    };
    assert_eq!(format!("{error:?}"), "Codex command rejected");
    assert!(rpc.resume("first").is_err());
    let mut rpc = active("first");
    for i in 0..=32 {
        let v = item(
            "item/started",
            "first",
            json!({"type":"reasoning","id":i.to_string()}),
        );
        assert_eq!(receive(&mut rpc, v).is_ok(), i < 32);
    }
}

fn answered() -> (Codex, Value, Value) {
    let mut rpc = active("first");
    let user =
        json!({"type":"userMessage","id":"u","content":[{"type":"text","text":"synthetic"}]});
    let mut msg = json!({"type":"agentMessage","id":"a","text":""});
    receive(&mut rpc, item("item/started", "first", user.clone())).unwrap();
    receive(&mut rpc, item("item/completed", "first", user.clone())).unwrap();
    receive(&mut rpc, item("item/started", "first", msg.clone())).unwrap();
    let delta = json!({"method":"item/agentMessage/delta","params":{"threadId":"first","turnId":"turn","itemId":"a","delta":"ok"}});
    assert!(
        matches!(receive(&mut rpc,delta).unwrap(),Some(CodexEvent::Stream(StreamEvent::Text(t))) if t=="ok")
    );
    msg["text"] = json!("ok");
    receive(&mut rpc, item("item/completed", "first", msg.clone())).unwrap();
    (rpc, user, msg)
}

fn terminal(view: &str, items: Value) -> Value {
    let mut end = finish("completed");
    end["params"]["turn"]["itemsView"] = json!(view);
    end["params"]["turn"]["items"] = items;
    end
}

#[test]
fn terminal_views_reconcile_once() {
    for view in ["summary", "full", "notLoaded"] {
        let (mut rpc, user, msg) = answered();
        let items = match view {
            "summary" => json!([{"text":"ok","type":"agentMessage","id":"a"}]),
            "full" => json!([user, msg]),
            _ => json!([]),
        };
        let end = terminal(view, items);
        assert!(matches!(
            receive(&mut rpc, end.clone()).unwrap(),
            Some(CodexEvent::Stream(StreamEvent::TurnCompleted))
        ));
        assert!(receive(&mut rpc, end).is_err());
    }
}

#[test]
fn terminal_views_cannot_invent_or_hide_effects() {
    let (_, user, msg) = answered();
    for end in [
        terminal(
            "summary",
            json!([{"id":"a","type":"agentMessage","text":"different"}]),
        ),
        terminal(
            "summary",
            json!([{"id":"other","type":"agentMessage","text":"ok"}]),
        ),
        terminal("summary", json!([msg, msg])),
        terminal("full", json!([user])),
        terminal("full", json!([user, user])),
        terminal("full", json!([msg, user])),
        terminal("notLoaded", json!([msg])),
        terminal("unknown", json!([])),
    ] {
        let (mut rpc, _, _) = answered();
        assert!(receive(&mut rpc, end).is_err());
        assert!(receive(&mut rpc, finish("completed")).is_err());
    }
    let (mut rpc, _, _) = answered();
    let ticket = pending(&mut rpc, "first");
    assert!(receive(&mut rpc, terminal("summary", json!([msg]))).is_err());
    assert!(rpc.decline(&ticket).is_err());
}

#[test]
fn codex_handshake_must_match_the_verified_supported_release() {
    for installed in ["0.179.0", "0.180.0"] {
        for advertised in ["0.179.0", "0.180.0", "0.180.01", "0.180.0-dev", "0.181.0"] {
            let mut adapter = Codex::new(NonZeroU64::new(7).unwrap(), installed).unwrap();
            adapter.initialize().unwrap();
            let result = receive(
                &mut adapter,
                json!({"id":1,"result":{
                    "userAgent":format!("yiwocode/{advertised} (Linux)")
                }}),
            );
            if installed == advertised {
                result.unwrap();
                adapter.initialized().unwrap();
            } else {
                assert!(matches!(result, Err(CodexError::Unsupported)));
                assert!(adapter.initialized().is_err());
            }
        }
    }
    for unsupported in ["0.178.0", "0.179.1", "0.180.1", "0.181.0", "0.180.0-dev"] {
        assert!(matches!(
            Codex::new(NonZeroU64::MIN, unsupported),
            Err(CodexError::Unsupported)
        ));
    }
}
