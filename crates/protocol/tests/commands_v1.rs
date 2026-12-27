use serde_json::{Value, json};
use yiwocode_protocol::command::{Command, Route};
use yiwocode_protocol::error::ErrorCode;

const HTTP: Route<'static> = Route::Http {
    version: 1,
    session_id: "ses_1",
    idempotency_key: Some("req_1"),
};
const WS: Route<'static> = Route::WebSocket {
    negotiated_version: 1,
};

fn samples() -> Vec<Value> {
    serde_json::from_str(include_str!("fixtures/commands-v1.json")).unwrap()
}

#[test]
fn equivalent_commands_keep_the_authenticated_context_off_the_wire() {
    // This context deliberately has no serialization implementation.
    struct Actor {
        device: String,
    }
    let actor = Actor {
        device: "device-a".to_owned(),
    };
    let samples = samples();
    assert_eq!(samples.len(), 13);
    for sample in samples {
        let bytes = serde_json::to_vec(&sample).unwrap();
        let http = Command::decode(HTTP, &actor, &bytes).unwrap();
        assert!(std::ptr::eq(*http.actor(), &actor));
        assert!(http.session_id().as_str() == "ses_1");
        assert!(http.request_id().as_str() == "req_1");
        assert_eq!(http.expected_revision(), 3);
        let encoded = serde_json::to_vec(&http).unwrap();
        let socket = Command::decode(WS, &actor, &encoded).unwrap();
        assert!(std::ptr::eq(*socket.actor(), &actor));
        assert!(socket.actor().device == "device-a");
        assert!(socket.operation() == http.operation(), "operation changed");
        assert!(
            serde_json::to_value(&socket).unwrap() == sample,
            "round trip failed"
        );
        http.check_retry(&socket).unwrap();
    }
}

#[track_caller]
fn reject(route: Route<'_>, bytes: &[u8], code: ErrorCode) {
    let mut calls = 0;
    let outcome = Command::decode(route, (), bytes).map(|_| calls += 1);
    assert_eq!(calls, 0, "invalid command reached the test handler");
    let error = outcome.unwrap_err();
    assert_eq!(error.code(), code);
    assert!(
        !format!("{error:?} {error}").contains("private-marker"),
        "unsafe diagnostic"
    );
}

#[track_caller]
fn invalid(value: &Value) {
    let bytes = serde_json::to_vec(value).unwrap();
    for route in [HTTP, WS] {
        reject(route, &bytes, ErrorCode::InvalidArgument);
    }
}

#[test]
fn http_metadata_and_negotiated_versions_are_binding() {
    let mut sample = samples().remove(0);
    let bytes = serde_json::to_vec(&sample).unwrap();
    let route = |version, session_id, idempotency_key| Route::Http {
        version,
        session_id,
        idempotency_key,
    };
    assert!(Command::decode(route(1, "ses_1", None), (), &bytes).is_ok());
    for mismatch in [
        route(1, "other", None),
        route(1, "ses_1", Some("other")),
        route(1, "ses_1", Some("")),
    ] {
        reject(mismatch, &bytes, ErrorCode::InvalidArgument);
    }
    for version in [0, 2] {
        reject(
            route(version, "ses_1", None),
            &bytes,
            ErrorCode::VersionUnsupported,
        );
        reject(
            Route::WebSocket {
                negotiated_version: version,
            },
            &bytes,
            ErrorCode::VersionUnsupported,
        );
        sample["version"] = json!(version);
        for transport in [HTTP, WS] {
            reject(
                transport,
                &serde_json::to_vec(&sample).unwrap(),
                ErrorCode::VersionUnsupported,
            );
        }
    }
}

#[test]
fn each_operation_has_a_closed_payload() {
    for mut sample in samples() {
        for field in [
            "id",
            "version",
            "kind",
            "sessionId",
            "type",
            "expectedRevision",
            "payload",
        ] {
            let mut changed = sample.clone();
            changed.as_object_mut().unwrap().remove(field);
            invalid(&changed);
        }
        for field in sample["payload"].as_object().unwrap().keys() {
            let mut changed = sample.clone();
            changed["payload"].as_object_mut().unwrap().remove(field);
            if field == "overrides" {
                assert!(Command::decode(WS, (), &serde_json::to_vec(&changed).unwrap()).is_ok());
            } else {
                invalid(&changed);
            }
            changed["payload"][field] = Value::Null;
            invalid(&changed);
        }
        sample["payload"]["actorId"] = json!("private-marker");
        invalid(&sample);
    }
    for (index, key, bad) in [
        (0, "type", json!("approval.respond")),
        (0, "type", json!("unknown")),
        (0, "type", json!(0)),
        (0, "kind", json!("ack")),
        (0, "id", json!("")),
        (0, "sessionId", json!("x".repeat(129))),
        (0, "expectedRevision", json!(-1)),
        (0, "expectedRevision", json!(0.5)),
        (0, "expectedRevision", json!(9007199254740992_u64)),
        (3, "payload", json!(["turn"])),
        (3, "payload", json!({"turnId":""})),
        (7, "payload", json!({"approvalId":"a","decision":""})),
        (
            11,
            "payload",
            json!({"attemptId":"d","decision":"retry","acknowledgeRisk":true}),
        ),
        (
            11,
            "payload",
            json!({"attemptId":"d","decision":"closeWithoutRetry","acknowledgeRisk":false}),
        ),
    ] {
        let mut changed = samples().remove(index);
        changed[key] = bad;
        invalid(&changed);
    }
}

#[test]
fn reject_malformed_content_and_identity_claims_but_preserve_ordinary_input() {
    let start = samples().remove(0);
    for content in [
        json!([]),
        json!([{"type":"text","text":""}]),
        json!([{"type":0,"text":"x"}]),
        json!([{"type":"image","path":"x"}]),
        json!([{"type":"text","text":"x","userId":"u"}]),
        json!([{"type":"file","attachmentId":"a".repeat(129)}]),
        json!([["text", "x"]]),
    ] {
        let mut changed = start.clone();
        changed["payload"]["content"] = content;
        invalid(&changed);
    }
    for field in [
        "actor",
        "actorId",
        "userId",
        "clientKind",
        "deviceId",
        "deviceName",
        "loginId",
        "accessToken",
        "refreshToken",
        "nativeKey",
        "nativeSessionId",
        "execution",
        "provider",
        "profileId",
        "profileRevision",
        "attribution",
        "bindingId",
    ] {
        for pointer in ["", "/payload", "/payload/overrides"] {
            let mut changed = start.clone();
            changed.pointer_mut(pointer).unwrap()[field] = json!("private-marker");
            invalid(&changed);
        }
    }
    for overrides in [json!([]), json!("x"), json!(true)] {
        let mut changed = start.clone();
        changed["payload"]["overrides"] = overrides;
        invalid(&changed);
    }
    let mut changed = start;
    changed["payload"]["content"][0]["text"] = json!(r#"{"actorId":"content"}"#);
    changed["expectedRevision"] = json!(9007199254740991_u64);
    changed["id"] = json!("界".repeat(128));
    let command = Command::decode(WS, (), &serde_json::to_vec(&changed).unwrap()).unwrap();
    assert!(
        serde_json::to_value(command).unwrap() == changed,
        "lost ordinary content"
    );
}

#[test]
fn reject_ambiguous_json_before_normalizing() {
    let start = serde_json::to_string(&samples()[0]).unwrap();
    for raw in [
        start.replacen('{', r#"{"\u0069d":"req_1","#, 1),
        start.replace(r#""content":"#, r#""content":[],"content":"#),
        start.replace(r#""model":"#, r#""model":"private-marker","model":"#),
        start.replace("0.5", r#"[{"x":true,"x":false}]"#),
        start.replace("0.5", "-9007199254740992"),
        start.replace("0.5", "1e25"),
        start.replace(r#""version":1"#, r#""version":1.00000000000000001"#),
        start.replace(r#""expectedRevision":3"#, r#""expectedRevision":1e-400"#),
        format!("{start}{{}}"),
        start.replace("0.5", &format!("{}0{}", "[".repeat(256), "]".repeat(256))),
        String::from(r#"[1,"command","req_1","ses_1",3,"turn.interrupt",{"turnId":"t"}]"#),
        String::from("{}"),
    ] {
        for route in [HTTP, WS] {
            reject(route, raw.as_bytes(), ErrorCode::InvalidArgument);
        }
    }
}

#[test]
fn compare_intent_without_consulting_the_current_revision() {
    let fixtures = samples();
    let mut start = fixtures[0].clone();
    start["payload"]["overrides"]["limit"] = json!(1);
    let original = Command::decode(HTTP, "device-a", &serde_json::to_vec(&start).unwrap()).unwrap();
    let compare = |value: &Value| {
        let retry = Command::decode(WS, "device-b", &serde_json::to_vec(value).unwrap()).unwrap();
        original.check_retry(&retry)
    };
    let mut changed = start.clone();
    changed["payload"]["overrides"]["limit"] = json!(1.0);
    assert!(compare(&changed).is_ok());
    for key in ["sessionId", "id"] {
        let mut changed = start.clone();
        changed[key] = json!("other");
        assert_eq!(compare(&changed), Err(ErrorCode::InvalidArgument));
    }
    // These two operations share a payload shape. The type still changes intent.
    let steer = Command::decode(HTTP, (), &serde_json::to_vec(&fixtures[1]).unwrap()).unwrap();
    let follow = Command::decode(WS, (), &serde_json::to_vec(&fixtures[2]).unwrap()).unwrap();
    assert_eq!(
        steer.check_retry(&follow),
        Err(ErrorCode::IdempotencyConflict)
    );
    let mut reordered = start.clone();
    reordered["payload"]["content"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    let mut revised = start.clone();
    revised["expectedRevision"] = json!(4);
    let mut altered = start.clone();
    altered["payload"]["content"][0]["text"] = json!("different");
    let mut extended = start.clone();
    extended["payload"]["overrides"]["other"] = Value::Null;
    for candidate in [&fixtures[1], &reordered, &revised, &altered, &extended] {
        assert_eq!(compare(candidate), Err(ErrorCode::IdempotencyConflict));
    }
}

#[test]
fn file_references_must_be_relative() {
    for path in [
        "/tmp/file",
        "C:\\file",
        "\\\\host\\file",
        "../file",
        "a/../../file",
        "a\\..\\..\\file",
        "a\0b",
    ] {
        let mut changed = samples().remove(0);
        changed["payload"]["content"][3]["path"] = json!(path);
        invalid(&changed);
    }
}

#[test]
fn override_numbers_survive_a_wire_round_trip() {
    for decimal in [
        "0.12345678901234568",
        "0.90091234567890123",
        "0.10000000000000002",
        "4.2e-12",
        "3.141592653589793",
    ] {
        let input = serde_json::to_string(&samples()[0])
            .unwrap()
            .replace("0.5", decimal);
        let first = Command::decode(HTTP, (), input.as_bytes()).unwrap();
        let retry = Command::decode(WS, (), &serde_json::to_vec(&first).unwrap()).unwrap();
        first.check_retry(&retry).unwrap();
    }
}

#[test]
fn composer_parts_keep_their_version_and_native_command_identity() {
    for part in [
        r#"{"type":"file_reference","path":"example.txt","version":"1234567890123456789012345678901234567890123456789012345678901234"}"#,
        r#"{"type":"native_command","name":"compact"}"#,
    ] {
        let input = format!(
            r#"{{"version":1,"kind":"command","id":"one","sessionId":"session","expectedRevision":1,"type":"turn.start","payload":{{"content":[{part}]}}}}"#
        );
        let result = yiwocode_protocol::command::Command::decode(
            yiwocode_protocol::command::Route::WebSocket {
                negotiated_version: 1,
            },
            (),
            input.as_bytes(),
        )
        .expect("typed composer input");
        let output = serde_json::to_value(result).unwrap();
        assert_eq!(
            output["payload"]["content"][0],
            serde_json::from_str::<serde_json::Value>(part).unwrap()
        );
    }
}

#[test]
fn native_local_selection_excludes_other_parts_and_overrides() {
    assert!(
        serde_json::from_value::<yiwocode_protocol::native::turn::Choice>(json!({"local":"goal"}))
            .is_err()
    );
    let part = json!({"type":"native_command","name":"goal","argument":"clear"});
    let decode = |operation: &str, payload: Value| {
        let body = json!({"version":1,"kind":"command","sessionId":"session","expectedRevision":1,"id":"req","type":operation,"payload":payload});
        Command::decode(WS, (), body.to_string().as_bytes())
    };
    assert!(decode("turn.start", json!({"content":[part]})).is_ok());
    assert!(decode("queue.add", json!({"content":[part]})).is_err());
    for payload in [
        json!({"content":[part,part]}),
        json!({"content":[part],"overrides":{}}),
        json!({"content":[{"type":"native_command","name":"rename"}]}),
        json!({"content":[{"type":"native_command","name":"goal","argument":null}]}),
        json!({"content":[{"type":"native_command","name":"goal","argument":"clear","extra":true}]}),
        json!({"content":[{"type":"native_command","name":"compact","argument":"now"}]}),
    ] {
        assert!(decode("turn.start", payload.clone()).is_err(), "{payload}");
    }
}
