use super::*;

fn question() -> Value {
    json!({"id":9,"method":"item/tool/requestUserInput","params":{
        "threadId":"thread","turnId":"turn","itemId":"ask","isBlocking":false,
        "autoResolutionMs":null, "questions":[
            {"id":"fruit","header":"Fruit","question":"Which fruit?","isOther":true,
             "isSecret":false,"options":[{"label":"Apple","description":"Crisp"}]},
            {"id":"drink","header":"Drink","question":"Which drink?","isOther":true,
             "isSecret":false,"options":null}
        ]
    }})
}

#[tokio::test]
async fn native_question_is_a_pending_request_and_never_an_approval() {
    let (mut live, _) = active().await;
    assert!(matches!(live.event(question()), Ok(Some(_))));
    assert!(live.tools.pending());
    assert!(live.event(done("completed")).is_err());
}

fn resolved(id: Value) -> Value {
    json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":id}})
}

#[tokio::test]
async fn native_question_answers_once_by_rpc_and_field_id() {
    let (mut live, mut peer) = active().await;
    peer.send(question()).await;
    let Event::Question {
        key,
        count,
        detail,
        timeout,
        format: None,
    } = next(&mut live).await
    else {
        panic!("expected question")
    };
    assert_eq!(count, 2);
    assert_eq!(timeout, Duration::from_secs(600));
    assert!(
        detail.contains("Apple") && detail.contains("Crisp") && detail.contains("Which drink?")
    );
    for invalid in ["", "one", "one\n ", "one\ntwo\nthree", "one\ntwo\0"] {
        assert!(live.answer(key, invalid).await.is_err());
    }
    assert!(live.decide(key, false).await.is_err());
    assert!(live.decide(key, true).await.is_err());
    live.answer(key, "Other\r\nTea").await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":9,"result":{"answers":{
            "fruit":{"answers":["Other"]},"drink":{"answers":["Tea"]}
        }}})
    );
    assert!(live.answer(key, "One\nTwo").await.is_err());
    assert!(live.event(resolved(json!("9"))).is_err());
    peer.send(resolved(json!(9))).await;
    assert!(matches!(next(&mut live).await, Event::Resolved(k) if key==k));
    assert!(live.answer(key, "One\nTwo").await.is_err());
    assert!(live.event(question()).is_err());
    peer.send(done("completed")).await;
    assert!(matches!(next(&mut live).await, Event::Completed(_)));
}

#[tokio::test]
async fn native_question_rejects_secrets_invalid_deadlines_and_mismatched_turns() {
    for (pointer, value) in [
        ("/params/questions/1/isSecret", json!(true)),
        ("/params/questions/0/isSecret", json!("false")),
        ("/params/questions/1/id", json!("fruit")),
        ("/params/questions", json!([])),
        ("/params/turnId", json!("other")),
        ("/params/threadId", json!("other")),
        ("/params/autoResolutionMs", json!(-1)),
        ("/params/questions/1/question", json!("x".repeat(16384))),
    ] {
        let (mut live, _peer) = active().await;
        let mut frame = question();
        *frame.pointer_mut(pointer).unwrap() = value;
        assert!(live.event(frame).is_err());
        assert!(!live.tools.pending());
    }
    assert!(!crate::infrastructure::coding::valid_answers(
        &"é".repeat(2049),
        1
    ));
}

#[tokio::test]
async fn native_question_interruption_expiry_and_withdrawal_disallow_response() {
    for mode in ["interrupt", "expire", "withdraw"] {
        let (mut live, mut peer) = active().await;
        let mut frame = question();
        if mode == "expire" {
            frame["params"]["autoResolutionMs"] = json!(0);
        }
        peer.send(frame).await;
        let Event::Question { key, timeout, .. } = next(&mut live).await else {
            panic!("expected question")
        };
        match mode {
            "interrupt" => {
                live.interrupt("turn").await.unwrap();
                assert_eq!(peer.receive().await["method"], "turn/interrupt");
            }
            "expire" => assert_eq!(timeout, Duration::ZERO),
            _ => {
                peer.send(resolved(json!(9))).await;
                assert!(matches!(next(&mut live).await, Event::Resolved(k) if k==key));
            }
        }
        assert!(live.answer(key, "One\nTwo").await.is_err());
        peer.send(done("interrupted")).await;
        assert!(matches!(next(&mut live).await, Event::Interrupted));
        assert!(live.answer(key, "One\nTwo").await.is_err());
    }
}

#[tokio::test]
async fn approval_cannot_take_a_native_question_answer() {
    let (mut live, mut peer) = active().await;
    peer.send(approval()).await;
    let Event::Approval { key, .. } = next(&mut live).await else {
        panic!("expected approval")
    };
    assert!(live.answer(key, "accept").await.is_err());
    live.decide(key, false).await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":"9","result":{"decision":"decline"}})
    );
}

#[tokio::test]
async fn resumed_messages_advertise_question_transport_without_changing_the_input() {
    let (mut live, mut peer) = ready().await;
    live.start("label", "medium").await.unwrap();
    let params = peer.receive().await["params"].take();
    assert_eq!(params["input"], json!([{"type":"text","text":"label"}]));
    let capability = &params["additionalContext"]["yiwocode.questions"];
    assert_eq!(capability["kind"], "application");
    assert!(capability["value"].as_str().is_some_and(
        |s| s.contains("request_user_input") && s.contains("request_user_input_async")
    ));
}

fn asynchronous() -> Value {
    json!({"type":"agentMessage","id":"label","delivery":"async","phase":"final_answer",
        "text":"Which label?","questions":[{"title":"Label","options":["Apricot","Lemon"]}]})
}

#[tokio::test]
async fn asynchronous_question_is_not_a_stream_or_answerable_request() {
    let (mut live, mut peer) = active().await;
    commentary(&mut live, &mut peer).await;
    peer.send(item("item/started", asynchronous())).await;
    assert!(matches!(next(&mut live).await, Event::UnsupportedQuestion));
    assert!(!live.tools.pending());
    live.interrupt("turn").await.unwrap();
    assert_eq!(peer.receive().await["method"], "turn/interrupt");
    peer.send(item("item/completed", asynchronous())).await;
    peer.send(json!({"id":5,"result":{}})).await;
    let mut end = done("interrupted");
    end["params"]["turn"]["itemsView"] = json!("summary");
    end["params"]["turn"]["items"] = json!([asynchronous()]);
    peer.send(end).await;
    assert!(matches!(next(&mut live).await, Event::Interrupted));
}

async fn commentary(live: &mut Live, peer: &mut Peer) {
    let mut message = json!({"type":"agentMessage","id":"ahead","phase":"commentary","text":""});
    peer.send(item("item/started", message.clone())).await;
    peer.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"ahead","delta":"Asking now."}})).await;
    message["text"] = json!("Asking now.");
    peer.send(item("item/completed", message)).await;
    assert!(matches!(next(live).await,Event::Text(s) if s=="Asking now."));
}

#[tokio::test]
async fn native_question_after_progress_preserves_the_original_answer_and_turn() {
    let (mut live, mut peer) = active().await;
    commentary(&mut live, &mut peer).await;
    let mut request = question();
    request["params"]["questions"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    peer.send(request).await;
    let Event::Question { key, count: 1, .. } = next(&mut live).await else {
        panic!("expected question")
    };
    live.answer(key, "Lemon").await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":9,"result":{"answers":{"fruit":{"answers":["Lemon"]}}}})
    );
    peer.send(resolved(json!(9))).await;
    assert!(matches!(next(&mut live).await,Event::Resolved(k) if k==key));
    let mut message = json!({"type":"agentMessage","id":"last","phase":"final_answer","text":""});
    peer.send(item("item/started", message.clone())).await;
    peer.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"last","delta":"Selected Lemon"}})).await;
    message["text"] = json!("Selected Lemon");
    peer.send(item("item/completed", message)).await;
    peer.send(done("completed")).await;
    assert!(matches!(next(&mut live).await,Event::Text(s) if s=="\n\n"));
    assert!(matches!(next(&mut live).await,Event::Text(s) if s=="Selected Lemon"));
    assert!(matches!(next(&mut live).await, Event::Completed(_)));
}

#[tokio::test]
async fn malformed_or_mismatched_async_items_do_not_supply_answers_or_text() {
    let (mut live, _) = active().await;
    let mut malformed = asynchronous();
    malformed["questions"][0]["title"] = json!(false);
    assert!(live.event(item("item/started", malformed)).is_err());
    assert!(live.event(item("item/completed", asynchronous())).is_err());
    assert!(matches!(
        live.event(item("item/started", asynchronous())),
        Ok(Some(Event::UnsupportedQuestion))
    ));
    assert!(live.event(item("item/started", asynchronous())).is_err());
    let mut changed = asynchronous();
    changed["questions"][0]["title"] = json!("Another");
    assert!(live.event(item("item/completed", changed)).is_err());
    assert!(!live.tools.pending());
}
