use serde_json::{Value, json};
use yiwocode_protocol::capabilities::{Decision, Offer, Reason, Sources};
use yiwocode_protocol::command::{Command, Route};
use yiwocode_protocol::error::ErrorCode;

fn inputs() -> Value {
    serde_json::from_str(include_str!("fixtures/capabilities-v1.json")).unwrap()
}

fn sources(value: &Value) -> Sources {
    let read = |key: &str| Offer::decode(1, &serde_json::to_vec(&value[key]).unwrap()).unwrap();
    Sources {
        server: read("server"),
        adapter: read("adapter"),
        model: read("model"),
        policy: read("policy"),
        client: read("client"),
    }
}

fn command(index: usize) -> Command<()> {
    let data: Vec<Value> = serde_json::from_str(include_str!("fixtures/commands-v1.json")).unwrap();
    Command::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        (),
        &serde_json::to_vec(&data[index]).unwrap(),
    )
    .unwrap()
}

#[test]
fn local_support_cannot_override_a_denial_or_grant_unknown_flags() {
    let offer = || Offer::support(&["stream", "approval", "foreign"], &["approval"]);
    let sources = Sources {
        server: offer(),
        adapter: offer(),
        model: offer(),
        policy: offer(),
        client: offer(),
    };
    assert_eq!(sources.decision("stream"), Decision::Available);
    assert_eq!(
        sources.decision("approval"),
        Decision::Unavailable {
            reason: Reason::Unsupported
        }
    );
    for name in ["foreign", "usage"] {
        assert_eq!(
            sources.decision(name),
            Decision::Unknown {
                reason: Reason::NotProbed
            }
        );
    }
}

#[test]
fn the_current_five_way_intersection_controls_direct_commands() {
    let mut fixture = inputs();
    let original = sources(&fixture);
    let steer = command(1);
    assert!(original.check_command(&steer).is_ok());
    for source in ["server", "adapter", "model", "policy", "client"] {
        let flags = &mut fixture[source]["capabilities"];
        flags.as_object_mut().unwrap().remove("steer");
        let current = sources(&fixture);
        let mut calls = 0;
        let denial = current
            .check_command(&steer)
            .map(|_| calls += 1)
            .unwrap_err();
        assert_eq!(calls, 0);
        assert_eq!(denial.code(), ErrorCode::UnsupportedCapability);
        assert_eq!(denial.reason(), Reason::NotProbed);
        fixture[source]["capabilities"]["steer"] = json!({"state":"available"});
    }
}

#[test]
fn unknowns_and_unsolicited_extensions_stay_off() {
    let fixture = inputs();
    let current = sources(&fixture);
    let mut available = Vec::new();
    for key in fixture["server"]["capabilities"]
        .as_object()
        .unwrap()
        .keys()
    {
        if current.decision(key) == Decision::Available {
            available.push(key.as_str());
        }
    }
    let mut expected: Vec<&str> = fixture["available"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    expected.sort();
    assert!(available == expected, "unexpected effective set");
    for key in ["future", "display", "resume", "unadvertised"] {
        assert_eq!(
            current.decision(key),
            Decision::Unknown {
                reason: Reason::NotProbed
            }
        );
    }
    assert_eq!(
        current.decision("followUp"),
        Decision::Unavailable {
            reason: Reason::Unsupported
        }
    );
    assert_eq!(
        current.check_command(&command(7)).unwrap_err().reason(),
        Reason::NotAuthorized
    );
    assert_eq!(
        current.check_command(&command(2)).unwrap_err().reason(),
        Reason::Unsupported
    );
    assert!(current.check_command(&command(4)).is_ok());
    assert!(current.check_command(&command(10)).is_err());
}

#[test]
fn stale_client_never_overrides_current_policy_and_errors_are_sanitized() {
    let mut value = inputs();
    value["adapter"]["capabilities"]["steer"] =
        json!({"state":"unavailable","reason":"private-marker"});
    value["server"]["capabilities"]["steer"]["future"] = json!("private-marker");
    value["model"]["capabilities"]["future"] = json!(["private-marker"]);
    let current = sources(&value);
    let decision = current.decision("steer");
    let error = current.check_command(&command(1)).unwrap_err();
    assert_eq!(error.code().status(), 422);
    assert_eq!(error.reason(), Reason::Unsupported);
    assert!(
        serde_json::to_value(decision).unwrap()
            == json!({"state":"unavailable","reason":"unsupported"}),
        "unsafe response"
    );
    assert!(
        !format!("{error:?} {error}").contains("private-marker"),
        "unsafe diagnostics"
    );
    value["policy"]["capabilities"]["steer"] =
        json!({"state":"unavailable","reason":"notAuthorized"});
    assert_eq!(
        sources(&value)
            .check_command(&command(1))
            .unwrap_err()
            .reason(),
        Reason::NotAuthorized
    );
}

#[test]
fn validate_version_and_shape_without_echoing_provider_data() {
    for raw in [
        r#"{}"#,
        r#"{"capabilities":[]}"#,
        r#"{"capabilities":{"steer":true}}"#,
        r#"{"capabilities":{"steer":{"state":0}}}"#,
        r#"{"capabilities":{"steer":{"state":"available","state":"unknown"}}}"#,
        r#"{"capabilities":{"steer":{},"steer":{"state":"available"}}}"#,
    ] {
        assert!(matches!(
            Offer::decode(1, raw.as_bytes()),
            Err(yiwocode_protocol::DecodeError::InvalidPayload)
        ));
    }
    assert!(matches!(
        Offer::decode(2, b"{}"),
        Err(yiwocode_protocol::DecodeError::UnsupportedVersion)
    ));
    let mut value = inputs();
    for (state, reason, expected) in [
        ("future", "notLoggedIn", Reason::NotProbed),
        ("unknown", "notLoggedIn", Reason::NotLoggedIn),
        ("unavailable", "versionMismatch", Reason::VersionMismatch),
    ] {
        value["server"]["capabilities"]["steer"] = json!({"state":state,"reason":reason});
        assert_eq!(
            sources(&value)
                .check_command(&command(1))
                .unwrap_err()
                .reason(),
            expected
        );
    }
}

#[test]
fn each_optional_operation_depends_on_its_own_flag() {
    let all = [
        "steer",
        "followUp",
        "interrupt",
        "queue",
        "approval",
        "input",
        "resume",
    ];
    let mut fixture = inputs();
    for name in ["server", "adapter", "model", "policy", "client"] {
        for flag in all {
            fixture[name]["capabilities"][flag] = json!({"state":"available"});
        }
    }
    for (index, key) in [
        (1, "steer"),
        (2, "followUp"),
        (3, "interrupt"),
        (4, "queue"),
        (5, "queue"),
        (6, "queue"),
        (7, "approval"),
        (8, "input"),
        (10, "resume"),
    ] {
        let cmd = command(index);
        assert!(sources(&fixture).check_command(&cmd).is_ok());
        fixture["adapter"]["capabilities"][key] = json!({"state":"unknown"});
        assert!(sources(&fixture).check_command(&cmd).is_err());
        fixture["adapter"]["capabilities"][key] = json!({"state":"available"});
    }
}

#[test]
fn content_and_overrides_require_separate_evidence() {
    let mut fixture = inputs();
    let mut start = serde_json::to_value(command(0)).unwrap();
    let decode = |body: &Value| {
        Command::decode(
            Route::Http {
                version: 1,
                session_id: "ses_1",
                idempotency_key: None,
            },
            (),
            &serde_json::to_vec(body).unwrap(),
        )
        .unwrap()
    };
    start["payload"]["overrides"] = json!({"model":"example"});
    for flag in ["model", "attachments"] {
        assert!(sources(&fixture).check_command(&decode(&start)).is_err());
        for name in ["server", "adapter", "model", "policy", "client"] {
            fixture[name]["capabilities"][flag] = json!({"state":"available"});
        }
    }
    assert!(sources(&fixture).check_command(&decode(&start)).is_ok());
    for flag in ["model", "attachments"] {
        let mut restricted = fixture.clone();
        restricted["policy"]["capabilities"][flag] =
            json!({"state":"unavailable","reason":"notAuthorized"});
        let denial = sources(&restricted)
            .check_command(&decode(&start))
            .unwrap_err();
        assert_eq!(denial.reason(), Reason::NotAuthorized);
        restricted["policy"]["capabilities"]
            .as_object_mut()
            .unwrap()
            .remove(flag);
        let missing = sources(&restricted)
            .check_command(&decode(&start))
            .unwrap_err();
        assert_eq!(missing.reason(), Reason::NotProbed);
    }
    start["payload"]["overrides"]["future"] = json!(true);
    assert_eq!(
        sources(&fixture)
            .check_command(&decode(&start))
            .unwrap_err()
            .reason(),
        Reason::Unsupported
    );
}

#[test]
fn protocol_union_keeps_distinct_native_features_and_requires_acp_negotiation() {
    use yiwocode_protocol::capabilities::{FEATURES, Origin};
    assert!(FEATURES.windows(2).all(|pair| pair[0] < pair[1]));
    let names = [
        "session.clone",
        "agent.background",
        "thinking.status",
        "thinking.text",
        "session.realtime.start",
    ];
    let offer = || Offer::support(&names, &[]);
    let inputs = Sources {
        server: offer(),
        adapter: offer(),
        client: offer(),
        policy: offer(),
        model: offer(),
    };
    let native = offer();
    let peer = Offer::support(&["thinking.status"], &[]);
    for name in names {
        assert_eq!(
            inputs.capability(Origin::Native(&native), name).effective,
            Decision::Available
        );
        assert_eq!(
            inputs.capability(Origin::Acp(&peer), name).effective == Decision::Available,
            name == "thinking.status"
        );
    }
}

#[test]
fn every_registered_field_obeys_each_source_and_cannot_authorize_an_unknown_name() {
    use yiwocode_protocol::capabilities::{FEATURES, Origin};
    let full = || Offer::support(FEATURES, &[]);
    let native = full();
    let inputs = Sources {
        server: full(),
        adapter: full(),
        client: full(),
        policy: full(),
        model: full(),
    };
    let all = inputs.catalog(Origin::Native(&native));
    assert_eq!(all.features.len(), FEATURES.len());
    for name in FEATURES {
        assert_eq!(all.features[name].effective, Decision::Available);
    }
    assert_ne!(
        inputs
            .capability(Origin::Native(&native), "private-marker")
            .effective,
        Decision::Available
    );
    let acp = Offer::support(&["thinking.status", "private-marker"], &["thinking.text"]);
    assert!(matches!(
        inputs.decision("session.clone"),
        Decision::Unknown { .. }
    ));
    assert!(matches!(
        inputs
            .capability(Origin::Acp(&acp), "session.clone")
            .effective,
        Decision::Unknown { .. }
    ));
    let partial = inputs.catalog(Origin::Acp(&acp));
    let example: Value =
        serde_json::from_str(include_str!("fixtures/capability-catalog-v1.json")).unwrap();
    assert_eq!(serde_json::to_value(partial).unwrap(), example["acp"]);
    for missing in 0..6 {
        let restrict = |index| {
            if missing == index {
                Offer::support(&[], &[])
            } else {
                full()
            }
        };
        let scoped = Sources {
            policy: restrict(0),
            server: restrict(1),
            adapter: restrict(2),
            model: restrict(3),
            client: restrict(4),
        };
        let origin = restrict(5);
        let row = scoped.capability(Origin::Native(&origin), "thinking.text");
        assert_eq!(row.reported == Decision::Available, missing != 5);
        assert_eq!(
            row.integration == Decision::Available,
            !matches!(missing, 1 | 2)
        );
        assert!(matches!(row.effective, Decision::Unknown { .. }));
    }
}

#[test]
fn unsupported_and_unintegrated_and_revoked_are_distinct() {
    use yiwocode_protocol::capabilities::Origin;
    let keys = [
        "session.clone",
        "thinking.status",
        "thinking.text",
        "tools.edit",
    ];
    let full = || Offer::support(&keys, &[]);
    let adapter = Offer::support(&keys, &["session.clone"]);
    let policy=Offer::decode(1,br#"{"capabilities":{"thinking.text":{"state":"unavailable","reason":"notAuthorized"},"thinking.status":{"state":"available"}}}"#).unwrap();
    let native = Offer::support(&keys, &["tools.edit"]);
    let inputs = Sources {
        server: full(),
        adapter,
        policy,
        model: full(),
        client: full(),
    };
    let mut catalog = inputs.catalog(Origin::Native(&native));
    catalog.features.retain(|name, _| keys.contains(name));
    let example: Value =
        serde_json::from_str(include_str!("fixtures/capability-catalog-v1.json")).unwrap();
    assert_eq!(serde_json::to_value(catalog).unwrap(), example["native"]);
}
