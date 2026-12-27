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
    Reviewing {
        task: String,
        run: String,
        prompt: [u8; 32],
    },
    Reviewed {
        task: String,
        prompt: [u8; 32],
    },
    Replay {
        task: String,
        prompt: [u8; 32],
    },
    Titled,
    Started,
    Note(String, String),
    Done(String),
}

fn receipt(op: &Local, text: &str) -> Option<String> {
    match op {
        Local::Review(_)
            if !text.trim().is_empty()
                && text.len() <= 16384
                && text.split('\n').all(crate::domain::native::safe_label) =>
        {
            Some(text.to_owned())
        }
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
        use sha2::{Digest, Sha256};
        let review = matches!(op, Local::Review(_));
        let task_event =
            f["type"] == "system" && f["skip_transcript"] == true && f["ambient"] == true;
        let m = &f["message"];
        let mut run = json!({"command":op.name(),"args":op.argument()});
        let rename = matches!(op, Local::Rename(_));
        if rename {
            run["form"] = json!("note");
        }
        *self = match &*self {
            Self::Ready
                if review
                    && task_event
                    && f["subtype"] == "task_started"
                    && f["task_type"] == "local_agent"
                    && f["subagent_type"] == "general-purpose"
                    && f["description"] == "/code-review"
                    && f["is_backgrounded"] == false =>
            {
                let id = |key: &str| {
                    f[key]
                        .as_str()
                        .filter(|v| {
                            !v.is_empty()
                                && v.len() <= 128
                                && v.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                        })
                        .map(str::to_owned)
                        .ok_or(Error::Identity)
                };
                let prompt = f["prompt"]
                    .as_str()
                    .filter(|s| s.starts_with(&format!("Review target: `{}`\n\n", op.argument())))
                    .ok_or(Error::Identity)?;
                Self::Reviewing {
                    task: id("task_id")?,
                    run: id("run_id")?,
                    prompt: Sha256::digest(prompt.as_bytes()).into(),
                }
            }
            Self::Reviewing { task, run, prompt }
                if review
                    && task_event
                    && f["subtype"] == "task_notification"
                    && f["status"] == "completed"
                    && f["task_id"] == task.as_str()
                    && f["run_id"] == run.as_str()
                    && f["summary"] == "/code-review" =>
            {
                Self::Reviewed {
                    task: task.clone(),
                    prompt: *prompt,
                }
            }
            Self::Reviewed { task, prompt }
                if review
                    && f["type"] == "system"
                    && f["subtype"] == "init"
                    && f["claude_code_version"] == super::process::VERSION =>
            {
                Self::Replay {
                    task: task.clone(),
                    prompt: *prompt,
                }
            }
            Self::Replay { task, prompt }
                if review
                    && f["type"] == "user"
                    && f["agent_id"] == task.as_str()
                    && f["subagent_type"] == "general-purpose"
                    && f["parent_tool_use_id"] == "forked-command-code-review"
                    && m["role"] == "user" =>
            {
                let body = m["content"][0]["text"].as_str().ok_or(Error::Identity)?;
                let actual: [u8; 32] = Sha256::digest(body.as_bytes()).into();
                if actual != *prompt || m["content"] != json!([{"type":"text","text":body}]) {
                    return Err(Error::Identity);
                }
                Self::Started
            }
            Self::Ready if rename && title(f, &rpc.session) == Some(op.argument()) => Self::Titled,
            Self::Ready | Self::Titled
                if !review
                    && rename == matches!(self, Self::Titled)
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
                    && (if review {
                        f.get("local_command_run").is_none()
                    } else {
                        f["local_command_run"] == run
                    }) =>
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
                        == if review {
                            "code_review"
                        } else if matches!(op, Local::ListAgents) {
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
                    && (review
                        || matches!(op, Local::Recap)
                        || f["model_usage_since_last_result"] == json!({}))
                    && f["origin"].is_null()
                    && f["stop_reason"].is_null() =>
            {
                if review || matches!(op, Local::Recap) {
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
        // The review runs before its synthetic replay. Allow Stop while the agent works.
        Ok(if review {
            matches!(self, Self::Reviewing { .. })
        } else {
            matches!(self, Self::Started)
        })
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

#[test]
fn review_checks_one_foreground_agent_and_matching_receipts() {
    let id = "01234567-89ab-4cde-8123-456789abcdef";
    let model = "local";
    let op = Local::Review("text Python: n = 3 - 1".into());
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    let mut stage = Stage::default();
    let prompt = "Review target: `text Python: n = 3 - 1`\n\nReview instructions";
    let frames = [
        json!({"type":"system","subtype":"task_started","task_id":"a123","run_id":"run-1","task_type":"local_agent","subagent_type":"general-purpose","prompt":prompt,"is_backgrounded":false,"description":"/code-review","ambient":true,"skip_transcript":true}),
        json!({"type":"system","subtype":"task_notification","task_id":"a123","run_id":"run-1","status":"completed","summary":"/code-review","ambient":true,"skip_transcript":true}),
        json!({"type":"system","subtype":"init","claude_code_version":super::process::VERSION}),
        json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":prompt}]},"parent_tool_use_id":"forked-command-code-review","agent_id":"a123","subagent_type":"general-purpose"}),
        json!({"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Review note"}]},"local_command_source":"<local-command-stdout>Review note</local-command-stdout>","parent_tool_use_id":null}),
        json!({"type":"result","subtype":"success","local_command":"code_review","result":"Review note","num_turns":0,"duration_api_ms":0,"is_error":false,"permission_denials":[],"model_usage_since_last_result":{"local":{"inputTokens":3,"outputTokens":2}},"modelUsage":{"local":{"canonicalModel":"local","provider":"firstParty"}}}),
    ];
    for (index, mut frame) in frames.into_iter().enumerate() {
        frame["session_id"] = json!(id);
        frame["uuid"] = json!(id);
        let changes = match index {
            0 => vec![
                ("is_backgrounded", json!(true)),
                ("prompt", json!("wrong")),
                ("task_id", json!("")),
            ],
            1 => vec![
                ("task_id", json!("other")),
                ("run_id", json!("other")),
                ("status", json!("failed")),
            ],
            2 => vec![("claude_code_version", json!("other"))],
            3 => vec![
                ("agent_id", json!("other")),
                (
                    "message",
                    json!({"role":"user","content":[{"type":"text","text":"other"}]}),
                ),
            ],
            4 => vec![
                ("local_command_source", json!("other")),
                ("local_command_run", json!({})),
            ],
            _ => vec![
                ("result", json!("other")),
                ("model_usage_since_last_result", json!({})),
                ("local_command", json!("recap")),
                ("permission_denials", json!(["tool"])),
            ],
        };
        for (key, value) in changes {
            let mut invalid = frame.clone();
            invalid[key] = value;
            assert!(stage.observe(&mut rpc, &op, &invalid, model).is_err());
            assert!(stage.take().is_none());
        }
        let started = stage.observe(&mut rpc, &op, &frame, model).unwrap();
        assert_eq!(started, index == 0);
    }
    assert_eq!(stage.take().as_deref(), Some("Review note"));
}
