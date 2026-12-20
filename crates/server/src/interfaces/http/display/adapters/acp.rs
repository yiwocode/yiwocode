//! Deterministic ACP v1 peers. The peer cannot supply host authorization.
use super::*;
use crate::{
    Acp, AcpAccess, AcpError, AcpEvent, AcpFeatures, AcpLauncher,
    StreamEvent::*,
    display::{ContextAccess, ContextView},
};

const POLICY: AcpFeatures = AcpFeatures {
    history: true,
    embedded: true,
    cancel: true,
    permission: true,
    context: true,
};
const ACCESS: AcpAccess<'static> = AcpAccess {
    scope: "binding/account/project",
    control: true,
    session: None,
    features: POLICY,
};
const ACTIVE: AcpAccess<'static> = AcpAccess {
    session: Some("s"),
    ..ACCESS
};

fn send(a: &mut Acp, grant: AcpAccess<'_>, mut frame: Value) -> Result<Option<AcpEvent>, AcpError> {
    frame["jsonrpc"] = json!("2.0");
    a.receive(7, grant, format!("{frame}\n").as_bytes())
}

fn request(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn update(payload: Value) -> Value {
    json!({"method":"session/update","params":{"sessionId":"s","update":payload}})
}

fn initialize(policy: AcpFeatures) -> Acp {
    let root = std::env::current_dir().unwrap();
    let spec = AcpLauncher {
        program: root.to_str().unwrap(),
        argv: &[],
        cwd: root.to_str().unwrap(),
        environment: "profile",
    };
    let mut a = Acp::new(7.try_into().unwrap(), spec, spec, policy, ACCESS).unwrap();
    let init = request(&a.initialize(ACCESS).unwrap());
    assert_eq!(init["params"]["clientCapabilities"], json!({}));
    a
}

fn peer(rich: bool, policy: AcpFeatures) -> (Acp, Vec<StreamEvent>) {
    let mut a = initialize(policy);
    let caps = if rich {
        json!({"loadSession":true,"promptCapabilities":{"embeddedContext":true},"terminal":true,"fs":true})
    } else {
        json!({})
    };
    let ready = json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":caps}});
    let Some(AcpEvent::Negotiated(features)) = send(&mut a, ACCESS, ready).unwrap() else {
        panic!("missing handshake")
    };
    let load = rich && policy.history;
    assert_eq!(features.history, load);
    let access = if load {
        assert_eq!(request(&a.open(ACTIVE).unwrap())["method"], "session/load");
        let history = update(
            json!({"sessionUpdate":"user_message_chunk","messageId":"old","content":{"type":"text","text":"prior"}}),
        );
        assert!(send(&mut a, ACTIVE, history).unwrap().is_none());
        ACTIVE
    } else {
        assert!(matches!(a.open(ACTIVE), Err(AcpError::Denied)));
        assert_eq!(request(&a.open(ACCESS).unwrap())["method"], "session/new");
        ACCESS
    };
    let Some(AcpEvent::Ready { history, .. }) =
        send(&mut a, access, json!({"id":2,"result":{"sessionId":"s"}})).unwrap()
    else {
        panic!("missing session")
    };
    assert_eq!(history.len(), usize::from(load));
    let prompt = request(&a.prompt(ACTIVE, "same", None).unwrap());
    assert_eq!(
        prompt["params"]["prompt"],
        json!([{"type":"text","text":"same"}])
    );
    let chunk = update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}),
    );
    let Some(AcpEvent::Text(text)) = send(&mut a, ACTIVE, chunk).unwrap() else {
        panic!("missing text")
    };
    (a, vec![TurnStarted, MessageStarted, Text(text)])
}

fn context() -> Value {
    update(
        json!({"sessionUpdate":"usage_update","used":12,"size":64,"cost":{"amount":5,"currency":"USD"},"_meta":{"private":"hidden"}}),
    )
}

fn permission() -> Value {
    json!({"id":8,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"toolCallId":"call"},"options":[{"kind":"reject_once","optionId":"no","name":"Reject"}]}})
}

fn compare_view(a: &Acp, grant: AcpAccess<'_>, case: &str, events: &[StreamEvent]) {
    let mut view = ContextView::default();
    view.apply(
        1,
        a.context_update(grant).unwrap(),
        ContextAccess {
            used: true,
            limit: true,
            derived: true,
            ..Default::default()
        },
    )
    .unwrap();
    compare(case, a.capabilities(grant).unwrap(), events, view.items());
}

fn blocked(a: &mut Acp, frame: Value) {
    let Some(AcpEvent::Reply(bytes)) = send(a, ACTIVE, frame).unwrap() else {
        panic!("missing denial")
    };
    let reply = request(&bytes);
    assert_eq!(reply["error"]["code"], -32601);
    assert!(reply.get("result").is_none() && !reply.to_string().contains("private"));
}

#[test]
fn acp_mapping_downgrade_and_callback_policy() {
    for (rich, policy, case) in [
        (true, POLICY, "acp-v1-rich"),
        (false, POLICY, "acp-v1-basic"),
        (true, AcpFeatures::default(), "acp-v1-restricted"),
    ] {
        let (mut a, mut events) = peer(rich, policy);
        if rich {
            assert!(send(&mut a, ACTIVE, context()).unwrap().is_none());
        }
        blocked(
            &mut a,
            json!({"id":6,"method":"fs/read_text_file","params":{"sessionId":"s","path":"private"}}),
        );
        blocked(
            &mut a,
            json!({"id":7,"method":"terminal/create","params":{"sessionId":"s","command":"private"}}),
        );
        if rich && policy.permission {
            let Some(AcpEvent::Permission(ticket)) = send(&mut a, ACTIVE, permission()).unwrap()
            else {
                panic!("missing decision")
            };
            compare_view(&a, ACTIVE, case, &events);
            let answer = request(&a.reject(ACTIVE, &ticket).unwrap());
            assert_eq!(answer["result"]["outcome"]["optionId"], "no");
            assert!(a.reject(ACTIVE, &ticket).is_err());
        } else {
            if !policy.permission {
                blocked(&mut a, permission());
            }
            compare_view(&a, ACTIVE, case, &events);
        }
        assert!(matches!(
            send(
                &mut a,
                ACTIVE,
                json!({"id":3,"result":{"stopReason":"end_turn"}})
            )
            .unwrap(),
            Some(AcpEvent::Completed)
        ));
        events.extend([MessageCompleted, TurnCompleted]);
        compare_view(&a, ACTIVE, "acp-v1-ended", &events);
    }
}

#[test]
fn acp_mapping_active_grants_and_bad_updates() {
    for fault in ["size", "used", "session"] {
        let (mut a, _) = peer(true, POLICY);
        send(&mut a, ACTIVE, context()).unwrap();
        let revoked = AcpAccess {
            control: false,
            ..ACTIVE
        };
        assert!(a.context_update(revoked).is_err() && a.capabilities(revoked).is_err());
        let limited = AcpAccess {
            features: AcpFeatures {
                context: false,
                ..POLICY
            },
            ..ACTIVE
        };
        assert!(matches!(
            a.context_update(limited).unwrap(),
            crate::display::ContextUpdate::Unavailable
        ));
        send(&mut a, limited, context()).unwrap();
        assert!(matches!(
            a.context_update(ACTIVE).unwrap(),
            crate::display::ContextUpdate::Unavailable
        ));
        let mut bad = context();
        match fault {
            "size" => bad["params"]["update"]["size"] = json!(0),
            "used" => bad["params"]["update"]["used"] = json!(-1),
            _ => bad["params"]["sessionId"] = json!("other"),
        }
        assert!(send(&mut a, ACTIVE, bad).is_err());
        assert!(matches!(
            a.context_update(ACTIVE).unwrap(),
            crate::display::ContextUpdate::Unavailable
        ));
        assert!(a.prompt(ACTIVE, "again", None).is_err());
    }
}

// T-M3-012 captured handshake fields and startup order. Replace the
// session ID and payloads. The rejected callback is a local negative case.
#[test]
fn acp_mapping_pi_acp_0_0_36() {
    let mut a = initialize(POLICY);
    let ready = json!({"id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"pi-acp","version":"0.0.36"},"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":false,"embeddedContext":false}}}});
    let Some(AcpEvent::Negotiated(features)) = send(&mut a, ACCESS, ready).unwrap() else {
        panic!("missing handshake")
    };
    assert!(features.history && !features.embedded);
    a.open(ACCESS).unwrap();
    assert!(matches!(
        send(&mut a, ACCESS, json!({"id":2,"result":{"sessionId":"s"}})).unwrap(),
        Some(AcpEvent::Ready { .. })
    ));
    for frame in [
        update(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"startup"}}),
        ),
        context(),
        update(json!({"sessionUpdate":"available_commands_update","availableCommands":[]})),
    ] {
        assert!(send(&mut a, ACTIVE, frame).unwrap().is_none());
    }
    assert!(matches!(
        a.prompt(ACTIVE, "same", Some("private")),
        Err(AcpError::Denied)
    ));
    a.prompt(ACTIVE, "same", None).unwrap();
    assert!(matches!(
        a.context_update(ACTIVE).unwrap(),
        crate::display::ContextUpdate::Unavailable
    ));
    send(&mut a, ACTIVE, context()).unwrap();
    compare_view(&a, ACTIVE, "pi-acp-0.0.36-context", &[TurnStarted]);
    blocked(
        &mut a,
        json!({"id":6,"method":"fs/write_text_file","params":{"sessionId":"s","path":"private"}}),
    );
    a.close();
}
