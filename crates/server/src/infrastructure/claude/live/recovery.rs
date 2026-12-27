//! On resume, 2.1.353 may announce a previously interrupted job before
//! answering initialize. No user input, tool results or model output belong
//! here. The record never confirms an earlier attempt or starts a turn.
use super::super::identifier;
use super::{Error, Path, Result, Value, json};

#[derive(Default)]
pub(super) enum Replay {
    #[default]
    None,
    Stopped,
    Init,
    Empty,
}

impl Replay {
    pub(super) fn complete(&self) -> bool {
        matches!(self, Self::None | Self::Empty)
    }
    pub(super) fn accept(
        &mut self,
        v: &Value,
        session: &str,
        root: &Path,
        model: &str,
    ) -> Result<()> {
        if v["session_id"] != session || !v["parent_tool_use_id"].is_null() {
            return Err(Error::Identity);
        }
        *self = match self {
            Self::None
                if v["type"] == "system"
                    && v["subtype"] == "task_notification"
                    && (v.get("reason").is_none() || v["reason"] == "unfinished_at_resume")
                    && v["status"] == "stopped" =>
            {
                identifier(&v["task_id"])?;
                identifier(&v["tool_use_id"])?;
                Self::Stopped
            }
            Self::Stopped
                if v["type"] == "system"
                    && v["subtype"] == "init"
                    && v["claude_code_version"] == super::process::VERSION
                    && v["model"] == model
                    && v["permissionMode"] == "default"
                    && v["apiKeySource"] == super::process::key_source()
                    && v["cwd"].as_str().map(Path::new) == Some(root)
                    && v["mcp_servers"] == json!([]) =>
            {
                Self::Init
            }
            Self::Init if empty(v, model) => Self::Empty,
            _ => return Err(Error::Identity),
        };
        Ok(())
    }
}

// A restored clean stop includes the previous session totals, whereas
// an interrupted write can leave no totals. Do not charge either replay.
fn empty(v: &Value, model: &str) -> bool {
    let historical = v["modelUsage"]
        .as_object()
        .is_some_and(|models| models.len() == 1 && models.get(model).is_some_and(Value::is_object));
    v["type"] == "result"
        && v["subtype"] == "success"
        && v["origin"] == json!({"kind":"task-notification"})
        && v["num_turns"] == 0
        && v["is_error"] == false
        && v["result"] == ""
        && (v["modelUsage"] == json!({}) && v["total_cost_usd"].as_f64() == Some(0.0)
            || historical
                && v["duration_api_ms"] == 0
                && v["model_usage_since_last_result"] == json!({})
                && v["total_cost_usd"].as_f64().is_some_and(|n| n >= 0.0))
        && v["permission_denials"] == json!([])
        && v["error"].is_null()
        && v["stop_reason"].is_null()
        && [
            "input_tokens",
            "output_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]
        .iter()
        .all(|k| v["usage"][k] == 0)
}

#[test]
fn claude_resume_consumes_only_an_ordered_empty_interruption_notice() {
    let mut replay = Replay::default();
    let stopped = json!({"type":"system","subtype":"task_notification","reason":"unfinished_at_resume","session_id":"a","status":"stopped","task_id":"j","tool_use_id":"u"});
    let init = json!({"type":"system","subtype":"init","cwd":"/repo","claude_code_version":"2.1.353","session_id":"a","apiKeySource":"ANTHROPIC_API_KEY","model":"m","permissionMode":"default","mcp_servers":[]});
    let empty = json!({"type":"result","subtype":"success","origin":{"kind":"task-notification"},"num_turns":0,"session_id":"a","is_error":false,"result":"","modelUsage":{},"total_cost_usd":0,"permission_denials":[],"usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}});
    let root = Path::new("/repo");
    assert!(replay.accept(&stopped, "b", root, "m").is_err());
    assert!(replay.accept(&empty, "a", root, "m").is_err());
    replay.accept(&stopped, "a", root, "m").unwrap();
    assert!(!replay.complete());
    replay.accept(&init, "a", root, "m").unwrap();
    let mut sent = empty.clone();
    sent["usage"]["output_tokens"] = json!(1);
    assert!(replay.accept(&sent, "a", root, "m").is_err());
    let mut history = empty.clone();
    history["modelUsage"] = json!({"m":{"inputTokens":20,"outputTokens":4,"costUSD":0.05}});
    history["total_cost_usd"] = json!(0.05);
    history["duration_api_ms"] = json!(0);
    history["model_usage_since_last_result"] = json!({"m":{"inputTokens":1}});
    assert!(replay.accept(&history, "a", root, "m").is_err());
    history["model_usage_since_last_result"] = json!({});
    assert!(replay.accept(&history, "a", root, "wrong").is_err());
    replay.accept(&history, "a", root, "m").unwrap();
    assert!(replay.complete());
    assert!(replay.accept(&stopped, "a", root, "m").is_err());
}
