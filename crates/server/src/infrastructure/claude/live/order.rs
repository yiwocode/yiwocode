//! The CLI can ask permission or refuse an unread file before the trailing
//! message events. Hold one frame until the adapter verifies the complete
//! tool block and its stop reason. Never offer a ticket from the early frame.
use super::super::{Claude, ClaudeError, ClaudeEvent, Phase, StreamEvent, Value};

pub(in crate::infrastructure::claude) fn ordered(
    rpc: &mut Claude,
    early: &mut Option<Value>,
    frame: &mut Value,
) -> Result<Option<ClaudeEvent>, ClaudeError> {
    if rpc.phase == Phase::Message
        && rpc.tool.is_some()
        && matches!(frame["type"].as_str(), Some("control_request" | "user"))
    {
        if early.is_some() {
            return Err(ClaudeError::Protocol);
        }
        *early = Some(frame.take());
        return Ok(None);
    }
    let event = rpc.accept(frame)?;
    if matches!(
        event,
        Some(ClaudeEvent::Stream(StreamEvent::MessageCompleted))
    ) && let Some(deferred) = early.take()
    {
        *frame = deferred;
        return rpc.accept(frame);
    }
    Ok(event)
}
