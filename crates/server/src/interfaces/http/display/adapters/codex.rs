//! Codex 0.179.0 app-server v2. Only typed observations leave the adapter.
use super::*;
use crate::{Codex, CodexApproval, CodexError, CodexEvent};

fn send(rpc: &mut Codex, data: Value) -> Result<Option<CodexEvent>, CodexError> {
    rpc.receive(7, format!("{data}\n").as_bytes())
}

fn restore(thread: &str, turns: Value) -> Result<Codex, CodexError> {
    let mut rpc = Codex::new(7.try_into().unwrap(), "0.179.0").unwrap();
    rpc.initialize().unwrap();
    send(
        &mut rpc,
        json!({"id":1,"result":{"userAgent":"yiwocode/0.179.0"}}),
    )
    .unwrap();
    rpc.initialized().unwrap();
    rpc.resume(thread).unwrap();
    send(
        &mut rpc,
        json!({"id":2,"result":{"thread":{"id":thread,"status":{"type":"idle"},"turns":turns},
        "approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}}),
    )?;
    Ok(rpc)
}

fn resume(thread: &str, turns: Value) -> Codex {
    restore(thread, turns).unwrap()
}

fn start(rpc: &mut Codex, thread: &str, id: &str) -> Result<Vec<StreamEvent>, CodexError> {
    rpc.start("synthetic")?;
    let turn = json!({"id":id,"status":"inProgress","items":[]});
    send(rpc, json!({"id":3,"result":{"turn":turn}}))?;
    let Some(CodexEvent::Stream(start)) = send(
        rpc,
        json!({"method":"turn/started","params":{"threadId":thread,"turn":turn}}),
    )?
    else {
        panic!("missing start")
    };
    Ok(vec![start])
}

fn command(status: &str) -> Value {
    json!({"id":"tool","type":"commandExecution","status":status,"command":"synthetic","cwd":"/private","commandActions":[]})
}

fn request(rpc: &mut Codex, thread: &str) -> CodexApproval {
    send(rpc,json!({"method":"item/started","params":{"threadId":thread,"turnId":"turn","startedAtMs":1,"item":command("inProgress")}})).unwrap();
    let Some(CodexEvent::Approval(ticket))=send(rpc,json!({"id":29,"method":"item/commandExecution/requestApproval",
        "params":{"threadId":thread,"turnId":"turn","itemId":"tool","approvalId":"attempt","startedAtMs":1,"availableDecisions":["decline"]}})).unwrap() else {panic!("missing request")};
    ticket
}

fn usage(thread: &str) -> Value {
    let mut last = json!({"inputTokens":2,"outputTokens":1,"reasoningOutputTokens":0,"cachedInputTokens":0,"totalTokens":3});
    let total = json!({"inputTokens":12,"outputTokens":4,"reasoningOutputTokens":1,"cachedInputTokens":0,"totalTokens":16});
    last["cacheWriteInputTokens"] = json!(0);
    json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":"turn","tokenUsage":{"total":total,"last":last}}})
}

#[test]
fn codex_mapping_denial_and_resume() {
    let mut rpc = resume("first", json!([]));
    let mut events = start(&mut rpc, "first", "turn").unwrap();
    let mut other = resume("other", json!([]));
    start(&mut other, "other", "turn").unwrap();
    let ticket = request(&mut rpc, "first");
    let swapped = request(&mut other, "other");
    assert!(rpc.decline(&swapped).is_err() && other.decline(&ticket).is_err());
    for _ in 0..2 {
        assert!(send(&mut rpc, usage("first")).unwrap().is_none());
        compare(
            "codex-0.179.0-full",
            rpc.capabilities(),
            &events,
            rpc.thread_usage(),
        );
    }
    let mut foreign = usage("other");
    foreign["params"]["tokenUsage"]["total"]["totalTokens"] = json!(900);
    assert!(send(&mut rpc, foreign).unwrap().is_none());
    compare(
        "codex-0.179.0-full",
        rpc.capabilities(),
        &events,
        rpc.thread_usage(),
    );
    // Competing decisions serialize at the mutable adapter boundary.
    let [first, second] = [rpc.decline(&ticket), rpc.decline(&ticket)];
    assert!(second.is_err());
    let approval = || Offer::support(&["approval"], &[]);
    let after = Sources {
        adapter: rpc.capabilities(),
        server: approval(),
        model: approval(),
        policy: approval(),
        client: approval(),
    };
    assert_ne!(after.decision("approval"), Decision::Available);
    let reply: Value = serde_json::from_slice(&first.unwrap()).unwrap();
    assert!(reply == json!({"id":29,"result":{"decision":"decline"}}));
    let ack =
        json!({"method":"serverRequest/resolved","params":{"threadId":"first","requestId":29}});
    assert!(matches!(send(&mut rpc,ack).unwrap(),Some(CodexEvent::Resolved(r)) if r==ticket));
    let declined = command("declined");
    let done = json!({"method":"item/completed","params":{"threadId":"first","turnId":"turn","completedAtMs":2,"item":declined}});
    assert!(matches!(send(&mut rpc,done).unwrap(),Some(CodexEvent::Declined(r)) if r==ticket));
    let mut turn = json!({"id":"turn","items":[],"status":"completed"});
    let end = json!({"method":"turn/completed","params":{"threadId":"first","turn":turn}});
    let Some(CodexEvent::Stream(stop)) = send(&mut rpc, end).unwrap() else {
        panic!("missing terminal event")
    };
    events.push(stop);
    compare(
        "codex-0.179.0-ended",
        rpc.capabilities(),
        &events,
        rpc.thread_usage(),
    );
    turn["items"] = json!([declined]);
    let mut again = resume("first", json!([turn]));
    assert!(again.resumed_decline("first", "turn", "tool"));
    assert!(!again.resumed_decline("other", "turn", "tool"));
    assert!(again.decline(&ticket).is_err());
    let next = start(&mut again, "first", "next").unwrap();
    compare(
        "codex-0.179.0-reduced",
        again.capabilities(),
        &next,
        again.thread_usage(),
    );
    assert!(again.resumed_decline("first", "turn", "tool"));
    assert!(send(&mut again, usage("first")).is_err());
    assert!(again.thread_usage().is_empty());
    let mut replay = resume("first", json!([turn]));
    assert!(start(&mut replay, "first", "turn").is_err());
}

#[test]
fn codex_mapping_requires_terminal_history() {
    let mut turn = json!({"id":"turn","status":"completed","itemsView":"summary","items":[command("declined")]});
    let partial = resume("first", json!([turn]));
    assert!(!partial.resumed_decline("first", "turn", "tool"));
    turn["itemsView"] = json!("full");
    assert!(restore("first", json!([turn, turn])).is_err());
    turn["items"] = json!([command("declined"), command("completed")]);
    assert!(restore("first", json!([turn])).is_err());
    turn["items"] = json!([]);
    turn["status"] = json!("inProgress");
    assert!(restore("first", json!([turn])).is_err());
}

#[test]
fn codex_mapping_invalid_totals_close_outstanding_decisions() {
    for field in ["totalTokens", "cachedInputTokens", "outputTokens"] {
        let mut rpc = resume("first", json!([]));
        start(&mut rpc, "first", "turn").unwrap();
        let ticket = request(&mut rpc, "first");
        send(&mut rpc, usage("first")).unwrap();
        let mut bad = usage("first");
        bad["params"]["tokenUsage"]["total"][field] = match field {
            "totalTokens" => json!(2),
            "cachedInputTokens" => json!(-1),
            _ => Value::Null,
        };
        assert!(send(&mut rpc, bad).is_err());
        assert!(rpc.thread_usage().is_empty() && rpc.decline(&ticket).is_err());
    }
}

#[test]
fn codex_mapping_rejects_unsettled_tools_in_full_history() {
    for mut item in [
        command("completed"),
        json!({"id":"tool","type":"fileChange","changes":[],"status":"completed"}),
    ] {
        let history = |item: &Value| json!([{"id":"turn","status":"completed","items":[item]}]);
        assert!(restore("first", history(&item)).is_ok());
        item.as_object_mut().unwrap().remove("status");
        assert!(restore("first", history(&item)).is_err());
        for status in [Value::Null, json!("inProgress"), json!("unknown")] {
            item["status"] = status;
            assert!(restore("first", history(&item)).is_err());
        }
        item["status"] = json!("declined");
        assert!(resume("first", history(&item)).resumed_decline("first", "turn", "tool"));
    }
}

#[test]
fn codex_mapping_rejects_contradictory_completion() {
    let history =
        json!([{"id":"turn","status":"completed","items":[],"error":{"message":"private"}}]);
    assert!(restore("first", history).is_err());
}
