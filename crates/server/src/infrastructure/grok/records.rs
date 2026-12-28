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
        if v["type"] == "available_commands" {
            if let Some(tools) = &mut self.tools {
                tools.inventory(&v["tools"])?;
            }
            self.compactable = v["commands"]
                .as_array()
                .is_some_and(|commands| commands.iter().any(|command| command == "compact"));
            return Ok(());
        }
        // A manual compaction is a control exchange. Only its dedicated
        // completion frame, followed by a correlated end, is acceptable.
        if let Some(seen) = self.compact {
            return match v["type"].as_str() {
                Some("auto_compact_started")
                    if !seen
                        && !self.compact_started
                        && self.compactable
                        && v.get("percentage").is_some_and(Value::is_null) =>
                {
                    self.compact_started = true;
                    Ok(())
                }
                Some("auto_compact_completed") if !seen && self.compactable => {
                    self.compact = Some(true);
                    Ok(())
                }
                Some("end")
                    if seen
                        && self.compactable
                        && v.get("usage").is_none()
                        && v.get("modelUsage").is_none() =>
                {
                    self.end(v)
                }
                _ => Err(GrokError::Protocol),
            };
        }
        match v["type"].as_str() {
            Some("thought") if self.phase == Phase::Streaming => {
                let part = v["data"].as_str().ok_or(GrokError::Protocol)?;
                if self.live_model.is_some() && !part.is_empty() {
                    self.pending
                        .push_back(super::super::coding::Event::Thinking(
                            crate::domain::display::thinking::Signal::Delta(part.into()),
                        ));
                }
                Ok(())
            }
            Some("error")
                if self.live_model.is_some()
                    && self.phase == Phase::Streaming
                    && v["cwd"] == self.identity.cwd =>
            {
                // The CLI may exit here without a request ID or terminal record.
                // Surface only an advisory. Never allow continuation or resend.
                self.rate_limited = v["message"].as_str().is_some_and(|message| {
                    let message = Zeroizing::new(message.to_ascii_lowercase());
                    [
                        "rate limit",
                        "usage limit",
                        "rate_limit",
                        "rate-limit",
                        "too many requests",
                        "high load: [resource_exhausted]",
                    ]
                    .iter()
                    .any(|s| message.contains(s))
                });
                Err(GrokError::Uncertain)
            }

            Some("plan") if self.tools.is_some() && self.phase == Phase::Streaming => self
                .tools
                .as_mut()
                .ok_or(GrokError::State)?
                .plan(&v["entries"]),
            Some("tool_call" | "tool_call_update")
                if self.tools.is_some() && self.phase == Phase::Streaming =>
            {
                self.tools.as_mut().ok_or(GrokError::State)?.record(
                    v,
                    &self.identity.cwd,
                    self.text.len(),
                    &mut self.pending,
                )
            }
            Some("usage") if self.tools.is_some() => {
                // Interim notices describe individual model steps.
                readings::Counters::default().observe(&v["usage"], false)
            }
            Some("usage") => self.counters.observe(&v["usage"], false),
            Some("text") if self.phase == Phase::Streaming => {
                let part = v["data"].as_str().ok_or(GrokError::Protocol)?;
                if self.text.len() + part.len() > MAX_TEXT {
                    return Err(GrokError::Limit);
                }
                self.text.push_str(part);
                if self.live_model.is_some() && !part.is_empty() {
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
                if self.live_model.is_some() {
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
        // Build sends an empty request ID and no model totals on SIGINT.
        // This record alone authorizes neither a result nor a continuation.
        if self.tools.is_some()
            && self.phase == Phase::Streaming
            && v["stopReason"] == "cancelled"
            && v["requestId"] == ""
            && v["sessionId"] == self.identity.session
            && v["cwd"] == self.identity.cwd
            && v["usage_is_incomplete"].is_boolean()
            && v.get("modelUsage").is_none()
            && v.get("usage").is_none()
        {
            self.phase = Phase::InterruptEnd;
            return Ok(());
        }
        let request = v["requestId"]
            .as_str()
            .filter(|s| uuid(s))
            .ok_or(GrokError::Protocol)?;
        if self.compact.is_none()
            && self.live_model.is_some()
            && !v["modelUsage"].as_object().is_some_and(|m| {
                m.len() == 1
                    && self
                        .live_model
                        .as_ref()
                        .is_some_and(|id| m.contains_key(id))
            })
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
        if self.compact == Some(true) {
            if self.phase != Phase::Streaming || v["stopReason"] != "end_turn" {
                return Err(GrokError::Protocol);
            }
            self.phase = Phase::End;
            self.identity.request = Some(request.into());
            return Ok(());
        }
        self.phase = match (&self.phase, v["stopReason"].as_str()) {
            (Phase::Streaming, Some("end_turn"))
                if !self.text.is_empty() && self.tools.as_ref().is_none_or(|t| t.complete()) =>
            {
                Phase::End
            }
            (Phase::Streaming, Some("cancelled")) => Phase::Cancelled,
            (Phase::Refused, Some("cancelled")) => Phase::Denied,
            _ => return Err(GrokError::Protocol),
        };
        self.counters.observe(&v["usage"], true)?;
        self.identity.request = Some(request.into());
        Ok(())
    }
}
