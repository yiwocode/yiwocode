//! Non-mutating SDK callbacks. A hook reply has no permission decision,
//! command, prompt, input rewrite, continuation, or user-visible payload.
use super::{
    AsyncWriteExt, ChildStdin, Claude, ClaudeError, Error, Result, Value, VecDeque, Zeroizing, json,
};

// Worktree hooks replace native lifecycle operations. Do not register
// them as observers. Claude Code decides which remaining events occur.
const EVENTS: [&str; 33] = [
    "ConfigChange",
    "CwdChanged",
    "DirectoryAdded",
    "Elicitation",
    "ElicitationResult",
    "FileChanged",
    "InstructionsLoaded",
    "Interrupt",
    "MessageDisplay",
    "Notification",
    "PermissionDenied",
    "PermissionRequest",
    "PostCompact",
    "PostModelSwitch",
    "PostToolBatch",
    "PostToolUse",
    "PostToolUseFailure",
    "PreCompact",
    "PreModelSwitch",
    "PreSkillShellCommand",
    "PreToolUse",
    "SessionEnd",
    "SessionStart",
    "Setup",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "TaskCompleted",
    "TaskCreated",
    "TeammateIdle",
    "UserPromptExpansion",
    "UserPromptSubmit",
];

pub(super) fn registration() -> Value {
    let mut hooks = json!({});
    for name in EVENTS {
        hooks[name] = json!([{"hookCallbackIds":[name]}]);
    }
    hooks
}

#[derive(Default)]
pub(super) struct Callbacks {
    wire: Zeroizing<Vec<u8>>,
    sent: usize,
    names: VecDeque<&'static str>,
    count: u16,
    displayed: bool,
    notices: u16,
}

impl Callbacks {
    pub(super) fn accept(&mut self, rpc: &mut Claude, frame: &Value) -> Result<()> {
        let req = &frame["request"];
        let input = &req["input"];
        let name = EVENTS
            .into_iter()
            .find(|n| req["callback_id"] == *n && input["hook_event_name"] == *n)
            .ok_or(Error::Identity)?;
        let id = super::super::identifier(&frame["request_id"])?;
        if frame["type"] != "control_request"
            || req["subtype"] != "hook_callback"
            || input["session_id"] != rpc.session
            || self.writing()
            || self.count >= 2048
            || !rpc.requests.insert(id.to_owned())
        {
            return Err(Error::Identity);
        }
        self.count += 1;
        // One display callback can arrive per flush. Acknowledge each ID
        // but only announce the first. Never display its delta as output.
        if name != "MessageDisplay" || !self.displayed {
            if self.notices >= 192 {
                return Err(ClaudeError::Limit.into());
            }
            self.notices += 1;
            self.displayed |= name == "MessageDisplay";
            self.names.push_back(name);
        }
        self.wire=Zeroizing::new(serde_json::to_vec(&json!({"type":"control_response","response":{"request_id":id,"subtype":"success","response":{}}})).map_err(ClaudeError::from)?);
        self.wire.push(b'\n');
        self.sent = 0;
        Ok(())
    }
    pub(super) fn writing(&self) -> bool {
        self.sent < self.wire.len()
    }

    // Retain the offset across scheduler cancellations. A second write of
    // the original prefix could corrupt a later native approval.
    pub(super) async fn flush(&mut self, stdin: &mut ChildStdin) -> Result<()> {
        let n = stdin.write(&self.wire[self.sent..]).await?;
        if n == 0 {
            return Err(ClaudeError::State.into());
        }
        self.sent += n;
        Ok(())
    }
    pub(super) fn next(&mut self) -> Option<&'static str> {
        self.names.pop_front()
    }
}

#[test]
fn claude_hook_reply_never_authorizes_a_tool_or_copies_hook_input() {
    let mut rpc = Claude::new(
        std::num::NonZeroU64::MIN,
        "01234567-89ab-4cde-8123-456789abcdef",
        true,
    )
    .unwrap();
    let mut events = Callbacks::default();
    let mut frame = json!({"type":"control_request","request_id":"once","request":{"subtype":"hook_callback","callback_id":"PermissionRequest","input":{"session_id":rpc.session,"hook_event_name":"Stop","prompt":"private","transcript_path":"private"}}});
    assert!(events.accept(&mut rpc, &frame).is_err());
    frame["request"]["input"]["hook_event_name"] = json!("PermissionRequest");
    events.accept(&mut rpc, &frame).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&events.wire).unwrap(),
        json!({"type":"control_response","response":{"request_id":"once","subtype":"success","response":{}}})
    );
    events.sent = events.wire.len();
    assert_eq!(events.next(), Some("PermissionRequest"));
    assert!(events.accept(&mut rpc, &frame).is_err());
}

#[test]
fn claude_hook_registration_observes_batches_without_replacing_worktree_operations() {
    let registered = registration();
    assert!(registered.get("WorktreeCreate").is_none());
    assert!(registered.get("WorktreeRemove").is_none());
    for event in [
        "PostToolBatch",
        "MessageDisplay",
        "Notification",
        "StopFailure",
        "InstructionsLoaded",
        "PermissionRequest",
    ] {
        assert_eq!(registered[event], json!([{"hookCallbackIds":[event]}]));
    }
}

#[test]
fn claude_hook_repeated_lines_are_acknowledged_without_repeating_status() {
    let mut rpc = Claude::new(
        std::num::NonZeroU64::MIN,
        "01234567-89ab-4cde-8123-456789abcdef",
        true,
    )
    .unwrap();
    let mut hooks = Callbacks::default();
    for n in 0..210 {
        let id = format!("line-{n}");
        let f = json!({"type":"control_request","request_id":id,"request":{"subtype":"hook_callback","callback_id":"MessageDisplay","input":{"session_id":rpc.session,"hook_event_name":"MessageDisplay","delta":"private"}}});
        hooks.accept(&mut rpc, &f).unwrap();
        let reply = serde_json::from_slice::<Value>(&hooks.wire).unwrap();
        assert_eq!(
            reply,
            json!({"type":"control_response","response":{"request_id":id,"subtype":"success","response":{}}})
        );
        hooks.sent = hooks.wire.len();
        assert_eq!(hooks.next(), (n == 0).then_some("MessageDisplay"));
    }
}
