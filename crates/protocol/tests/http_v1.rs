use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use yiwocode_protocol::Id;
use yiwocode_protocol::error::{ErrorCode, ErrorEnvelope};

use yiwocode_protocol::http::{self, DecodeError, LoginResponse};

#[test]
fn login_requires_the_v1_path_and_all_challenge_fields() {
    let body = br#"{"state":"challenge","challengeId":"c","expiresAt":"2026-12-18T09:05:00Z"}"#;
    assert!(matches!(
        http::decode::<LoginResponse>(1, body),
        Ok(LoginResponse::Challenge { .. })
    ));
    assert!(matches!(
        http::decode::<LoginResponse>(2, body),
        Err(DecodeError::UnsupportedVersion)
    ));
    assert!(
        http::decode::<LoginResponse>(1, br#"{"state":"challenge","challengeId":"c"}"#).is_err()
    );
}

fn examples() -> Value {
    serde_json::from_str(include_str!("fixtures/http-v1.json")).unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(value: &Value, valid: bool) {
    let bytes = serde_json::to_vec(value).unwrap();
    let decoded = http::decode::<T>(1, &bytes);
    if !valid {
        assert!(
            decoded.is_err(),
            "accepted invalid {}",
            std::any::type_name::<T>()
        );
        return;
    }
    let parsed = decoded.unwrap();
    assert!(
        serde_json::to_value(parsed).unwrap() == *value,
        "round trip failed for {}",
        std::any::type_name::<T>()
    );
    for version in [0, 2] {
        assert!(matches!(
            http::decode::<T>(version, &bytes),
            Err(DecodeError::UnsupportedVersion)
        ));
    }
    for field in value.as_object().unwrap().keys() {
        let mut changed = value.clone();
        changed.as_object_mut().unwrap().remove(field);
        let optional = matches!(field.as_str(), "deviceName" | "enrollMfa")
            || (value.get("action").is_some() && matches!(field.as_str(), "code" | "recoveryCode"));
        let bytes = serde_json::to_vec(&changed).unwrap();
        assert_eq!(
            http::decode::<T>(1, &bytes).is_ok(),
            optional,
            "{} {field}",
            std::any::type_name::<T>()
        );
        changed[field] = Value::Null;
        assert!(http::decode::<T>(1, &serde_json::to_vec(&changed).unwrap()).is_err());
        changed[field] = json!("");
        assert!(http::decode::<T>(1, &serde_json::to_vec(&changed).unwrap()).is_err());
    }
}

#[test]
fn golden_http_bodies_match_the_operation_and_require_named_fields() {
    let fixtures = examples();
    assert!(fixtures["base"] == "/api/v1", "unexpected fixture version");
    for (list, valid) in [("samples", true), ("invalid", false)] {
        for sample in fixtures[list].as_array().unwrap() {
            let path = sample["path"].as_str().unwrap();
            if let Some(body) = sample.get("request") {
                match path {
                    "/auth/login" => round_trip::<http::LoginRequest>(body, valid),
                    "/auth/mfa" => round_trip::<http::ChallengeAnswer>(body, valid),
                    "/auth/reauth" => round_trip::<http::ReauthRequest>(body, valid),
                    "/auth/password" => round_trip::<http::PasswordRequest>(body, valid),
                    "/auth/mfa/enroll" => round_trip::<http::EnrollRequest>(body, valid),
                    "/auth/mfa/verify" => round_trip::<http::VerifyRequest>(body, valid),
                    "/auth/refresh" => round_trip::<http::RefreshRequest>(body, valid),
                    _ => panic!("unexpected request fixture"),
                }
            }
            if let Some(body) = sample.get("response") {
                match path {
                    "/health" => round_trip::<http::Health>(body, valid),
                    "/auth/csrf" => round_trip::<http::CsrfResponse>(body, valid),
                    "/auth/login" => round_trip::<LoginResponse>(body, valid),
                    "/auth/mfa" => round_trip::<http::MfaResponse>(body, valid),
                    "/auth/reauth" => round_trip::<http::ReauthResponse>(body, valid),
                    "/auth/password" => round_trip::<http::PasswordResponse>(body, valid),
                    "/auth/mfa/enroll" => round_trip::<http::EnrollResponse>(body, valid),
                    "/auth/mfa/verify" => round_trip::<http::VerifyResponse>(body, valid),
                    "/auth/refresh" => round_trip::<http::RefreshResponse>(body, valid),
                    "/auth/ws-ticket" => round_trip::<http::TicketResponse>(body, valid),
                    _ => panic!("unexpected response fixture"),
                }
            }
        }
    }
}

#[test]
fn stable_codes_statuses_messages_and_required_error_fields() {
    let fixtures = examples();
    for sample in fixtures["errors"].as_array().unwrap() {
        let body = &sample["body"];
        let bytes = serde_json::to_vec(body).unwrap();
        let error = ErrorEnvelope::decode(1, &bytes).unwrap();
        assert!(
            sample["status"] == error.code().status(),
            "incorrect status"
        );
        assert!(
            body["message"] == error.code().message(),
            "incorrect public message"
        );
        assert!(
            serde_json::to_value(&error).unwrap() == *body,
            "error round trip failed"
        );
        assert!(matches!(
            ErrorEnvelope::decode(3, &bytes),
            Err(DecodeError::UnsupportedVersion)
        ));
        for key in body.as_object().unwrap().keys() {
            let mut changed = body.clone();
            changed.as_object_mut().unwrap().remove(key);
            assert_eq!(
                ErrorEnvelope::decode(1, &serde_json::to_vec(&changed).unwrap()).is_ok(),
                key == "retryAfterMs"
            );
            changed[key] = Value::Null;
            assert!(ErrorEnvelope::decode(1, &serde_json::to_vec(&changed).unwrap()).is_err());
        }
    }
}

#[test]
fn reject_version_kind_code_and_delay_mismatches() {
    let mut body = examples()["errors"][0]["body"].clone();
    for (key, wrong) in [
        ("version", json!(0)),
        ("version", json!(2)),
        ("version", json!("1")),
        ("requestId", json!("x".repeat(129))),
        ("requestId", json!("")),
        ("message", json!("")),
        ("kind", json!("event")),
        ("code", json!("NEW_ERROR")),
        ("retryAfterMs", json!(-1)),
        ("retryAfterMs", json!(9007199254740992u64)),
        ("retryAfterMs", json!(1.5)),
    ] {
        let mut bad = body.clone();
        bad[key] = wrong;
        assert!(ErrorEnvelope::decode(1, &serde_json::to_vec(&bad).unwrap()).is_err());
    }
    for delay in [0u64, 9007199254740991] {
        body["retryAfterMs"] = json!(delay);
        let parsed = ErrorEnvelope::decode(1, &serde_json::to_vec(&body).unwrap()).unwrap();
        assert_eq!(parsed.retry_after_ms(), Some(delay));
    }
    body["code"] = json!("OUTCOME_UNKNOWN");
    body["retryable"] = json!(true);
    assert!(ErrorEnvelope::decode(1, &serde_json::to_vec(&body).unwrap()).is_err());
}

#[test]
fn untrusted_diagnostics_are_never_reflected() {
    let mut body = examples()["errors"][0]["body"].clone();
    body["message"] = json!("private-marker: SQL and provider output");
    body["stderr"] = json!("private-marker");
    let parsed = ErrorEnvelope::decode(1, &serde_json::to_vec(&body).unwrap()).unwrap();
    assert!(
        parsed.request_id().as_str() == "req_2",
        "wrong correlation ID"
    );
    assert_eq!(parsed.code(), ErrorCode::InvalidArgument);
    assert!(!parsed.retryable());
    assert!(
        serde_json::to_value(&parsed).unwrap() == examples()["errors"][0]["body"],
        "unexpected fields in the sanitized error"
    );
    for raw in [
        r#"{"username":"sample","password":"private-marker","clientKind":"private-marker"}"#,
        r#"{"username":"sample","password":"private-marker","clientKind":"cli","private-marker":1}"#,
        r#"{"username":"sample","password":"private-marker","clientKind":"cli","password":"x"}"#,
        r#"["sample","private-marker","cli"]"#,
        r#"{"username":"sample","password":"private-marker","clientKind":{"cli":null}}"#,
    ] {
        let err = http::decode::<http::LoginRequest>(1, raw.as_bytes())
            .err()
            .unwrap();
        assert!(
            !format!("{err} {err:?}").contains("private-marker"),
            "diagnostic redaction failed"
        );
        let error = ErrorEnvelope::new(Id::try_from("req_2".to_owned()).unwrap(), err.code());
        assert!(
            serde_json::to_value(error).unwrap() == examples()["errors"][0]["body"],
            "unexpected fields in the projected decode failure"
        );
    }
}

#[test]
fn duplicate_tags_or_fields_do_not_select_another_login_branch() {
    let duplicate=br#"{"state":"restricted","state":"authenticated","clientKind":"web","next":"password","expiresAt":"2026-12-18T09:05:00Z"}"#;
    assert!(http::decode::<LoginResponse>(1, duplicate).is_err());
    let duplicate = br#"{"challengeId":"c","code":"1","code":"2"}"#;
    assert!(http::decode::<http::ChallengeAnswer>(1, duplicate).is_err());
}

#[test]
fn text_limits_count_characters_and_timestamps_validate_calendar_and_offset() {
    assert!(Id::try_from("中".repeat(128)).is_ok());
    assert!(Id::try_from("中".repeat(129)).is_err());
    for invalid in [
        "2026-02-29T09:05:00Z",
        "2026-01-01T09:05:00",
        "2026-01-01T09:05:00+24:00",
        "2026-01-01X09:05:00Z",
        "2026-01-01T09:05:00Zafter",
    ] {
        assert!(
            yiwocode_protocol::Timestamp::try_from(invalid.to_owned()).is_err(),
            "{invalid}"
        );
    }
    let timestamp = "2028-02-29T03:00:00.0123456789+05:30";
    assert_eq!(
        yiwocode_protocol::Timestamp::try_from(timestamp.to_owned())
            .unwrap()
            .as_str(),
        timestamp
    );
}
