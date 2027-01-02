//! Scripted peer. Does not open a native thread, run commands or contact a model.
mod changes;
mod questions;
use super::*;
use crate::infrastructure::coding::{Delivery, Input, ToolStage};
use tokio::io::{DuplexStream, duplex, split};

struct Peer {
    input: BufReader<DuplexStream>,
}

impl Peer {
    async fn receive(&mut self) -> Value {
        let mut bytes = Vec::new();
        timeout(
            Duration::from_secs(1),
            self.input.read_until(b'\n', &mut bytes),
        )
        .await
        .unwrap()
        .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn send(&mut self, frame: Value) {
        timeout(
            Duration::from_secs(1),
            self.input.get_mut().write_all(&line(frame).unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
    }
}

fn connected() -> (Live, Peer) {
    let (client, server) = duplex(65536);
    let (read, write) = split(client);
    let mut live = Live::connected(Box::new(read), Box::new(write), None);
    live.adapter.phase = Phase::Idle;
    (
        live,
        Peer {
            input: BufReader::new(server),
        },
    )
}

fn response() -> Value {
    json!({"id":3,"result":{
        "approvalPolicy":policy(),"approvalsReviewer":"user",
        "sandbox":{"type":"workspaceWrite","writableRoots":[],"excludeTmpdirEnvVar":true,"excludeSlashTmp":true,"networkAccess":false},
        "model":"gpt","modelProvider":"openai","cwd":workspace(),"runtimeWorkspaceRoots":[workspace()],
        "thread":{"id":"thread","status":{"type":"idle"},"cwd":workspace(),"modelProvider":"openai","ephemeral":false,"turns":[]}
    }})
}

fn workspace() -> &'static Path {
    if cfg!(windows) {
        Path::new(r"C:\work")
    } else {
        Path::new("/work")
    }
}

#[tokio::test]
async fn create_sends_no_prompt_and_never_accepts_more_writable_roots() {
    let (mut live, mut peer) = connected();
    live.open(workspace(), "gpt", None).await.unwrap();
    let frame = peer.receive().await;
    assert_eq!(frame["method"], "thread/start");
    assert_eq!(frame["params"]["sandbox"], "workspace-write");
    assert_eq!(
        frame["params"]["approvalPolicy"]["granular"]["sandbox_approval"],
        false
    );
    assert!(frame["params"].get("input").is_none());
    let mut invalid = response();
    invalid["result"]["sandbox"]["writableRoots"] = json!(["/private"]);
    peer.send(invalid).await;
    assert!(live.opened().await.is_err());
    assert!(live.start("never", "low").await.is_err());
}

async fn next(live: &mut Live) -> Event {
    timeout(Duration::from_secs(1), live.next())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn routed_literal_is_text_even_when_it_names_a_command() {
    let (mut live, mut peer) = ready().await;
    let message = Delivery::Message(vec![text("/compact")]);
    live.deliver(&message, "low").await.unwrap();
    let frame = peer.receive().await;
    assert_eq!(frame["method"], "turn/start");
    assert_eq!(frame["params"]["input"][0]["text"], "/compact");
}

async fn ready() -> (Live, Peer) {
    let (mut live, mut peer) = connected();
    live.open(workspace(), "gpt", Some("thread")).await.unwrap();
    let resume = peer.receive().await;
    assert_eq!(resume["method"], "thread/resume");
    assert_eq!(resume["params"]["threadId"], "thread");
    assert_eq!(resume["params"]["excludeTurns"], true);
    peer.send(response()).await;
    assert_eq!(live.opened().await.unwrap(), "thread");
    (live, peer)
}

async fn active() -> (Live, Peer) {
    let (mut live, mut peer) = ready().await;
    live.start("fix", "low").await.unwrap();
    assert!(live.start("second", "low").await.is_err());
    let start = peer.receive().await;
    assert_eq!(
        start["params"]["input"],
        json!([{"type":"text","text":"fix"}])
    );
    assert_eq!(
        start["params"]["sandboxPolicy"],
        response()["result"]["sandbox"]
    );
    let turn = json!({"id":"turn","status":"inProgress","items":[]});
    peer.send(json!({"method":"turn/started","params":{"threadId":"thread","turn":turn}}))
        .await;
    peer.send(json!({"id":4,"result":{"turn":turn}})).await;
    assert!(matches!(next(&mut live).await,Event::Started(t) if t=="turn"));
    (live, peer)
}

fn done(status: &str) -> Value {
    json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":status,"itemsView":"notLoaded","items":[]}}})
}

fn item(method: &str, item: Value) -> Value {
    json!({"method":method,"params":{"threadId":"thread","turnId":"turn","startedAtMs":1,"completedAtMs":2,"item":item}})
}

fn command(status: &str) -> Value {
    json!({"id":"tool","type":"commandExecution","status":status,"cwd":workspace(),"command":"check","commandActions":[]})
}

fn approval() -> Value {
    json!({"id":"9","method":"item/commandExecution/requestApproval","params":{"threadId":"thread","turnId":"turn",
        "environmentId":"local","itemId":"tool","startedAtMs":1,"command":"check","cwd":workspace(),"reason":"review changes",
        "availableDecisions":["accept","acceptForSession","decline"]}})
}

#[tokio::test]
async fn tool_timeline_separates_the_command_and_summary_from_partial_output() {
    let (mut live, mut peer) = active().await;
    peer.send(item("item/started", command("inProgress"))).await;
    assert!(matches!(next(&mut live).await,
        Event::Tool { ordinal: 1, stage: ToolStage::Started("Command"), text } if text.ends_with("$ check\n")));
    for delta in ["out", "put"] {
        peer.send(
            json!({"method":"item/commandExecution/outputDelta","params":{
                "threadId":"thread","turnId":"turn","itemId":"tool","delta":delta
            }}),
        )
        .await;
        assert!(matches!(next(&mut live).await,
            Event::Tool { ordinal: 1, stage: ToolStage::Output, text } if text == delta));
    }
    let mut result = command("completed");
    result["exitCode"] = json!(0);
    result["aggregatedOutput"] = json!("output");
    peer.send(item("item/completed", result)).await;
    assert!(matches!(next(&mut live).await,
        Event::Tool { ordinal: 1, stage: ToolStage::Completed(Some(0)), text } if text == "\nCommand completed · exit 0"));
}

#[tokio::test]
async fn tool_timeline_correlates_interleaved_files_and_commands_without_native_ids() {
    let (mut live, mut peer) = active().await;
    let mut file =
        json!({"id":"native-patch","type":"fileChange","status":"inProgress","changes":[]});
    peer.send(item("item/started", file.clone())).await;
    assert!(matches!(next(&mut live).await,
        Event::Tool { ordinal: 1, stage: ToolStage::Started("File change"), text } if text == "Applying file changes\n"));
    peer.send(item("item/started", command("inProgress"))).await;
    assert!(matches!(
        next(&mut live).await,
        Event::Tool {
            ordinal: 2,
            stage: ToolStage::Started("Command"),
            ..
        }
    ));
    file["status"] = json!("completed");
    file["private"] = json!("secret");
    peer.send(item("item/completed", file)).await;
    assert!(matches!(next(&mut live).await,
        Event::Tool { ordinal: 1, stage: ToolStage::Completed(None), text } if text == "File change completed"));
    let mut failed = command("failed");
    failed["exitCode"] = json!(12);
    failed["aggregatedOutput"] = json!("error\n");
    peer.send(item("item/completed", failed)).await;
    assert!(matches!(next(&mut live).await,
        Event::Tool { ordinal: 2, stage: ToolStage::Failed, text } if text == "error\nCommand failed · exit 12"));
}

#[tokio::test]
async fn tool_timeline_rejects_output_for_a_proposal_and_a_malformed_exit_code() {
    for proposal in [true, false] {
        let (mut live, mut peer) = active().await;
        if proposal {
            peer.send(approval()).await;
            assert!(matches!(next(&mut live).await, Event::Approval { .. }));
            peer.send(
                json!({"method":"item/commandExecution/outputDelta","params":{
                    "threadId":"thread","turnId":"turn","itemId":"tool","delta":"unexpected"
                }}),
            )
            .await;
        } else {
            peer.send(item("item/started", command("inProgress"))).await;
            assert!(matches!(next(&mut live).await, Event::Tool { .. }));
            let mut result = command("completed");
            result["exitCode"] = json!(i64::from(i32::MAX) + 1);
            peer.send(item("item/completed", result)).await;
        }
        assert!(
            timeout(Duration::from_secs(1), live.next())
                .await
                .unwrap()
                .is_err()
        );
        assert!(live.adapter.phase == Phase::Closed);
    }
}

async fn pending(live: &mut Live, peer: &mut Peer, request: Value, expected: bool) -> u64 {
    peer.send(item("item/started", command("inProgress"))).await;
    assert!(matches!(next(live).await, Event::Tool { text, .. } if text.contains("check")));
    peer.send(request).await;
    let Event::Approval {
        optional: None,
        key,
        detail,
        allow,
    } = next(live).await
    else {
        panic!("missing decision")
    };
    assert_eq!(allow, expected);
    assert!(detail.contains("check") && detail.contains("review changes"));
    key
}

#[tokio::test]
async fn grants_once_and_correlates_output_diff_and_terminal_text() {
    let (mut live, mut peer) = active().await;
    let key = pending(&mut live, &mut peer, approval(), true).await;
    live.decide(key, true).await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":"9","result":{"decision":"accept"}})
    );
    assert!(live.decide(key, false).await.is_err());
    peer.send(
        json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"9"}}),
    )
    .await;
    assert!(matches!(next(&mut live).await, Event::Resolved(k) if k==key));
    let mut result = command("completed");
    result["exitCode"] = json!(0);
    result["aggregatedOutput"] = json!("passed");
    peer.send(item("item/completed", result)).await;
    assert!(
        matches!(next(&mut live).await, Event::Tool { text, .. } if text == "passed\nCommand completed · exit 0")
    );
    peer.send(json!({"method":"turn/diff/updated","params":{"threadId":"thread","turnId":"turn","diff":"+ok"}})).await;
    assert!(matches!(next(&mut live).await,Event::Diff {revision:1, text:s} if s=="+ok"));
    let mut message = json!({"id":"msg","type":"agentMessage","text":""});
    peer.send(item("item/started", message.clone())).await;
    peer.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"msg","delta":"done"}})).await;
    assert!(matches!(next(&mut live).await,Event::Text(s) if s=="done"));
    message["text"] = json!("done");
    peer.send(item("item/completed", message.clone())).await;
    let mut terminal = done("completed");
    terminal["params"]["turn"]["itemsView"] = json!("summary");
    terminal["params"]["turn"]["items"] = json!([message]);
    peer.send(terminal).await;
    assert!(matches!(next(&mut live).await, Event::Completed(_)));
    assert!(live.interrupt("turn").await.is_err());
}

#[tokio::test]
async fn separate_commentary_and_final_answer() {
    let (mut live, mut peer) = active().await;
    for (id, text) in [("a", "working"), ("b", "finished")] {
        let mut message = json!({"id":id,"type":"agentMessage","text":""});
        peer.send(item("item/started", message.clone())).await;
        peer.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":id,"delta":text}})).await;
        if id == "b" {
            assert!(matches!(next(&mut live).await, Event::Text(s) if s=="\n\n"));
        }
        assert!(matches!(next(&mut live).await, Event::Text(s) if s==text));
        message["text"] = json!(text);
        peer.send(item("item/completed", message)).await;
    }
}

#[tokio::test]
async fn out_of_scope_requests_can_only_be_declined() {
    for (field, value) in [
        ("approvalId", json!("retry")),
        ("environmentId", json!("remote")),
        ("availableDecisions", json!(["decline", "acceptForSession"])),
        ("cwd", json!("/private")),
        ("command", json!("changed check")),
        ("networkApprovalContext", json!({"host":"outside"})),
        ("additionalPermissions", json!({"network":{"enabled":true}})),
    ] {
        let (mut live, mut peer) = active().await;
        let mut request = approval();
        request["params"][field] = value;
        let key = pending(&mut live, &mut peer, request, false).await;
        assert!(live.decide(key, true).await.is_err());
        live.decide(key, false).await.unwrap();
        assert_eq!(
            peer.receive().await,
            json!({"id":"9","result":{"decision":"decline"}})
        );
        assert!(live.decide(key, false).await.is_err());
    }
}

#[tokio::test]
async fn stale_withdrawn_or_disconnected_requests_never_receive_a_reply() {
    let (mut first, mut first_peer) = active().await;
    let (mut second, mut second_peer) = active().await;
    let key = pending(&mut first, &mut first_peer, approval(), true).await;
    let other = pending(&mut second, &mut second_peer, approval(), true).await;
    assert!(second.decide(key, true).await.is_err());
    first_peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"9"}})).await;
    assert!(matches!(next(&mut first).await,Event::Resolved(k) if k==key));
    assert!(first.decide(key, true).await.is_err());
    drop(second_peer);
    assert!(
        timeout(Duration::from_secs(1), second.next())
            .await
            .unwrap()
            .is_err()
    );
    assert!(second.decide(other, true).await.is_err());
}

#[tokio::test]
async fn interrupt_ack_does_not_report_a_stop_or_lose_half_a_frame() {
    for status in ["completed", "interrupted", "failed"] {
        let (mut live, mut peer) = active().await;
        assert!(live.interrupt("later").await.is_err());
        live.interrupt("turn").await.unwrap();
        assert_eq!(
            peer.receive().await,
            json!({"id":5,"method":"turn/interrupt","params":{"threadId":"thread","turnId":"turn"}})
        );
        assert!(live.interrupt("turn").await.is_err());
        peer.send(json!({"id":5,"result":{}})).await;
        let end = line(done(status)).unwrap();
        peer.input.get_mut().write_all(&end[..10]).await.unwrap();
        assert!(
            timeout(Duration::from_millis(10), live.next())
                .await
                .is_err()
        );
        peer.input.get_mut().write_all(&end[10..]).await.unwrap();
        assert!(matches!(
            (status, next(&mut live).await),
            ("completed", Event::Completed(_))
                | ("interrupted", Event::Interrupted)
                | ("failed", Event::Failed)
        ));
    }
}

#[tokio::test]
async fn resume_cannot_switch_identity_or_expand_authority() {
    for (pointer, value) in [
        ("/runtimeWorkspaceRoots", json!([workspace(), "/outside"])),
        ("/thread/id", json!("other")),
        ("/thread/cwd", json!("/private")),
        ("/cwd", json!("/private")),
        ("/thread/status/type", json!("active")),
        ("/model", json!("other")),
        ("/thread/modelProvider", json!("remote")),
        ("/approvalsReviewer", json!("guardian_subagent")),
        ("/approvalPolicy/granular/sandbox_approval", json!(true)),
        ("/sandbox/networkAccess", json!(true)),
        ("/sandbox/excludeSlashTmp", json!(false)),
        ("/sandbox/excludeTmpdirEnvVar", json!(false)),
    ] {
        let (mut live, mut peer) = connected();
        live.open(workspace(), "gpt", Some("thread")).await.unwrap();
        let mut reply = response();
        *reply["result"].pointer_mut(pointer).unwrap() = value;
        peer.send(reply).await;
        assert!(live.opened().await.is_err());
        assert!(live.start("never", "low").await.is_err());
        assert!(live.open(workspace(), "gpt", None).await.is_err());
    }
}

#[tokio::test]
async fn file_grant_shows_the_actual_change_and_never_expands_write_scope() {
    let (mut live, mut peer) = active().await;
    let mut file = json!({"id":"patch","type":"fileChange","status":"inProgress",
        "changes":[{"path":"before.rs","kind":{"type":"update","movePath":"after.rs"},"diff":"-old\n+new"}]});
    peer.send(item("item/started", file.clone())).await;
    assert!(matches!(next(&mut live).await, Event::Tool { .. }));
    peer.send(
        json!({"id":9,"method":"item/fileChange/requestApproval","params":{
        "threadId":"thread","turnId":"turn","itemId":"patch","startedAtMs":1,"grantRoot":"/other",
        "reason":"review\u{1b}change","private":"redaction-marker"}}),
    )
    .await;
    let Event::Approval {
        optional: None,
        key,
        detail,
        allow: false,
    } = next(&mut live).await
    else {
        panic!("expected denial only")
    };
    assert!(
        detail.contains("before.rs")
            && detail.contains("after.rs")
            && detail.contains("-old\n+new")
    );
    assert!(
        detail.contains("/other")
            && !detail.contains('\u{1b}')
            && !detail.contains("redaction-marker")
    );
    assert!(live.decide(key, true).await.is_err());
    live.decide(key, false).await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":9,"result":{"decision":"decline"}})
    );
    peer.send(
        json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":9}}),
    )
    .await;
    assert!(matches!(next(&mut live).await,Event::Resolved(k) if k==key));
    file["status"] = json!("declined");
    peer.send(item("item/completed", file)).await;
    assert!(matches!(next(&mut live).await,
        Event::Tool {stage: ToolStage::Failed, text, ..} if text.contains("declined")));
    peer.send(done("completed")).await;
    assert!(matches!(next(&mut live).await, Event::Completed(_)));
}

#[tokio::test]
async fn lost_or_conflicting_start_acknowledgements_do_not_send_a_second_turn() {
    for malformed in [false, true] {
        let (mut live, mut peer) = connected();
        live.open(workspace(), "gpt", None).await.unwrap();
        peer.receive().await;
        peer.send(response()).await;
        let (opened, _) = tokio::join!(live.opened(), async {
            assert_eq!(
                peer.receive().await,
                json!({"id":11,"method":"thread/name/set","params":{"threadId":"thread","name":"YiwoCode"}})
            );
            peer.send(json!({"id":11,"result":{}})).await;
        });
        opened.unwrap();
        live.start("one", "low").await.unwrap();
        assert_eq!(peer.receive().await["method"], "turn/start");
        if malformed {
            peer.send(json!({"method":"turn/started","params":{"threadId":"thread","turn":{"id":"a","status":"inProgress","items":[]}}})).await;
            peer.send(
                json!({"id":4,"result":{"turn":{"id":"b","status":"inProgress","items":[]}}}),
            )
            .await;
        } else {
            peer.input.get_mut().write_all(b"{\"id\":4,").await.unwrap();
        }
        peer.input.get_mut().shutdown().await.unwrap();
        assert!(
            timeout(Duration::from_secs(1), live.next())
                .await
                .unwrap()
                .is_err()
        );
        assert!(live.start("one", "low").await.is_err());
        assert!(live.interrupt("a").await.is_err());
        drop(live);
        assert_eq!(
            timeout(
                Duration::from_secs(1),
                peer.input.read_to_end(&mut Vec::new())
            )
            .await
            .unwrap()
            .unwrap(),
            0
        );
    }
}

#[test]
fn only_live_initialization_negotiates_granular_approval_support() {
    let mut replay = Codex::new(NonZeroU64::MIN, "0.179.0").unwrap();
    let stable: Value = serde_json::from_slice(&replay.initialize().unwrap()).unwrap();
    assert!(stable["params"].get("capabilities").is_none());
    let mut live = Live::connected(
        Box::new(tokio::io::empty()),
        Box::new(tokio::io::sink()),
        None,
    );
    let mut frame: Value = serde_json::from_slice(&live.initialize().unwrap()).unwrap();
    assert_eq!(
        frame["params"]
            .as_object_mut()
            .unwrap()
            .remove("capabilities"),
        Some(json!({"experimentalApi":true}))
    );
    assert_eq!(frame, stable);
    assert!(live.initialize().is_err());
}

#[tokio::test]
async fn cancel_as_only_native_refusal_is_previewed_and_consumed_once() {
    for allow in [true, false] {
        let (mut live, mut peer) = active().await;
        peer.send(item("item/started", command("inProgress"))).await;
        assert!(matches!(next(&mut live).await, Event::Tool { .. }));
        let mut request = approval();
        request["params"]["availableDecisions"] = json!(["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["check"]}},"cancel"]);
        peer.send(request).await;
        let Event::Approval {
            optional: None,
            key,
            detail,
            allow: true,
        } = next(&mut live).await
        else {
            panic!("missing command")
        };
        assert!(detail.contains("Declining also stops this turn."));
        live.decide(key, allow).await.unwrap();
        let decision = if allow { "accept" } else { "cancel" };
        assert_eq!(
            peer.receive().await,
            json!({"id":"9","result":{"decision":decision}})
        );
        assert!(live.decide(key, allow).await.is_err());
        peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"9"}})).await;
        assert!(matches!(next(&mut live).await,Event::Resolved(k) if k==key));
        if !allow {
            peer.send(done("interrupted")).await;
            assert!(matches!(next(&mut live).await, Event::Interrupted));
        }
    }
}

#[tokio::test]
async fn proposal_before_start_requires_exact_item_and_command_when_it_starts() {
    for conflict in [false, true] {
        let (mut live, mut peer) = active().await;
        peer.send(approval()).await;
        let Event::Approval {
            key, allow: true, ..
        } = next(&mut live).await
        else {
            panic!("expected command proposal")
        };
        live.decide(key, true).await.unwrap();
        assert_eq!(
            peer.receive().await,
            json!({"id":"9","result":{"decision":"accept"}})
        );
        peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"9"}})).await;
        assert!(matches!(next(&mut live).await,Event::Resolved(k) if k==key));
        let mut started = command("inProgress");
        if conflict {
            started["command"] = json!("different");
        }
        peer.send(item("item/started", started)).await;
        if conflict {
            assert!(
                timeout(Duration::from_secs(1), live.next())
                    .await
                    .unwrap()
                    .is_err()
            );
        } else {
            assert!(matches!(
                next(&mut live).await,
                Event::Tool {
                    ordinal: 1,
                    stage: ToolStage::Started("Command"),
                    ..
                }
            ));
            peer.send(item("item/completed", command("completed")))
                .await;
            assert!(matches!(next(&mut live).await,
                Event::Tool { ordinal: 1, stage: ToolStage::Completed(None), text } if text.contains("completed")));
            peer.send(done("completed")).await;
            assert!(matches!(next(&mut live).await, Event::Completed(_)));
        }
    }
}

#[tokio::test]
async fn proposal_identity_cannot_be_reused_by_another_item_kind() {
    let (mut live, mut peer) = active().await;
    peer.send(approval()).await;
    let Event::Approval { key, .. } = next(&mut live).await else {
        panic!("expected command proposal")
    };
    peer.send(item(
        "item/started",
        json!({"type":"reasoning","id":"tool"}),
    ))
    .await;
    peer.send(done("interrupted")).await;
    assert!(
        timeout(Duration::from_secs(1), live.next())
            .await
            .unwrap()
            .is_err()
    );
    assert!(live.decide(key, true).await.is_err());
}

#[tokio::test]
async fn unsupported_refusal_diagnostics_do_not_reveal_native_payloads() {
    let (mut live, mut peer) = active().await;
    let mut request = approval();
    request["params"]["availableDecisions"] = json!(["accept", "private marker"]);
    request["params"]["reason"] = json!("private marker");
    peer.send(request).await;
    let Err(error) = timeout(Duration::from_secs(1), live.next()).await.unwrap() else {
        panic!("missing refusal must fail")
    };
    assert!(matches!(error, Error::NoRefusal));
    assert!(!format!("{error:?} {error}").contains("private marker"));
    assert_eq!(
        failure_stage(&json!({"method":"private marker"})),
        "unsupported native request"
    );
}

#[tokio::test]
async fn paragraph_breaks_share_the_assistant_text_limit() {
    let (mut live, _peer) = active().await;
    for id in ["first", "second"] {
        let start = item(
            "item/started",
            json!({"id":id,"type":"agentMessage","text":""}),
        );
        let event = live.event(start).unwrap();
        if id == "first" {
            assert!(event.is_none());
        } else {
            assert!(matches!(event, Some(Event::Text(s)) if s == "\n\n"));
        }
        let text = "a".repeat(super::super::MAX_TEXT / 2 - 1);
        let delta = json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":id,"delta":text}});
        assert!(matches!(live.event(delta), Ok(Some(Event::Text(s))) if s == text));
        live.event(item(
            "item/completed",
            json!({"id":id,"type":"agentMessage","text":text}),
        ))
        .unwrap();
    }
    assert_eq!(live.adapter.remaining, 0);
    let third = item(
        "item/started",
        json!({"id":"third","type":"agentMessage","text":""}),
    );
    assert!(matches!(
        live.event(third),
        Err(Error::Protocol(CodexError::Limit))
    ));
}

#[tokio::test]
async fn live_thread_totals_require_a_correlated_complete_snapshot() {
    for invalidate in [true, false] {
        let (mut live, mut peer) = active().await;
        let last = json!({"inputTokens":2,"outputTokens":1,"cachedInputTokens":0,"totalTokens":3,"reasoningOutputTokens":0});
        let mut total = last.clone();
        total["inputTokens"] = json!(30);
        total["totalTokens"] = json!(31);
        let mut report = json!({"method":"thread/tokenUsage/updated","params":{"threadId":"thread","turnId":"turn","tokenUsage":{"total":total,"last":last,"modelContextWindow":200000}}});
        live.event(report.clone()).unwrap();
        assert_eq!(live.adapter.thread_usage().len(), 5);
        assert_eq!(live.window(), Some((1, Some(200000))));
        report["params"]["tokenUsage"] = json!({});
        report["params"]["turnId"] = json!("other");
        live.event(report.clone()).unwrap();
        assert_eq!(live.adapter.thread_usage().len(), 5);
        assert_eq!(live.window(), Some((1, Some(200000))));
        if invalidate {
            report["params"]["turnId"] = json!("turn");
            live.event(report).unwrap();
            assert_eq!(live.window(), Some((2, None)));
        }
        peer.send(done("completed")).await;
        let Event::Completed(totals) = next(&mut live).await else {
            panic!("missing completion")
        };
        assert_eq!(totals.is_none(), invalidate);
        if let Some(totals) = totals {
            let saved = serde_json::to_value(totals).unwrap();
            assert_eq!(saved["codex"]["total"], 31);
            assert_eq!(saved["codex"]["input"], 30);
            assert_eq!(saved["codex"].as_object().unwrap().len(), 6);
        }
        assert!(live.adapter.thread_usage().is_empty());
        assert!(live.window().is_none());
    }
}

#[tokio::test]
async fn equivalent_turn_diffs_are_snapshots_not_output_deltas() {
    let (mut live, _) = active().await;
    let diff = |text: &str| json!({"method":"turn/diff/updated","params":{"threadId":"thread","turnId":"turn","diff":text}});
    let first = diff("+first");
    assert!(live.event(first.clone()).unwrap().is_some());
    assert!(live.event(first.clone()).unwrap().is_none());
    assert!(live.event(diff("+second")).unwrap().is_some());
    assert!(matches!(
        live.event(first).unwrap(),
        Some(Event::Diff { revision: 3, .. })
    ));
}

fn text(value: &str) -> Input {
    Input::Text(Zeroizing::new(value.to_owned()))
}

#[tokio::test]
async fn multipart_turn_preserves_order_and_handles_large_native_echoes_privately() {
    let (mut live, mut peer) = ready().await;
    // A framing fixture. The attachment boundary validates actual containers.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(crate::domain::attachments::MAX_BYTES, 0xf7);
    let prompt = "Explain /compact here";
    let reference = "Project reference\n\"synthetic\"";
    let message = Delivery::Message(vec![
        text(prompt),
        text(reference),
        Input::Png(Zeroizing::new(png.clone())),
    ]);
    assert!(fits(&message));
    let (result, request) = tokio::join!(live.deliver(&message, "high"), peer.receive());
    result.unwrap();
    assert_eq!(request["method"], "turn/start");
    let params = &request["params"];
    assert_eq!(params["threadId"], "thread");
    assert_eq!(params["effort"], "high");
    assert_eq!(params["sandboxPolicy"], sandbox());
    assert_eq!(params["approvalPolicy"], policy());
    let parts = &params["input"];
    assert_eq!(parts.as_array().unwrap().len(), 3);
    assert_eq!(parts[0], json!({"type":"text","text":prompt}));
    assert_eq!(parts[1], json!({"type":"text","text":reference}));
    assert_eq!(parts[2]["type"], "image");
    assert!(
        parts[2]["url"]
            == format!(
                "data:image/png;base64,{}",
                data_encoding::BASE64.encode(&png)
            )
    );
    let turn = json!({"id":"turn","status":"inProgress","items":[]});
    peer.send(json!({"id":4,"result":{"turn":turn}})).await;
    peer.send(json!({"method":"turn/started","params":{"threadId":"thread","turn":turn}}))
        .await;
    assert!(matches!(next(&mut live).await, Event::Started(t) if t=="turn"));
    timeout(Duration::from_secs(3), async {
        let (_, event) = tokio::join!(
            async {
                for method in ["item/started", "item/completed"] {
                    let echo = item(
                        method,
                        json!({"id":"user","type":"userMessage","content":parts}),
                    );
                    let mut bytes = serde_json::to_vec(&echo).unwrap();
                    bytes.push(b'\n');
                    assert!(bytes.len() > MAX_FRAME);
                    peer.input.get_mut().write_all(&bytes).await.unwrap();
                }
                peer.send(done("completed")).await;
            },
            live.next()
        );
        assert!(matches!(event, Ok(Event::Completed(_))));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn invalid_or_oversized_parts_cannot_send_a_partial_message() {
    let (mut live, mut peer) = ready().await;
    for parts in [
        vec![],
        vec![text(" ")],
        vec![text("ask"), Input::Png(Zeroizing::new(vec![1]))],
        vec![text("ask"), text(&"\u{1b}".repeat(256 * 1024))],
        (0..18).map(|_| text("fragment")).collect(),
    ] {
        let input = Delivery::Message(parts);
        assert!(!fits(&input));
        assert!(live.deliver(&input, "high").await.is_err());
    }
    live.start("corrected", "low").await.unwrap();
    assert_eq!(
        peer.receive().await["params"]["input"],
        json!([{"type":"text","text":"corrected"}])
    );
}

async fn compact_started(response_first: bool) -> (Live, Peer) {
    let (mut live, mut peer) = ready().await;
    live.deliver(&Delivery::Compact, "low").await.unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":4,"method":"thread/compact/start","params":{"threadId":"thread"}})
    );
    let mut pair = [
        json!({"id":4,"result":{}}),
        json!({"method":"turn/started","params":{"threadId":"thread",
            "turn":{"id":"turn","status":"inProgress","items":[],"itemsView":"notLoaded"}}}),
    ];
    if !response_first {
        pair.reverse();
    }
    for frame in pair {
        peer.send(frame).await;
    }
    assert!(matches!(next(&mut live).await, Event::Started(t) if t=="turn"));
    (live, peer)
}

fn compaction(id: &str) -> Value {
    json!({"type":"contextCompaction","id":id})
}

#[tokio::test]
async fn native_compaction_requires_both_correlated_item_and_successful_turn() {
    for response_first in [true, false] {
        let (mut live, mut peer) = compact_started(response_first).await;
        peer.send(item("item/started", compaction("native"))).await;
        peer.send(item("item/completed", compaction("native")))
            .await;
        let mut end = done("completed");
        if !response_first {
            end["params"]["turn"]["itemsView"] = json!("full");
            end["params"]["turn"]["items"] = json!([compaction("native")]);
        }
        peer.send(end).await;
        assert!(matches!(next(&mut live).await, Event::Completed(None)));
        assert!(live.deliver(&Delivery::Compact, "low").await.is_err());
    }
}

#[tokio::test]
async fn unrelated_or_unverified_events_never_confirm_compaction() {
    let mut stale = item("item/completed", compaction("native"));
    stale["params"]["turnId"] = json!("previous");
    let mut other = item("item/completed", compaction("native"));
    other["params"]["threadId"] = json!("other");
    for frame in [
        stale,
        other,
        item("item/completed", compaction("other")),
        json!({"method":"thread/compacted","params":{"threadId":"thread","turnId":"turn"}}),
        item(
            "item/completed",
            json!({"id":"native","type":"userMessage","content":[]}),
        ),
        approval(),
    ] {
        let (mut live, mut peer) = compact_started(true).await;
        peer.send(item("item/started", compaction("native"))).await;
        peer.send(frame).await;
        peer.send(done("completed")).await;
        assert!(
            timeout(Duration::from_secs(1), live.next())
                .await
                .unwrap()
                .is_err()
        );
        assert!(live.adapter.phase == Phase::Closed);
    }
}

#[tokio::test]
async fn contradictory_terminal_evidence_seals_the_receiver() {
    for error in [true, false] {
        let (mut live, mut peer) = compact_started(true).await;
        peer.send(item("item/started", compaction("native"))).await;
        peer.send(item("item/completed", compaction("native")))
            .await;
        let mut end = done("completed");
        if error {
            peer.send(json!({"method":"error","params":{
                "threadId":"thread","turnId":"turn","willRetry":false
            }}))
            .await;
        } else {
            end["params"]["turn"]["itemsView"] = json!("full");
            end["params"]["turn"]["items"] = json!([compaction("other")]);
        }
        peer.send(end).await;
        assert!(
            timeout(Duration::from_secs(1), live.next())
                .await
                .unwrap()
                .is_err()
        );
        assert!(live.adapter.phase == Phase::Closed);
    }
}

#[tokio::test]
async fn compaction_refusal_interruption_and_failure_do_not_report_success_or_retry() {
    let (mut live, mut peer) = ready().await;
    live.deliver(&Delivery::Compact, "low").await.unwrap();
    peer.receive().await;
    peer.send(json!({"id":4,"error":{"code":-32601,"message":"synthetic private marker"}}))
        .await;
    assert!(matches!(next(&mut live).await, Event::Failed));
    assert!(live.deliver(&Delivery::Compact, "low").await.is_err());
    for status in ["failed", "interrupted"] {
        let (mut live, mut peer) = compact_started(true).await;
        peer.send(item("item/started", compaction("native"))).await;
        if status == "interrupted" {
            live.interrupt("turn").await.unwrap();
            assert_eq!(peer.receive().await["params"]["turnId"], "turn");
            peer.send(json!({"id":5,"result":{}})).await;
        }
        peer.send(done(status)).await;
        assert!(matches!(
            (status, next(&mut live).await),
            ("failed", Event::Failed) | ("interrupted", Event::Interrupted)
        ));
    }
}

// Observed 0.179.0 turn/interrupt while a command awaited approval.
// The matching item ended as declined before the interrupt acknowledgment,
// with no serverRequest/resolved. Only a native terminal confirms the stop.
#[tokio::test]
async fn interrupted_approval_can_end_declined_without_a_resolution() {
    for late_resolution in [false, true] {
        let (mut live, mut peer) = active().await;
        let key = pending(&mut live, &mut peer, approval(), true).await;
        live.interrupt("turn").await.unwrap();
        assert_eq!(peer.receive().await["method"], "turn/interrupt");
        assert!(live.decide(key, true).await.is_err());
        peer.send(item("item/completed", command("declined"))).await;
        assert!(
            matches!(next(&mut live).await, Event::Tool {stage:ToolStage::Failed,text,..} if text=="Command declined")
        );
        assert!(live.decide(key, false).await.is_err());
        if late_resolution {
            peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"9"}})).await;
            assert!(matches!(next(&mut live).await,Event::Resolved(k) if k==key));
        }
        peer.send(json!({"id":5,"result":{}})).await;
        peer.send(done("interrupted")).await;
        assert!(matches!(next(&mut live).await, Event::Interrupted));
    }
}

#[tokio::test]
async fn interrupted_approval_still_rejects_uncertain_or_conflicting_effects() {
    for mode in [
        "not-stopping",
        "answered",
        "changed",
        "ran",
        "output",
        "success",
        "lost",
    ] {
        let (mut live, mut peer) = active().await;
        let key = pending(&mut live, &mut peer, approval(), true).await;
        if mode == "answered" {
            live.decide(key, true).await.unwrap();
            assert_eq!(peer.receive().await["result"]["decision"], "accept");
        }
        if mode != "not-stopping" {
            live.interrupt("turn").await.unwrap();
            assert_eq!(peer.receive().await["method"], "turn/interrupt");
        }
        let mut result = command("declined");
        match mode {
            "changed" => result["command"] = json!("different"),
            "ran" => result["status"] = json!("completed"),
            "output" => result["aggregatedOutput"] = json!("ran"),
            _ => {}
        }
        peer.send(item("item/completed", result)).await;
        if matches!(mode, "success" | "lost") {
            assert!(matches!(
                next(&mut live).await,
                Event::Tool {
                    stage: ToolStage::Failed,
                    ..
                }
            ));
            peer.send(json!({"id":5,"result":{}})).await;
            if mode == "success" {
                peer.send(done("completed")).await;
            }
        }
        drop(peer);
        assert!(
            timeout(Duration::from_secs(1), live.next())
                .await
                .unwrap()
                .is_err()
        );
        assert!(live.decide(key, true).await.is_err());
    }
}

#[tokio::test]
async fn reasoning_boundaries_only_expose_activity() {
    use crate::domain::display::thinking::Signal;
    let (mut live, mut peer) = active().await;
    let value = json!({"type":"reasoning","id":"r","content":["hidden"]});
    peer.send(item("item/started", value.clone())).await;
    assert!(matches!(
        next(&mut live).await,
        Event::Thinking(Signal::Start)
    ));
    peer.send(item("item/completed", value)).await;
    assert!(matches!(
        next(&mut live).await,
        Event::Thinking(Signal::End)
    ));
}

#[tokio::test]
async fn codex_native_operations_bind_only_this_thread_and_never_forward_raw_results() {
    let (mut live, mut peer) = ready().await;
    let op = Delivery::Codex {
        argument: "search alpha".into(),
        operation: "rpc-one".into(),
    };
    live.deliver(&op, "low").await.unwrap();
    let request = peer.receive().await;
    assert_eq!(
        request,
        json!({"id":4,"method":"thread/searchOccurrences","params":{"threadId":"thread","searchTerm":"alpha","limit":12}})
    );
    peer.send(json!({"id":4,"result":{"data":[{"snippet":"alpha","threadId":"private marker"}],"extra":"private marker"}})).await;
    assert!(matches!(next(&mut live).await,Event::Started(id) if id=="rpc-one"));
    assert!(
        matches!(next(&mut live).await,Event::Text(s) if s.ends_with("alpha")&&!s.contains("private"))
    );
    assert!(matches!(next(&mut live).await, Event::Completed(None)));
}

#[tokio::test]
async fn codex_inline_review_needs_the_same_thread_and_completed_review_text() {
    for thread in ["other", "thread"] {
        let (mut live, mut peer) = ready().await;
        let op = Delivery::Codex {
            argument: "review".into(),
            operation: "rpc-two".into(),
        };
        live.deliver(&op, "low").await.unwrap();
        let request = peer.receive().await;
        assert_eq!(request["params"]["target"]["type"], "uncommittedChanges");
        peer.send(json!({"id":4,"result":{"reviewThreadId":thread,"turn":{"id":"root","status":"inProgress"}}})).await;
        if thread == "other" {
            assert!(live.next().await.is_err());
            continue;
        }
        assert!(matches!(next(&mut live).await,Event::Started(id) if id=="root"));
        peer.send(json!({"method":"turn/started","params":{"threadId":"thread","turn":{"rootTurnId":"root","id":"worker","status":"inProgress"}}})).await;
        peer.send(json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"root","items":[{"type":"agentMessage","text":"unconfirmed"}],"status":"completed"}}})).await;
        assert!(live.next().await.is_err());
    }
}

#[tokio::test]
async fn codex_steer_waits_for_receipt_and_bound_echo_in_either_order() {
    use crate::application::login::follow_up::{Key, LiveAction, Submission};
    for (ack_first, mismatch) in [(false, false), (true, false), (true, true)] {
        let (mut live, mut peer) = active().await;
        let key = Key {
            turn: "platform".into(),
            attempt: "attempt".into(),
            generation: 3,
        };
        live.steer(
            LiveAction::Steer,
            Submission {
                key: key.clone(),
                text: Zeroizing::new("guide".into()),
            },
        )
        .await
        .unwrap();
        let req = peer.receive().await;
        assert_eq!(req["method"], "turn/steer");
        assert_eq!(req["params"]["expectedTurnId"], "turn");
        assert_eq!(req["params"]["threadId"], "thread");
        assert_eq!(req["params"]["clientUserMessageId"], "attempt");
        assert!(!live.accepts_input());
        let ack = json!({"id":12,"result":{"turnId":"turn"}});
        if ack_first {
            peer.send(ack.clone()).await;
        }
        let item = json!({"type":"userMessage","id":"new","clientId":if mismatch{"other"}else{"attempt"},"content":[{"type":"text","text":"guide"}]});
        for method in ["item/started", "item/completed"] {
            peer.send(json!({"method":method,"params":{"threadId":"thread","turnId":"turn","item":item,"startedAtMs":1,"completedAtMs":2}})).await;
        }
        if !ack_first {
            peer.send(ack).await;
        }
        if mismatch {
            assert!(live.next().await.is_err());
        } else {
            assert!(matches!(next(&mut live).await,Event::Consumed(k,LiveAction::Steer) if k==key));
        }
    }
}

#[tokio::test]
async fn codex_operation_refusal_names_the_action_without_forwarding_diagnostics() {
    for (code, reason) in [
        (-32601, "method unavailable"),
        (-32602, "arguments refused"),
        (-32600, "Operation refused"),
    ] {
        let (mut live, mut peer) = ready().await;
        live.deliver(
            &Delivery::Codex {
                argument: "modes".into(),
                operation: "rpc-check".into(),
            },
            "low",
        )
        .await
        .unwrap();
        assert_eq!(peer.receive().await["method"], "collaborationMode/list");
        peer.send(json!({"id":4,"error":{"code":code,"message":"private marker"}}))
            .await;
        assert!(matches!(next(&mut live).await, Event::Started(_)));
        assert!(
            matches!(next(&mut live).await, Event::Text(s) if s.contains("/modes") && s.contains(reason) && s.contains("/status") && !s.contains("private"))
        );
        assert!(matches!(next(&mut live).await, Event::Failed));
    }
}

#[tokio::test]
async fn codex_hook_projection_reports_counts_without_commands_or_paths() {
    let (mut live, mut peer) = ready().await;
    live.deliver(
        &Delivery::Codex {
            argument: "hooks".into(),
            operation: "rpc-hooks".into(),
        },
        "low",
    )
    .await
    .unwrap();
    assert_eq!(peer.receive().await["method"], "hooks/list");
    peer.send(json!({"id":4,"result":{"data":[{"hooks":[{"eventName":"preToolUse","enabled":false,"trustStatus":"untrusted","command":"private marker","sourcePath":"private path"}],"errors":[{"message":"private error"}]}]}})).await;
    assert!(matches!(next(&mut live).await, Event::Started(_)));
    assert!(
        matches!(next(&mut live).await, Event::Text(s) if s == "Codex · 1 hooks · preToolUse (disabled, untrusted) · 1 errors")
    );
    assert!(matches!(next(&mut live).await, Event::Completed(None)));
}

#[tokio::test]
async fn codex_session_model_requires_the_empty_native_acknowledgement() {
    for accepted in [false, true] {
        let (mut live, mut peer) = ready().await;
        live.deliver(
            &Delivery::Codex {
                argument: "session-model local-next high".into(),
                operation: "rpc-model".into(),
            },
            "low",
        )
        .await
        .unwrap();
        assert_eq!(
            peer.receive().await,
            json!({"id":4,"method":"thread/settings/update","params":{"threadId":"thread","model":"local-next","effort":"high"}})
        );
        let result = if accepted {
            json!({})
        } else {
            json!({"model":"different"})
        };
        peer.send(json!({"id":4,"result":result})).await;
        if !accepted {
            assert!(live.next().await.is_err());
            continue;
        }
        assert!(matches!(next(&mut live).await, Event::Started(_)));
        assert!(matches!(next(&mut live).await,Event::Text(s) if s.contains("local-next · high")));
        assert!(matches!(next(&mut live).await, Event::Completed(None)));
        assert_eq!(
            live.model_change(),
            Some(&("local-next".into(), "high".into()))
        );
    }
}

#[tokio::test]
async fn live_usage_advances_without_capacity_changes() {
    let (mut live, _peer) = active().await;
    let usage = |output: u64| {
        let tokens = json!({"inputTokens":2,"outputTokens":output,"cachedInputTokens":0,"totalTokens":output+2,"reasoningOutputTokens":0});
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":"thread","turnId":"turn","tokenUsage":{"total":tokens,"last":tokens}}})
    };
    live.event(usage(1)).unwrap();
    assert_eq!(live.window(), Some((1, None)));
    assert_eq!(live.live_usage().len(), 5);
    live.event(usage(1)).unwrap();
    assert_eq!(live.window(), Some((1, None)));
    tokio::time::sleep(Duration::from_millis(3)).await;
    live.event(usage(4)).unwrap();
    assert!(
        live.live_usage()
            .iter()
            .any(|item| item.key == "rate.elapsed")
    );
    assert_eq!(live.window(), Some((2, None)));
    live.event(usage(2)).unwrap();
    assert!(live.live_usage().is_empty());
    assert_eq!(live.window(), Some((3, None)));

    live.event(usage(6)).unwrap();
    assert_eq!(live.live_usage().len(), 5);
    let mut invalid = usage(7);
    invalid["params"]["tokenUsage"]["total"]["cacheWriteInputTokens"] =
        json!(9_007_199_254_740_993_u64);
    live.event(invalid).unwrap();
    assert!(live.live_usage().is_empty());
    assert_eq!(live.window(), Some((5, None)));
    live.event(usage(8)).unwrap();
    assert_eq!(live.window(), Some((6, None)));
    assert_eq!(live.live_usage().len(), 5);
}
