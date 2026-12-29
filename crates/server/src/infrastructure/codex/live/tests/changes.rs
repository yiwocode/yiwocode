//! Scripted v2 notifications, checked against both pinned schema sets.
use super::*;

fn patch(name: &str) -> Value {
    json!({"type":"fileChange","id":"patch","status":"inProgress","changes":[
        {"path":"before.rs","kind":{"type":"update","move_path":name},"diff":"-old\n+new","private":"do-not-forward"}
    ]})
}

fn delta(method: &str) -> Value {
    json!({"method":method,"params":{"threadId":"thread","turnId":"turn","itemId":"patch","delta":"native output\n"}})
}

#[tokio::test]
async fn codex_patch_scope_tracks_revisions_and_final_native_changes() {
    let (mut live, mut peer) = active().await;
    peer.send(item("item/started", patch("first.rs"))).await;
    assert!(matches!(
        next(&mut live).await,
        Event::Tool { ordinal: 1, .. }
    ));
    let mut update = delta("item/fileChange/patchUpdated");
    update["params"]["changes"] = patch("revised.rs")["changes"].clone();
    peer.send(update.clone()).await;
    peer.send(update).await;
    peer.send(delta("item/fileChange/outputDelta")).await;
    let mut final_item = patch("final.rs");
    final_item["status"] = json!("completed");
    peer.send(item("item/completed", final_item)).await;
    assert!(
        matches!(next(&mut live).await,Event::Tool{ordinal:1, stage:ToolStage::Output,text}
        if text.contains("revised.rs") && !text.contains("do-not-forward"))
    );
    assert!(
        matches!(next(&mut live).await,Event::Tool{ordinal:1, stage:ToolStage::Output,text} if text=="native output\n")
    );
    assert!(
        matches!(next(&mut live).await,Event::Tool{ordinal:1,stage:ToolStage::Completed(None),text}
        if text.contains("before.rs") && text.contains("final.rs") && text.contains("+new") && !text.contains("do-not-forward"))
    );
}

#[tokio::test]
async fn codex_patch_scope_rejects_unrelated_stale_and_mistyped_events() {
    for method in [
        "item/fileChange/outputDelta",
        "item/fileChange/patchUpdated",
        "item/commandExecution/terminalInteraction",
    ] {
        let (mut live, mut peer) = active().await;
        peer.send(delta(method)).await;
        peer.send(done("completed")).await;
        assert!(live.next().await.is_err());
    }
}

#[tokio::test]
async fn codex_patch_scope_rechecks_sandbox_before_accepting_more_events() {
    let (mut live, mut peer) = active().await;
    let mut settings = response()["result"].clone();
    settings["sandboxPolicy"] = sandbox();
    settings["sandboxPolicy"]["networkAccess"] = json!(true);
    peer.send(json!({"method":"thread/settings/updated","params":{"threadId":"thread","threadSettings":settings}})).await;
    peer.send(done("completed")).await;
    assert!(live.next().await.is_err());
}

#[tokio::test]
async fn codex_patch_scope_does_not_expose_terminal_input_or_process_identity() {
    let (mut live, mut peer) = active().await;
    let mut cmd = command("inProgress");
    cmd["processId"] = json!("private-process");
    peer.send(item("item/started", cmd)).await;
    let _ = next(&mut live).await;
    peer.send(json!({"method":"item/commandExecution/terminalInteraction","params":{
        "threadId":"thread","turnId":"turn","itemId":"tool","processId":"private-process","stdin":"private-input"
    }})).await;
    peer.send(item("item/completed", command("completed")))
        .await;
    assert!(
        matches!(next(&mut live).await,Event::Tool{ordinal:1,stage:ToolStage::Output,text} if text.contains("Terminal") && !text.contains("private"))
    );
}

#[tokio::test]
async fn codex_permission_request_can_only_return_an_empty_turn_grant() {
    let (mut live, mut peer) = active().await;
    peer.send(json!({"id":"scope","method":"item/permissions/requestApproval","params":{
        "threadId":"thread","turnId":"turn","itemId":"request","startedAtMs":1,"cwd":workspace(),
        "permissions":{"network":{"enabled":true,"private":"do-not-forward"},"fileSystem":{"write":["/outside"],"private":"do-not-forward"}}
    }})).await;
    let Event::Approval {
        optional: None,
        key,
        allow: false,
        detail,
    } = next(&mut live).await
    else {
        panic!("expected refusal only")
    };
    assert!(
        detail.contains("/outside")
            && detail.contains("network")
            && !detail.contains("do-not-forward")
    );
    assert!(live.decide(key, true).await.is_err());
    live.decide(key, false).await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":"scope","result":{"permissions":{},"scope":"turn"}})
    );
    assert!(live.decide(key, false).await.is_err());
    peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"scope"}})).await;
    assert!(matches!(next(&mut live).await,Event::Resolved(k) if k==key));
    peer.send(done("completed")).await;
    assert!(matches!(next(&mut live).await, Event::Completed(_)));
}

#[tokio::test]
async fn codex_permission_changes_never_reuse_an_earlier_command_decision() {
    for (name, value) in [
        ("permissions", json!({"fileSystem":{"write":["/outside"]}})),
        ("sandboxPolicy", json!({"type":"dangerFullAccess"})),
        ("kind", json!("writeStdin")),
    ] {
        let (mut live, mut peer) = active().await;
        let mut req = approval();
        req["params"][name] = value;
        peer.send(item("item/started", command("inProgress"))).await;
        let _ = next(&mut live).await;
        peer.send(req).await;
        let Event::Approval {
            optional: None,
            key,
            allow: false,
            detail,
        } = next(&mut live).await
        else {
            panic!("expected refusal only")
        };
        if name == "kind" {
            assert!(!detail.contains("check"));
        }
        assert!(live.decide(key, true).await.is_err());
    }
}

#[tokio::test]
async fn native_observation_pairs_image_and_sleep_without_granting_execution() {
    let (mut live, mut peer) = active().await;
    for (i, mut value) in [
        json!({"id":"img","type":"imageView","path":workspace().join("chart.png"),"private":"secret"}),
        json!({"id":"pause","type":"sleep","durationMs":125})
    ].into_iter().enumerate(){
        value["startedAtMs"]=json!(1);value["completedAtMs"]=Value::Null;
        peer.send(item("item/started",value.clone())).await;
        assert!(matches!(next(&mut live).await,Event::Tool {ordinal,stage:ToolStage::Started(_),text}
            if ordinal as usize==i+1 && !text.contains("secret") && !text.contains(workspace().to_str().unwrap())));
        value["completedAtMs"]=json!(2);
        peer.send(item("item/completed",value)).await;
        assert!(matches!(next(&mut live).await,Event::Tool {ordinal,stage:ToolStage::Completed(None),..} if ordinal as usize==i+1));
    }
    peer.send(done("completed")).await;
    assert!(matches!(next(&mut live).await, Event::Completed(_)));
}

#[tokio::test]
async fn native_observation_rejects_substitution_before_completion() {
    let (mut live, mut peer) = active().await;
    let mut value = json!({"id":"img","type":"imageView","path":"chart.png"});
    peer.send(item("item/started", value.clone())).await;
    let _ = next(&mut live).await;
    value["path"] = json!("other.png");
    peer.send(item("item/completed", value)).await;
    assert!(live.next().await.is_err());
}

#[tokio::test]
async fn native_observation_plan_is_a_snapshot_not_a_turn_completion() {
    let (mut live, mut peer) = active().await;
    let mut update = json!({"method":"turn/plan/updated","params":{"threadId":"thread","turnId":"turn",
        "explanation":"Two steps","private":"secret","plan":[{"step":"review","status":"completed"},{"step":"test","status":"inProgress"}]}});
    peer.send(update.clone()).await;
    assert!(
        matches!(next(&mut live).await,Event::Tool {ordinal:1,stage:ToolStage::Snapshot("Plan update"),text}
        if text.contains("Two steps") && text.contains("[inProgress] test") && !text.contains("secret"))
    );
    update["params"]["turnId"] = json!("old");
    peer.send(update).await;
    assert!(live.next().await.is_err());
}

#[tokio::test]
async fn file_move_projects_the_verified_target_once_without_its_host_prefix() {
    let (mut live, mut peer) = active().await;
    let target = workspace().join("after.rs");
    let mut file = patch(target.to_str().unwrap());
    file["changes"][0]["diff"] = json!(format!("-old\n+new\n\n\nMoved to: {}", target.display()));
    peer.send(item("item/started", file.clone())).await;
    let _ = next(&mut live).await;
    file["status"] = json!("completed");
    peer.send(item("item/completed", file)).await;
    let Event::Tool { text, .. } = next(&mut live).await else {
        panic!("expected patch")
    };
    assert_eq!(text.matches("after.rs").count(), 1);
    assert!(!text.contains(workspace().to_str().unwrap()));
    assert!(text.contains("+new"));
}

#[tokio::test]
async fn file_move_rejects_a_revision_after_the_approval_preview() {
    let (mut live, mut peer) = active().await;
    peer.send(item("item/started", patch("after.rs"))).await;
    let _ = next(&mut live).await;
    peer.send(
        json!({"id":9,"method":"item/fileChange/requestApproval","params":{
        "threadId":"thread","turnId":"turn","itemId":"patch","startedAtMs":1}}),
    )
    .await;
    let Event::Approval {
        key, allow: false, ..
    } = next(&mut live).await
    else {
        panic!("expected refusal")
    };
    let mut update = delta("item/fileChange/patchUpdated");
    update["params"]["changes"] = patch("changed.rs")["changes"].clone();
    peer.send(update).await;
    assert!(live.next().await.is_err());
    assert!(live.decide(key, false).await.is_err());
}

fn local_environment() -> Value {
    json!({"environmentId":"local","cwd":workspace(),"runtimeWorkspaceRoots":[workspace()]})
}

fn scope_update(thread: &str, environments: Value) -> Value {
    let mut settings = response()["result"].clone();
    settings["sandboxPolicy"] = sandbox();
    settings["environments"] = environments;
    json!({"method":"thread/settings/updated","params":{"threadId":thread,"threadSettings":settings}})
}

#[tokio::test]
async fn codex_target_rejects_ambiguous_or_changed_environments() {
    let local = local_environment();
    for environments in [
        json!([]),
        json!([local, local]),
        json!([{"environmentId":"remote","cwd":workspace(),"runtimeWorkspaceRoots":[workspace()]}]),
        json!([{"environmentId":"local","cwd":"other","runtimeWorkspaceRoots":[workspace()]}]),
        json!([{"environmentId":"local","cwd":workspace(),"runtimeWorkspaceRoots":[workspace(),"other"]}]),
    ] {
        let (mut live, mut peer) = connected();
        live.open(workspace(), "gpt", None).await.unwrap();
        let mut reply = response();
        reply["result"]["thread"]["environments"] = environments.clone();
        peer.send(reply).await;
        assert!(live.opened().await.is_err());
        assert!(live.start("never", "low").await.is_err());
        let (mut live, mut peer) = active().await;
        peer.send(scope_update("thread", environments)).await;
        peer.send(done("completed")).await;
        assert!(live.next().await.is_err());
    }
}

#[tokio::test]
async fn codex_target_checks_notifications_before_opening_or_resuming() {
    for resume in [None, Some("thread")] {
        for conflict in [false, true] {
            let (mut live, mut peer) = connected();
            live.open(workspace(), "gpt", resume).await.unwrap();
            peer.send(scope_update("elsewhere", json!([]))).await;
            let mut event = scope_update("thread", json!([local_environment()]));
            event["params"]["threadSettings"]["sandboxPolicy"]["networkAccess"] = json!(conflict);
            peer.send(event).await;
            let mut reply = response();
            reply["result"]["thread"]["environments"] = json!([local_environment()]);
            peer.send(reply).await;
            if resume.is_none() && !conflict {
                peer.send(json!({"id":11,"result":{}})).await;
            }
            assert_eq!(live.opened().await.is_err(), conflict);
            assert_eq!(live.start("check", "low").await.is_err(), conflict);
        }
    }
}

#[tokio::test]
async fn codex_target_checks_terminal_process_at_completion() {
    for (end, rejected) in [
        (json!("other"), true),
        (json!("pty"), false),
        (Value::Null, false),
    ] {
        let (mut live, mut peer) = active().await;
        peer.send(item("item/started", command("inProgress"))).await;
        let _ = next(&mut live).await;
        peer.send(json!({"method":"item/commandExecution/terminalInteraction","params":{
          "threadId":"thread","turnId":"turn","itemId":"tool","processId":"pty","stdin":"private-input"
        }})).await;
        let _ = next(&mut live).await;
        let mut result = command("completed");
        result["processId"] = end;
        peer.send(item("item/completed", result)).await;
        assert_eq!(live.next().await.is_err(), rejected);
    }
}
