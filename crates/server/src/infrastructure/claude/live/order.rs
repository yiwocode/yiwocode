//! Multiple tools may request permission before message_stop. Keep them in
//! native request order. Release one only after validating the whole message
//! and settling any prior decision. The native peer retains the execution.
use super::super::{Claude, ClaudeError, ClaudeEvent, Phase, StreamEvent, Value};
use std::collections::VecDeque;

fn id(frame: &Value) -> &Value {
    if frame["type"] == "control_request" {
        &frame["request"]["tool_use_id"]
    } else {
        &frame["message"]["content"][0]["tool_use_id"]
    }
}

pub(in crate::infrastructure::claude) fn ordered(
    rpc: &mut Claude,
    early: &mut VecDeque<Value>,
    frame: &mut Value,
) -> Result<Option<ClaudeEvent>, ClaudeError> {
    let control = frame["type"] == "control_request";
    if (control || frame["type"] == "user")
        && (rpc.phase == Phase::Message && rpc.tool.is_some()
            || matches!(rpc.phase, Phase::Pending | Phase::Sent)
                && (control || !rpc.tool.as_ref().is_some_and(|t| id(frame) == &t.id)))
    {
        if early.len() >= 64
            || !id(frame).is_string()
            || early
                .iter()
                .any(|f| id(f) == id(frame) || (control && f["request_id"] == frame["request_id"]))
            || (rpc.phase != Phase::Message && !rpc.waiting.iter().any(|t| id(frame) == &t.id))
        {
            return Err(ClaudeError::Protocol);
        }
        early.push_back(frame.take());
        return Ok(None);
    }
    let event = rpc.accept(frame)?;
    if matches!(
        event,
        Some(ClaudeEvent::Stream(StreamEvent::MessageCompleted))
    ) {
        for candidate in early.iter() {
            let tool = rpc
                .tool
                .iter()
                .chain(&rpc.waiting)
                .find(|t| id(candidate) == &t.id)
                .ok_or(ClaudeError::Protocol)?;
            if candidate["type"] == "control_request" {
                let req = &candidate["request"];
                let key = super::super::identifier(&candidate["request_id"])?;
                if rpc.requests.contains(key)
                    || req["subtype"] != "can_use_tool"
                    || !tool.matches(req, &req["input"])
                {
                    return Err(ClaudeError::Protocol);
                }
            }
        }
        if let Some(deferred) = early.pop_front() {
            *frame = deferred;
            return rpc.accept(frame);
        }
    }
    Ok(event)
}
