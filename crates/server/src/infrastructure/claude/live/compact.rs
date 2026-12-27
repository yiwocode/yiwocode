//! A single typed manual compaction. Never copy the synthetic summary or
//! command replay into text, drafts, approvals or branch checkpoints.
use super::{Claude, Error, Result, Value, json};
use crate::infrastructure::claude::{Phase, readings};

#[derive(Clone, Copy)]
pub(super) enum Stage {
    Ready,
    Running,
    Confirmed,
    Initialized,
    Boundary,
    Summary,
    Replay,
    Finished,
}

impl Stage {
    /// Return true only on the correlated start. Receipt processing happens
    /// after the caller validates model, tools, permissions and workspace.
    pub(super) fn observe(&mut self, rpc: &mut Claude, frame: &Value) -> Result<bool> {
        if frame["session_id"] != rpc.session
            || !frame["uuid"].as_str().is_some_and(super::super::uuid)
        {
            return Err(Error::Identity);
        }
        let kind = frame["type"].as_str();
        let system = |name: &str| kind == Some("system") && frame["subtype"] == name;
        let user = || {
            kind == Some("user")
                && frame["message"]["role"] == "user"
                && frame["parent_tool_use_id"] == Value::Null
        };
        let meta = &frame["compact_metadata"];
        *self = match *self {
            Self::Ready if system("status") && frame["status"] == "compacting" => Self::Running,
            Self::Running
                if system("status")
                    && frame.get("status") == Some(&Value::Null)
                    && frame["compact_result"] == "success" =>
            {
                Self::Confirmed
            }
            Self::Confirmed
                if system("init") && frame["claude_code_version"] == super::process::VERSION =>
            {
                Self::Initialized
            }
            Self::Initialized
                if system("compact_boundary")
                    && meta["trigger"] == "manual"
                    && meta["pre_tokens"].is_u64()
                    && meta["post_tokens"].is_u64() =>
            {
                Self::Boundary
            }
            Self::Boundary
                if user() && frame["isSynthetic"] == true && frame["isReplay"] == false =>
            {
                Self::Summary
            }
            Self::Summary
                if user()
                    && frame["isReplay"] == true
                    && frame["local_command_run"] == json!({"command":"compact","args":""}) =>
            {
                Self::Replay
            }
            Self::Replay
                if kind == Some("result")
                    && frame["local_command"] == "compact"
                    && frame["subtype"] == "success"
                    && frame["is_error"] == false
                    && frame["result"] == ""
                    && frame["permission_denials"] == json!([])
                    && frame["num_turns"] == 0 =>
            {
                rpc.usage = readings::parse(&frame["usage"])?;
                rpc.phase = Phase::Complete;
                Self::Finished
            }
            _ => return Err(Error::Identity),
        };
        Ok(matches!(self, Self::Running))
    }
}

#[test]
fn claude_manual_compact_requires_the_complete_ordered_boundary_and_receipt() {
    use std::num::NonZeroU64;
    let id = "01234567-89ab-4cde-8123-456789abcdef";
    let mut frames = [
        json!({"type":"system","subtype":"status","status":"compacting"}),
        json!({"type":"system","subtype":"status","status":null,"compact_result":"success"}),
        json!({"type":"system","subtype":"init","claude_code_version":"2.1.353"}),
        json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":42,"post_tokens":8}}),
        json!({"type":"user","message":{"role":"user"},"isSynthetic":true,"isReplay":false}),
        json!({"type":"user","message":{"role":"user"},"isReplay":true,"local_command_run":{"command":"compact","args":""}}),
        json!({"type":"result","local_command":"compact","subtype":"success","result":"","permission_denials":[],"num_turns":0,"is_error":false}),
    ];
    let mut rpc = Claude::new(NonZeroU64::MIN, id, true).unwrap();
    let mut stage = Stage::Ready;
    for (i, frame) in frames.iter_mut().enumerate() {
        frame["uuid"] = json!(id);
        frame["session_id"] = json!(id);
        let mut wrong = frame.clone();
        wrong["session_id"] = json!("other");
        assert!(stage.observe(&mut rpc, &wrong).is_err());
        wrong = frame.clone();
        wrong["type"] = json!("assistant");
        assert!(stage.observe(&mut rpc, &wrong).is_err());
        if i == 3 {
            wrong = frame.clone();
            wrong["compact_metadata"]["trigger"] = json!("auto");
            assert!(stage.observe(&mut rpc, &wrong).is_err());
        }
        assert!(!rpc.completed());
        assert_eq!(stage.observe(&mut rpc, frame).unwrap(), i == 0);
        assert!(stage.observe(&mut rpc, frame).is_err());
    }
    assert!(rpc.completed());
}
