//! In-memory ACP v1 fixture peers decode actual outbound JSON-RPC frames.
use super::*;
use serde_json::json;

const ALL: AcpFeatures = AcpFeatures {
    history: true,
    embedded: true,
    permission: true,
    cancel: true,
    context: false,
};
const GRANT: AcpAccess<'static> = AcpAccess {
    scope: "project/account/profile/user",
    control: true,
    session: None,
    features: ALL,
};
const ACTIVE: AcpAccess<'static> = AcpAccess {
    session: Some("s"),
    ..GRANT
};
fn launcher(path: &str) -> AcpLauncher<'_> {
    AcpLauncher {
        program: path,
        argv: &["--stdio"],
        cwd: path,
        environment: "profile-env",
    }
}
fn new(features: AcpFeatures) -> Acp {
    let root = std::env::current_dir().unwrap();
    let spec = launcher(root.to_str().unwrap());
    Acp::new(NonZeroU64::MIN, spec, spec, features, GRANT).unwrap()
}
fn send(a: &mut Acp, grant: AcpAccess<'_>, mut frame: Value) -> Result<Option<AcpEvent>> {
    frame["jsonrpc"] = json!("2.0");
    a.receive(1, grant, format!("{frame}\n").as_bytes())
}
fn decode(bytes: &[u8]) -> Value {
    assert!(bytes.ends_with(b"\n"));
    let value: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(value["jsonrpc"], "2.0");
    value
}
struct Peer {
    rich: bool,
}
impl Peer {
    fn handshake(&self, a: &mut Acp) -> AcpFeatures {
        let init = decode(&a.initialize(GRANT).unwrap());
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["clientCapabilities"], json!({}));
        let caps = if self.rich {
            json!({"loadSession":true,"promptCapabilities":{"embeddedContext":true,"image":true}})
        } else {
            json!({})
        };
        let response =
            json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":caps}});
        let Some(AcpEvent::Negotiated(features)) = send(a, GRANT, response).unwrap() else {
            panic!("handshake")
        };
        features
    }
    fn start(&self, a: &mut Acp) {
        let open = decode(&a.open(GRANT).unwrap());
        assert_eq!(open["method"], "session/new");
        assert_eq!(open["params"]["mcpServers"], json!([]));
        let response = json!({"id":open["id"],"result":{"sessionId":"s"}});
        assert!(
            matches!(send(a,GRANT,response).unwrap(),Some(AcpEvent::Ready{session,..}) if session=="s")
        );
    }
    fn prompt(&self, a: &mut Acp) -> Value {
        let prompt = decode(
            &a.prompt(ACTIVE, "text", self.rich.then_some("selected"))
                .unwrap(),
        );
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["sessionId"], "s");
        assert_eq!(
            prompt["params"]["prompt"][0],
            json!({"type":"text","text":"text"})
        );
        if self.rich {
            assert_eq!(
                prompt["params"]["prompt"][1]["resource"]["text"],
                "selected"
            )
        }
        prompt["id"].clone()
    }
}
fn update(text: &str) -> Value {
    json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"message","content":{"type":"text","text":text}}}})
}
fn permission() -> Value {
    json!({"id":7,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"toolCallId":"tool","title":"private"},"options":[{"name":"Yes","kind":"allow_once","optionId":"approve"},{"name":"No","kind":"reject_once","optionId":"no"}]}})
}
fn terminal(id: Value, reason: &str) -> Value {
    json!({"id":id,"result":{"stopReason":reason}})
}

#[test]
fn basic_peer_trims_history_and_content_and_waits_for_cancel() {
    let peer = Peer { rich: false };
    let mut a = new(AcpFeatures {
        cancel: true,
        ..Default::default()
    });
    let caps = peer.handshake(&mut a);
    assert!(caps.cancel && !caps.permission && !caps.history && !caps.embedded);
    assert!(a.open(ACTIVE).is_err());
    peer.start(&mut a);
    assert!(a.prompt(ACTIVE, "text", Some("private")).is_err());
    let id = peer.prompt(&mut a);
    assert!(matches!(send(&mut a,ACTIVE,update("ok")).unwrap(),Some(AcpEvent::Text(t)) if t=="ok"));
    for v in [
        permission(),
        json!({"id":8,"method":"fs/read_text_file","params":{"path":"/outside/private","sessionId":"s"}}),
        json!({"id":9,"method":"terminal/create","params":{"command":"private"}}),
    ] {
        let Some(AcpEvent::Reply(bytes)) = send(&mut a, ACTIVE, v.clone()).unwrap() else {
            panic!("missing denial")
        };
        let reply = decode(&bytes);
        assert_eq!(reply["id"], v["id"]);
        assert_eq!(reply["error"]["code"], -32601);
        assert!(!reply.to_string().contains("private"));
    }
    let cancel = decode(&a.cancel(ACTIVE).unwrap());
    assert_eq!(
        cancel,
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s"}})
    );
    assert!(a.cancel(ACTIVE).is_err());
    assert!(!a.settled());
    assert!(matches!(
        send(&mut a, ACTIVE, terminal(id, "cancelled")).unwrap(),
        Some(AcpEvent::Interrupted)
    ));
    assert!(a.settled());
}

#[test]
fn rich_peer_loads_history_and_can_only_answer_original_rejection() {
    let peer = Peer { rich: true };
    let mut a = new(ALL);
    let caps = peer.handshake(&mut a);
    assert!(caps.history && caps.embedded && caps.permission);
    let load = decode(&a.open(ACTIVE).unwrap());
    assert_eq!(load["method"], "session/load");
    assert_eq!(load["params"]["sessionId"], "s");
    for text in ["hist", "ory"] {
        assert!(send(&mut a, ACTIVE, update(text)).unwrap().is_none());
    }
    let Some(AcpEvent::Ready { session, history }) =
        send(&mut a, ACTIVE, json!({"id":load["id"],"result":{}})).unwrap()
    else {
        panic!("expected history")
    };
    assert_eq!(session, "s");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, "message");
    assert_eq!(history[0].text, "history");
    let id = peer.prompt(&mut a);
    let Some(AcpEvent::Permission(ticket)) = send(&mut a, ACTIVE, permission()).unwrap() else {
        panic!("expected decision")
    };
    let reply = decode(&a.reject(ACTIVE, &ticket).unwrap());
    assert_eq!(
        reply,
        json!({"jsonrpc":"2.0","id":7,"result":{"outcome":{"outcome":"selected","optionId":"no"}}})
    );
    assert!(a.reject(ACTIVE, &ticket).is_err());
    assert!(matches!(
        send(&mut a, ACTIVE, terminal(id, "end_turn")).unwrap(),
        Some(AcpEvent::Completed)
    ));
}

#[test]
fn no_unapproved_launcher_or_workspace_escalation() {
    let root = std::env::current_dir().unwrap();
    let spec = launcher(root.to_str().unwrap());
    for requested in [
        AcpLauncher {
            program: "relative",
            ..spec
        },
        AcpLauncher {
            argv: &["other"],
            ..spec
        },
        AcpLauncher {
            environment: "other",
            ..spec
        },
        AcpLauncher { cwd: "..", ..spec },
    ] {
        assert!(Acp::new(NonZeroU64::MIN, spec, requested, ALL, GRANT).is_err());
    }
    let mut a = new(ALL);
    let peer = Peer { rich: true };
    peer.handshake(&mut a);
    let limited = AcpAccess {
        features: Default::default(),
        ..ACTIVE
    };
    assert!(a.open(limited).is_err());
    peer.start(&mut a);
    assert!(a.prompt(limited, "text", Some("secret")).is_err());
    peer.prompt(&mut a);
    assert!(a.cancel(limited).is_err());
    let Some(AcpEvent::Permission(ticket)) = send(&mut a, ACTIVE, permission()).unwrap() else {
        panic!("expected decision")
    };
    assert!(a.reject(limited, &ticket).is_err());
    a.close();
    assert!(a.reject(ACTIVE, &ticket).is_err());
    assert!(!a.settled());
}

fn running() -> Acp {
    let mut a = new(ALL);
    let peer = Peer { rich: true };
    peer.handshake(&mut a);
    peer.start(&mut a);
    peer.prompt(&mut a);
    a
}
fn pending(a: &mut Acp) -> AcpPermission {
    let Some(AcpEvent::Permission(ticket)) = send(a, ACTIVE, permission()).unwrap() else {
        panic!("missing permission")
    };
    ticket
}

#[test]
fn cancel_answers_pending_and_late_callbacks_without_grants() {
    let mut a = running();
    let ticket = pending(&mut a);
    let bytes = a.cancel(ACTIVE).unwrap();
    let lines: Vec<_> = bytes.split_inclusive(|b| *b == b'\n').map(decode).collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["method"], "session/cancel");
    assert_eq!(
        lines[1],
        json!({"jsonrpc":"2.0","id":7,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    assert!(a.reject(ACTIVE, &ticket).is_err());
    let mut late = permission();
    late["id"] = json!("7");
    let Some(AcpEvent::Reply(reply)) = send(&mut a, ACTIVE, late).unwrap() else {
        panic!("expected cancellation")
    };
    assert_eq!(decode(&reply)["id"], "7");
    assert_eq!(decode(&reply)["result"]["outcome"]["outcome"], "cancelled");
    assert!(send(&mut a, ACTIVE, terminal(json!(3), "end_turn")).is_err());
    assert!(!a.settled());
}

#[test]
fn duplicate_options_stale_tickets_and_cross_session_callbacks_fail() {
    let mut a = running();
    let mut b = running();
    let first = pending(&mut a);
    let second = pending(&mut b);
    assert!(b.reject(ACTIVE, &first).is_err());
    b.reject(ACTIVE, &second).unwrap();
    assert!(send(&mut b, ACTIVE, permission()).is_err());
    assert!(send(&mut a, ACTIVE, terminal(json!(3), "end_turn")).is_err());
    assert!(a.reject(ACTIVE, &first).is_err());
    for foreign in [true, false] {
        let mut a = running();
        let mut v = permission();
        if foreign {
            v["params"]["sessionId"] = json!("other")
        } else {
            v["params"]["options"][1]["optionId"] = json!("approve")
        }
        assert!(send(&mut a, ACTIVE, v).is_err());
        assert!(!a.settled());
    }
    let mut a = running();
    let mut v = permission();
    v["params"]["options"].as_array_mut().unwrap().pop();
    let Some(AcpEvent::Permission(ticket)) = send(&mut a, ACTIVE, v).unwrap() else {
        panic!("missing ticket")
    };
    assert_eq!(
        decode(&a.reject(ACTIVE, &ticket).unwrap())["result"]["outcome"]["outcome"],
        "cancelled"
    );
}

#[test]
fn revoked_access_invalidates_history_stream_and_permissions() {
    let revoked = AcpAccess {
        control: false,
        ..ACTIVE
    };
    let mut a = new(ALL);
    Peer { rich: true }.handshake(&mut a);
    a.open(ACTIVE).unwrap();
    send(&mut a, ACTIVE, update("private")).unwrap();
    let limited = AcpAccess {
        features: Default::default(),
        ..ACTIVE
    };
    let response = json!({"id":2,"result":{}});
    assert!(send(&mut a, limited, response.clone()).is_err());
    assert!(a.history.is_empty());
    assert!(send(&mut a, ACTIVE, response).is_err());
    for invalid in [
        revoked,
        AcpAccess {
            scope: "other",
            ..ACTIVE
        },
        AcpAccess {
            session: Some("other"),
            ..ACTIVE
        },
    ] {
        let mut a = running();
        let t = pending(&mut a);
        assert!(a.reject(invalid, &t).is_err());
        assert!(a.cancel(invalid).is_err());
        assert!(send(&mut a, invalid, update("private")).is_err());
        assert!(a.reject(ACTIVE, &t).is_err());
    }
}

#[test]
fn malformed_input_never_upgrades_or_survives_loss() {
    for response in [
        json!({"id":1,"result":{"protocolVersion":2}}),
        json!({"id":2,"result":{"protocolVersion":1}}),
        json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":"yes"}}}),
    ] {
        let mut a = new(ALL);
        a.initialize(GRANT).unwrap();
        assert!(send(&mut a, GRANT, response).is_err());
        assert!(a.open(GRANT).is_err());
    }
    let mut a = running();
    let t = pending(&mut a);
    assert!(a.receive(2, ACTIVE, b"{}\n").is_err());
    assert!(a.reject(ACTIVE, &t).is_err());
    for bytes in [
        vec![0; MAX_FRAME + 1],
        b"{\"jsonrpc\":\"2.0\",\"method\":\"future\",\"\\u006dethod\":\"other\"}\n".to_vec(),
    ] {
        let mut a = running();
        assert!(a.receive(1, ACTIVE, &bytes).is_err());
        assert!(!a.settled());
    }
}

#[test]
fn startup_text_is_not_turn_output() {
    let mut a = new(ALL);
    let peer = Peer { rich: true };
    peer.handshake(&mut a);
    peer.start(&mut a);
    assert!(
        send(&mut a, ACTIVE, update("private startup"))
            .unwrap()
            .is_none()
    );
    let request = peer.prompt(&mut a);
    assert!(matches!(
        send(&mut a, ACTIVE, terminal(request, "end_turn")).unwrap(),
        Some(AcpEvent::Completed)
    ));
}

#[test]
fn auth_guidance_requires_the_active_open_request_and_redacts_peer_errors() {
    for id in [2, 44] {
        let mut a = new(ALL);
        Peer { rich: true }.handshake(&mut a);
        a.open(GRANT).unwrap();
        let error =
            json!({"id":id,"error":{"code":-32000,"message":"private","data":{"token":"private"}}});
        let Err(e) = send(&mut a, GRANT, error) else {
            panic!("expected an error")
        };
        assert!(!format!("{e:?}").contains("private"));
        assert_eq!(e.to_string().contains("sign in"), id == 2);
        assert!(a.open(GRANT).is_err());
    }
}

fn annotated(text: &str, audience: Value) -> Value {
    let mut v = update(text);
    v["params"]["update"]["content"]["annotations"] = json!({"audience":audience});
    v
}

#[test]
fn text_visibility_applies_before_live_output_and_replay() {
    let mut live = running();
    let mut history = new(ALL);
    Peer { rich: true }.handshake(&mut history);
    history.open(ACTIVE).unwrap();
    for audience in [json!(["assistant"]), json!([])] {
        let marker = annotated("private", audience);
        assert!(send(&mut live, ACTIVE, marker.clone()).unwrap().is_none());
        assert!(send(&mut history, ACTIVE, marker).unwrap().is_none());
        assert!(history.history.is_empty());
    }
    for audience in [json!(["user"]), json!(["assistant", "user"])] {
        let shown = annotated("shown", audience);
        assert!(
            matches!(send(&mut live,ACTIVE,shown.clone()).unwrap(),Some(AcpEvent::Text(s)) if s=="shown")
        );
        assert!(send(&mut history, ACTIVE, shown).unwrap().is_none());
    }
    let Some(AcpEvent::Ready { history, .. }) =
        send(&mut history, ACTIVE, json!({"id":2,"result":{}})).unwrap()
    else {
        panic!("expected authorized history")
    };
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, "shownshown");
}

#[test]
fn malformed_visibility_invalidates_live_and_staged_output() {
    for invalid in [
        json!("user"),
        json!(["user", "unknown"]),
        json!([false]),
        json!(["user", null]),
    ] {
        let mut live = running();
        let mut history = new(ALL);
        Peer { rich: true }.handshake(&mut history);
        history.open(ACTIVE).unwrap();
        send(&mut history, ACTIVE, update("staged")).unwrap();
        let bad = annotated("private", invalid);
        assert!(send(&mut live, ACTIVE, bad.clone()).is_err());
        assert!(send(&mut history, ACTIVE, bad).is_err());
        assert!(history.history.is_empty());
        assert!(send(&mut history, ACTIVE, json!({"id":2,"result":{}})).is_err());
    }
}

#[test]
fn resident_acp_continuation_rejects_stale_responses() {
    let peer = Peer { rich: false };
    let mut a = new(ALL);
    peer.handshake(&mut a);
    peer.start(&mut a);
    let first = peer.prompt(&mut a);
    assert!(matches!(
        send(&mut a, ACTIVE, terminal(first.clone(), "end_turn")).unwrap(),
        Some(AcpEvent::Completed)
    ));
    let other = AcpAccess {
        session: Some("other"),
        ..ACTIVE
    };
    assert!(a.prompt(other, "next", None).is_err());
    let next = peer.prompt(&mut a);
    assert_ne!(first, next);
    assert!(send(&mut a, ACTIVE, terminal(first, "end_turn")).is_err());
    assert!(a.prompt(ACTIVE, "again", None).is_err());
}

#[test]
fn closed_acp_session_cannot_start_another_prompt() {
    let peer = Peer { rich: false };
    let mut a = new(ALL);
    peer.handshake(&mut a);
    peer.start(&mut a);
    let first = peer.prompt(&mut a);
    send(&mut a, ACTIVE, terminal(first, "end_turn")).unwrap();
    a.close();
    assert!(a.prompt(ACTIVE, "next", None).is_err());
}

#[test]
fn thinking_respects_chunk_audience_and_never_enters_messages() {
    let mut a = running();
    let mut value = update("visible");
    value["params"]["update"]["sessionUpdate"] = json!("agent_thought_chunk");
    value["params"]["update"]["content"]["annotations"] = json!({"audience":["assistant"]});
    assert!(send(&mut a, ACTIVE, value.clone()).unwrap().is_none());
    assert!(a.thought.is_none());
    value["params"]["update"]["content"]["annotations"] = json!({"audience":["user"]});
    assert!(send(&mut a, ACTIVE, value).unwrap().is_none());
    assert_eq!(a.thought.unwrap().as_str(), "visible");
}

#[test]
fn restore_requires_complete_original_history_even_without_message_ids() {
    let begin = || {
        let mut rpc = new(ALL);
        Peer { rich: true }.handshake(&mut rpc);
        let request = decode(
            &rpc.restore(ACTIVE, vec!["first".into(), "reply".into()])
                .unwrap(),
        );
        assert_eq!(request["method"], "session/load");
        assert_eq!(
            request["params"],
            json!({"sessionId":"s","cwd":rpc.cwd,"mcpServers":[]})
        );
        rpc
    };
    let message = |role, text| json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":role,"content":{"type":"text","text":text}}}});
    let first = message("user_message_chunk", "first");
    let reply = message("agent_message_chunk", "reply");
    let done = json!({"id":2,"result":{}});
    for bad in [
        done.clone(),
        first.clone(),
        message("agent_message_chunk", "other"),
        annotated("reply", json!(["assistant"])),
        permission(),
    ] {
        let mut rpc = begin();
        send(&mut rpc, ACTIVE, first.clone()).unwrap();
        assert!(send(&mut rpc, ACTIVE, bad).is_err());
        assert!(rpc.prompt(ACTIVE, "new", None).is_err());
    }
    for bad in [
        reply.clone(),
        json!({"id":2,"result":{"sessionId":"different"}}),
    ] {
        let mut rpc = begin();
        send(&mut rpc, ACTIVE, first.clone()).unwrap();
        send(&mut rpc, ACTIVE, reply.clone()).unwrap();
        assert!(send(&mut rpc, ACTIVE, bad).is_err());
    }
    let mut rpc = begin();
    send(&mut rpc, ACTIVE, first).unwrap();
    send(&mut rpc, ACTIVE, reply).unwrap();
    assert!(
        matches!(send(&mut rpc,ACTIVE,done).unwrap(),Some(AcpEvent::Ready{session,history}) if session=="s" && history.is_empty())
    );
    assert_eq!(
        decode(&rpc.prompt(ACTIVE, "new", None).unwrap())["params"]["sessionId"],
        "s"
    );
}

#[test]
fn restore_joins_only_contiguous_fragments_with_a_unique_id() {
    let begin = || {
        let mut rpc = new(ALL);
        Peer { rich: true }.handshake(&mut rpc);
        rpc.restore(ACTIVE, vec!["first".into(), "reply".into()])
            .unwrap();
        let mut prompt = update("first");
        prompt["params"]["update"]["sessionUpdate"] = json!("user_message_chunk");
        prompt["params"]["update"]["messageId"] = json!("user");
        send(&mut rpc, ACTIVE, prompt).unwrap();
        rpc
    };
    let mut rpc = begin();
    send(&mut rpc, ACTIVE, update("re")).unwrap();
    send(&mut rpc, ACTIVE, update("ply")).unwrap();
    assert!(matches!(
        send(&mut rpc, ACTIVE, json!({"id":2,"result":{}})).unwrap(),
        Some(AcpEvent::Ready { .. })
    ));
    for id in ["user", "other"] {
        let mut rpc = begin();
        if id == "other" {
            send(&mut rpc, ACTIVE, update("re")).unwrap();
        }
        let mut item = update(if id == "user" { "reply" } else { "ply" });
        item["params"]["update"]["messageId"] = json!(id);
        assert!(send(&mut rpc, ACTIVE, item).is_err());
    }
}

#[test]
fn acp_tool_outcomes_are_scoped_correlated_and_never_authorize_callbacks() {
    use crate::infrastructure::coding::ToolStage;
    let peer = Peer { rich: false };
    let begin = || {
        let mut a = new(ALL);
        peer.handshake(&mut a);
        peer.start(&mut a);
        let request = peer.prompt(&mut a);
        (a, request)
    };
    let frame = |event: &str, key: &str, status: &str| {
        json!({
            "method":"session/update","params":{"sessionId":"s","update":{
                "sessionUpdate":event, "toolCallId":key, "status":status,
                "title":"private", "kind":"read","rawOutput":"private"
            }}
        })
    };
    let first = frame("tool_call", "a", "in_progress");
    let done = frame("tool_call_update", "a", "completed");
    let (mut a, request) = begin();
    send(&mut a, ACTIVE, first.clone()).unwrap();
    assert!(matches!(
        a.tools.event.take(),
        Some((1, ToolStage::Started("ACP read")))
    ));
    send(&mut a, ACTIVE, frame("tool_call", "b", "failed")).unwrap();
    assert!(matches!(
        a.tools.event.take(),
        Some((2, ToolStage::FailedSnapshot("ACP read")))
    ));
    send(&mut a, ACTIVE, done.clone()).unwrap();
    assert!(matches!(
        a.tools.event.take(),
        Some((1, ToolStage::Completed(None)))
    ));
    assert!(matches!(
        send(&mut a, ACTIVE, terminal(request, "end_turn")).unwrap(),
        Some(AcpEvent::Completed)
    ));
    peer.prompt(&mut a);
    assert!(send(&mut a, ACTIVE, done.clone()).is_err());

    let (mut waiting, request) = begin();
    send(
        &mut waiting,
        ACTIVE,
        frame("tool_call", "tool", "in_progress"),
    )
    .unwrap();
    waiting.tools.event.take();
    send(
        &mut waiting,
        ACTIVE,
        frame("tool_call_update", "tool", "pending"),
    )
    .unwrap();
    assert!(waiting.tools.event.is_none());
    let ticket = pending(&mut waiting);
    let response = waiting.reject(ACTIVE, &ticket).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&response).unwrap()["result"]["outcome"]["optionId"],
        "no"
    );
    send(
        &mut waiting,
        ACTIVE,
        frame("tool_call_update", "tool", "in_progress"),
    )
    .unwrap();
    send(
        &mut waiting,
        ACTIVE,
        frame("tool_call_update", "tool", "failed"),
    )
    .unwrap();
    assert!(matches!(
        waiting.tools.event.take(),
        Some((1, ToolStage::Failed))
    ));
    assert!(matches!(
        send(&mut waiting, ACTIVE, terminal(request, "end_turn")).unwrap(),
        Some(AcpEvent::Completed)
    ));

    for bad in [
        first.clone(),
        frame("tool_call_update", "b", "completed"),
        frame("tool_call_update", "a", "unknown"),
    ] {
        let (mut a, _) = begin();
        send(&mut a, ACTIVE, first.clone()).unwrap();
        assert!(send(&mut a, ACTIVE, bad).is_err());
        assert!(!a.settled());
    }
    let (mut a, request) = begin();
    send(&mut a, ACTIVE, first).unwrap();
    assert!(send(&mut a, ACTIVE, terminal(request, "end_turn")).is_err());
}

#[test]
fn acp_config_updates_cannot_retarget_a_live_session() {
    for (model, options, allowed) in [
        (
            ModelExpectation::NoModel,
            json!([{"id":"model","currentValue":"x"}]),
            false,
        ),
        (
            ModelExpectation::NoModel,
            json!([{"id":"choice","category":"model","currentValue":"x"}]),
            false,
        ),
        (
            ModelExpectation::NoModel,
            json!([{"id":"mode","currentValue":"plan"}]),
            true,
        ),
        (
            ModelExpectation::Named("x".into()),
            json!([{"id":"model","currentValue":"y"}]),
            false,
        ),
        (
            ModelExpectation::Named("x".into()),
            json!([{"id":"model","currentValue":"x"}]),
            true,
        ),
        (
            ModelExpectation::Named("x".into()),
            json!([{"id":"mode","currentValue":"plan"}]),
            true,
        ),
        (
            ModelExpectation::Named("x".into()),
            json!([{"id":"model"}]),
            false,
        ),
    ] {
        let mut a = new(ALL);
        let peer = Peer { rich: true };
        peer.handshake(&mut a);
        peer.start(&mut a);
        a.expected_model = Some(model);
        let event = json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"config_option_update","configOptions":options}}});
        assert_eq!(send(&mut a, ACTIVE, event).is_ok(), allowed);
        assert_eq!(a.prompt(ACTIVE, "next", None).is_ok(), allowed);
    }
}
