//! Correlate zero-turn built-ins with their exact synthetic note and final receipt.
use super::{Claude, Error, Result, Value, json};
use yiwocode_protocol::native::local::Local;

pub(super) fn offered(data: &Value, name: &str) -> bool {
    let mut matches = data["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["name"] == name);
    matches.next().is_some_and(|c| c["builtin"] == true) && matches.next().is_none()
}

pub(super) fn title<'a>(frame: &'a Value, session: &str) -> Option<&'a str> {
    let value = frame["title"].as_str()?;
    (frame["type"] == "system"
        && frame["subtype"] == "session_title_changed"
        && frame["session_id"] == session
        && frame["uuid"].as_str().is_some_and(super::super::uuid)
        && !value.is_empty()
        && !value.contains(char::is_control))
    .then_some(value)
}

#[derive(Default)]
pub(super) enum Stage {
    #[default]
    Ready,
    Titled,
    Started,
    Note(String, String),
    Done(String),
}

fn receipt(op: &Local, text: &str) -> Option<String> {
    match op {
        Local::Recap
            if !text.trim().is_empty()
                && text.len() <= 4096
                && crate::domain::native::safe_label(text) =>
        {
            Some(text.to_owned())
        }
        Local::ListAgents if text == "No subagents, teammates or other Claude sessions." => {
            Some(text.to_owned())
        }
        Local::Rename(s) if text == format!("Session renamed to: {s}") => Some(text.to_owned()),
        Local::Color(s) if text == format!("Session color set to: {s}") => Some(text.to_owned()),
        Local::Goal if text == "No goal set. Usage: `/goal <condition>`" => {
            Some("No goal set".into())
        }
        Local::Goal if text.starts_with("Goal active: ") => Some("Goal active".into()),
        Local::ClearGoal if text == "No goal set" => Some(text.to_owned()),
        Local::ClearGoal if text.starts_with("Goal cleared: ") => Some("Goal cleared".into()),
        _ => None,
    }
}
impl Stage {
    pub(super) fn take(&mut self) -> Option<String> {
        if let Self::Done(text) = self {
            Some(std::mem::take(text))
        } else {
            None
        }
    }
    pub(super) fn observe(
        &mut self,
        rpc: &mut Claude,
        op: &Local,
        f: &Value,
        model: &str,
    ) -> Result<bool> {
        if f["session_id"] != rpc.session || !f["uuid"].as_str().is_some_and(super::super::uuid) {
            return Err(Error::Identity);
        }
        let m = &f["message"];
        let mut run = json!({"command":op.name(),"args":op.argument()});
        let rename = matches!(op, Local::Rename(_));
        if rename {
            run["form"] = json!("note");
        }
        *self = match &*self {
            Self::Ready if rename && title(f, &rpc.session) == Some(op.argument()) => Self::Titled,
            Self::Ready | Self::Titled
                if rename == matches!(self, Self::Titled)
                    && f["type"] == "system"
                    && f["subtype"] == "init"
                    && f["claude_code_version"] == super::process::VERSION =>
            {
                Self::Started
            }
            Self::Started
                if f["type"] == "assistant"
                    && m["model"] == "<synthetic>"
                    && m["role"] == "assistant"
                    && f.get("parent_tool_use_id") == Some(&Value::Null)
                    && f["local_command_run"] == run =>
            {
                let content = &m["content"];
                let text = content[0]["text"].as_str().ok_or(Error::Identity)?;
                if content != &json!([{"type":"text","text":text}])
                    || f["local_command_source"]
                        != format!("<local-command-stdout>{text}</local-command-stdout>")
                {
                    return Err(Error::Identity);
                }
                Self::Note(text.to_owned(), receipt(op, text).ok_or(Error::Identity)?)
            }
            Self::Note(text, visible)
                if f["type"] == "result"
                    && f["local_command"]
                        == if matches!(op, Local::ListAgents) {
                            "list_agents"
                        } else {
                            op.name()
                        }
                    && f["result"] == text.as_str()
                    && f["subtype"] == "success"
                    && f["is_error"] == false
                    && f["permission_denials"] == json!([])
                    && f["num_turns"] == 0
                    && f["duration_api_ms"] == 0
                    && (matches!(op, Local::Recap)
                        || f["model_usage_since_last_result"] == json!({}))
                    && f["origin"].is_null()
                    && f["stop_reason"].is_null() =>
            {
                if matches!(op, Local::Recap) {
                    let rows = f["model_usage_since_last_result"]
                        .as_object()
                        .ok_or(Error::Identity)?;
                    if rows.len() != 1 {
                        return Err(Error::Identity);
                    }
                    let row = rows.get(model).ok_or(Error::Identity)?;
                    if !row["outputTokens"].is_u64() || !row["inputTokens"].is_u64() {
                        return Err(Error::Identity);
                    }
                    rpc.usage = super::super::readings::parse(
                        &json!({"input_tokens":row["inputTokens"],"output_tokens":row["outputTokens"],"cache_read_input_tokens":row["cacheReadInputTokens"],"cache_creation_input_tokens":row["cacheCreationInputTokens"]}),
                    )?;
                }
                rpc.phase = super::super::Phase::Complete;
                Self::Done(visible.clone())
            }
            _ => return Err(Error::Identity),
        };
        Ok(matches!(self, Self::Started))
    }
}

#[test]
fn claude_local_rejects_ambiguous_or_contradictory_receipts() {
    let id = "01234567-89ab-4cde-8123-456789abcdef";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    let op = Local::Color("blue".into());
    assert!(!offered(
        &json!({"commands":[{"name":"color","builtin":true},{"name":"color"}]}),
        "color"
    ));
    assert!(receipt(&Local::ListAgents, "Error: unknown response").is_none());
    assert!(receipt(&op, "Session color set to: green").is_none());
    assert_eq!(
        receipt(&Local::Goal, "Goal active: private").as_deref(),
        Some("Goal active")
    );
    let mut stage = Stage::Note("Session color set to: blue".into(), "blue".into());
    let good = json!({"session_id":id,"uuid":id,"type":"result","local_command":"color","result":"Session color set to: blue","subtype":"success","is_error":false,"permission_denials":[],"num_turns":0,"duration_api_ms":0,"model_usage_since_last_result":{}});
    for (key, value) in [
        ("result", json!("blue")),
        ("local_command", json!("goal")),
        ("num_turns", json!(1)),
        ("is_error", json!(true)),
        ("duration_api_ms", json!(1)),
    ] {
        let mut bad = good.clone();
        bad[key] = value;
        assert!(stage.observe(&mut rpc, &op, &bad, "model").is_err());
        assert!(!rpc.completed() && stage.take().is_none());
    }
    assert!(!stage.observe(&mut rpc, &op, &good, "model").unwrap());
    assert!(rpc.completed());
}
