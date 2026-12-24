//! Validate selected native event fields and keep raw tool output private.
use super::*;

impl Grok {
    pub(super) fn record(&mut self, v: &Value) -> Result<()> {
        if !v["error"].is_null()
            || (v["type"] != "end" && v.get("requestId").is_some())
            || v.get("sessionId")
                .is_some_and(|id| *id != self.identity.session)
            || v.get("cwd").is_some_and(|cwd| *cwd != self.identity.cwd)
        {
            return Err(GrokError::Protocol);
        }
        match v["type"].as_str() {
            Some("thought") if self.phase == Phase::Streaming => {
                let part = v["data"].as_str().ok_or(GrokError::Protocol)?;
                if self.live && !part.is_empty() {
                    self.pending
                        .push_back(super::super::coding::Event::Thinking(
                            crate::domain::display::thinking::Signal::Delta(part.into()),
                        ));
                }
                Ok(())
            }
            Some("available_commands") => Ok(()),
            Some("usage") => self.counters.observe(&v["usage"], false),
            Some("text") if self.phase == Phase::Streaming => {
                let part = v["data"].as_str().ok_or(GrokError::Protocol)?;
                if self.text.len() + part.len() > MAX_TEXT {
                    return Err(GrokError::Limit);
                }
                self.text.push_str(part);
                if self.live && !part.is_empty() {
                    self.pending
                        .push_back(super::super::coding::Event::Text(part.into()));
                }
                Ok(())
            }
            Some("tool_call")
                if self.phase == Phase::Streaming
                    && v["kind"] == "write"
                    && v["toolName"] == "write"
                    && v["status"] == "pending" =>
            {
                let id = v["toolCallId"]
                    .as_str()
                    .filter(|s| {
                        !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
                    })
                    .ok_or(GrokError::Protocol)?;
                self.phase = Phase::Pending(id.into());
                if self.live {
                    self.pending
                        .push_back(super::super::coding::Event::Thinking(
                            crate::domain::display::thinking::Signal::Transition,
                        ));
                }
                Ok(())
            }
            Some("tool_call_update") => self.update(v),
            Some("end") => self.end(v),
            _ => Err(GrokError::Unsupported),
        }
    }

    fn update(&mut self, v: &Value) -> Result<()> {
        let Phase::Pending(id) = &self.phase else {
            return Err(GrokError::Protocol);
        };
        if v["toolCallId"] != *id || !v["rawOutput"].is_null() {
            return Err(GrokError::Protocol);
        }
        let [block] = v["content"]
            .as_array()
            .ok_or(GrokError::Protocol)?
            .as_slice()
        else {
            return Err(GrokError::Protocol);
        };
        if v.get("status").is_some_and(Value::is_null) && block["type"] == "diff" {
            return Ok(());
        }
        if v["status"] != "failed"
            || block["type"] != "content"
            || block["content"]["type"] != "text"
            || block["content"]["text"] != "User cancelled the execution for tool `write`"
        {
            return Err(GrokError::Protocol);
        }
        self.phase = Phase::Refused;
        Ok(())
    }

    fn end(&mut self, v: &Value) -> Result<()> {
        let request = v["requestId"]
            .as_str()
            .filter(|s| uuid(s))
            .ok_or(GrokError::Protocol)?;
        if self.live
            && !v["modelUsage"]
                .as_object()
                .is_some_and(|m| m.len() == 1 && m.contains_key(crate::domain::native::GROK_MODEL))
            || v["sessionId"] != self.identity.session
            || v["cwd"] != self.identity.cwd
            || self
                .identity
                .request
                .as_deref()
                .is_some_and(|old| old.eq_ignore_ascii_case(request))
        {
            return Err(GrokError::Protocol);
        }
        self.phase = match (&self.phase, v["stopReason"].as_str()) {
            (Phase::Streaming, Some("end_turn")) if !self.text.is_empty() => Phase::End,
            (Phase::Streaming, Some("cancelled")) => Phase::Cancelled,
            (Phase::Refused, Some("cancelled")) => Phase::Denied,
            _ => return Err(GrokError::Protocol),
        };
        self.counters.observe(&v["usage"], true)?;
        self.identity.request = Some(request.into());
        Ok(())
    }
}
