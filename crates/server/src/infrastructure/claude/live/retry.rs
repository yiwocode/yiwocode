//! A retry is native progress within a live turn. Never schedule another
//! dispatch in response, or reflect provider diagnostics in the session.
use super::super::{Phase, uuid};
use super::{Error, Result, Value};

pub(super) fn notice(frame: &Value, session: &str, phase: Phase) -> Result<Option<String>> {
    if frame["type"] != "system" || frame["subtype"] != "api_retry" {
        return Ok(None);
    }
    if !matches!(phase, Phase::Ready | Phase::Message)
        || frame["session_id"] != session
        || !frame["uuid"].as_str().is_some_and(uuid)
        || !frame["parent_tool_use_id"].is_null()
        || !matches!(
            frame["error"].as_str(),
            Some(
                "authentication_failed"
                    | "oauth_org_not_allowed"
                    | "account_on_hold"
                    | "verification_required"
                    | "billing_error"
                    | "rate_limit"
                    | "overloaded"
                    | "invalid_request"
                    | "model_not_found"
                    | "server_error"
                    | "unknown"
                    | "max_output_tokens"
                    | "cloud_credential_error"
            )
        )
        || !frame
            .get("error_status")
            .is_some_and(|s| s.is_null() || s.as_u64().is_some_and(|n| (400..=599).contains(&n)))
    {
        return Err(Error::Identity);
    }
    let attempt = frame["attempt"].as_u64().ok_or(Error::Identity)?;
    let max = frame["max_retries"].as_u64().ok_or(Error::Identity)?;
    let ms = frame["retry_delay_ms"].as_u64().ok_or(Error::Identity)?;
    if attempt == 0 || attempt > max || max > u32::MAX.into() || ms > u32::MAX.into() {
        return Err(Error::Identity);
    }
    Ok(Some(format!(
        "Retry {attempt} of {max} · No need to resend.\nScheduled delay {ms} ms."
    )))
}

#[test]
fn claude_retry_requires_a_live_session_and_consistent_counters() {
    use serde_json::json;
    let id = "a42f2821-a188-4be1-bc98-a1bd6a58c1ae";
    let frame = json!({"type":"system","subtype":"api_retry","uuid":"b8c6c72a-aac7-4b70-ab91-8ca1b383fe59","session_id":id,"error":"overloaded","error_status":529,"attempt":1,"max_retries":10,"retry_delay_ms":1100,"diagnostic":"private"});
    for phase in [Phase::Ready, Phase::Message] {
        let text = notice(&frame, id, phase).unwrap().unwrap();
        assert!(text.contains("1 of 10") && text.contains("1100 ms") && !text.contains("private"));
    }
    assert!(notice(&frame, "other", Phase::Ready).is_err());
    for phase in [
        Phase::Init,
        Phase::Complete,
        Phase::Permission,
        Phase::Pending,
        Phase::Sent,
        Phase::Lost,
    ] {
        assert!(notice(&frame, id, phase).is_err());
    }
    for (key, v) in [
        ("attempt", json!(0)),
        ("max_retries", json!(0)),
        ("error_status", json!(200)),
        ("error", json!("private")),
        ("retry_delay_ms", json!(-1)),
        ("parent_tool_use_id", json!("tool")),
        ("uuid", json!("not a uuid")),
    ] {
        let mut bad = frame.clone();
        bad[key] = v;
        assert!(notice(&bad, id, Phase::Ready).is_err());
    }
}
