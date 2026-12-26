//! Require a confirmed user step, correlated tool and response streams and a matching result.
//! Strictly increasing step indices prevent late replay across turns.
use super::*;

pub(super) fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
impl Agy {
    pub(super) fn record(&mut self, v: &Value, events: &mut Vec<StreamEvent>) -> Result<()> {
        let kind = v["event"].as_str().ok_or(AgyError::Protocol)?;
        // AGY puts the required ID on init's envelope and inside later
        // payloads. Any redundant identity must agree before dispatch.
        if let (Some(outer), Some(inner)) =
            (v.get("conversation_id"), v[kind].get("conversation_id"))
            && outer != inner
        {
            return Err(AgyError::Protocol);
        }
        if v.get("error").is_some()
            || ["init", "result", "step_update"]
                .iter()
                .any(|k| *k != kind && v.get(*k).is_some())
        {
            return Err(AgyError::Protocol);
        }
        match kind {
            "init" if !self.initialized => self.initialize(v),
            "step_update" if self.initialized => self.step(&v[kind], events),
            "result" if self.initialized => self.result(&v[kind], events),
            _ => Err(AgyError::Unsupported),
        }
    }

    fn initialize(&mut self, frame: &Value) -> Result<()> {
        let id = frame["conversation_id"]
            .as_str()
            .filter(|s| uuid(s))
            .ok_or(AgyError::Protocol)?;
        let init = &frame["init"];
        if (self.resumed && id != self.identity.conversation)
            || init["cwd"] != self.identity.cwd
            || init["permission_mode"] != "request-review"
            || !init["tools"]
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string))
        {
            return Err(AgyError::Protocol);
        }
        self.identity.conversation = id.into();
        if let Some(tools) = &mut self.coding {
            tools.discover(init["tools"].as_array().ok_or(AgyError::Protocol)?);
        }
        self.initialized = true;
        Ok(())
    }

    fn step(&mut self, step: &Value, events: &mut Vec<StreamEvent>) -> Result<()> {
        let index = step["step_index"]
            .as_u64()
            .filter(|i| *i <= crate::domain::display::MAX)
            .ok_or(AgyError::Protocol)?;
        if step["conversation_id"] != self.identity.conversation
            || self.identity.last_step.is_some_and(|last| index <= last)
            || self
                .identity
                .occupied_step
                .is_some_and(|last| index <= last)
            || !step["subagent_info"].is_null()
            || !step["error"].is_null()
        {
            return Err(AgyError::Protocol);
        }
        if let Some(tools) = &mut self.coding {
            if step["step_type"] == "tool" && matches!(self.phase, Phase::Input | Phase::Response) {
                if tools.update(step, index, &self.identity.cwd)? {
                    if step["state"] == "ERROR" {
                        self.identity.occupied_step = Some(index);
                    } else {
                        self.identity.last_step = Some(index);
                    }
                }
                self.phase = Phase::Input;
                return Ok(());
            }
            if tools.active().is_some() {
                return Err(AgyError::Protocol);
            }
        }
        if !step["tool_info"].is_null() || !step["tool_name"].is_null() {
            return Err(AgyError::Protocol);
        }
        let done = match step["state"].as_str() {
            Some("DONE") => true,
            Some("ACTIVE") => false,
            _ => return Err(AgyError::Protocol),
        };
        match (step["step_type"].as_str(), self.phase) {
            (Some("user_input"), Phase::Sent) if done && step["text_delta"].is_null() => {
                events.push(StreamEvent::TurnStarted);
                self.phase = Phase::Input;
            }
            (Some("system_message"), Phase::Input) if done && step["text_delta"].is_null() => {}
            (Some("agent_response"), Phase::Input | Phase::Output(_)) => {
                if self.phase == Phase::Input {
                    self.phase = Phase::Output(index);
                    events.push(StreamEvent::MessageStarted);
                }
                if self.phase != Phase::Output(index) {
                    return Err(AgyError::Protocol);
                }
                if !step["text_delta"].is_null() {
                    let delta = step["text_delta"].as_str().ok_or(AgyError::Protocol)?;
                    if self.text.len() + delta.len() > MAX_TEXT {
                        return Err(AgyError::Limit);
                    }
                    if !delta.is_empty() {
                        self.text.push_str(delta);
                        events.push(StreamEvent::Text(delta.into()));
                    }
                }
                if done {
                    if self.text.is_empty() && self.coding.is_none() {
                        return Err(AgyError::Protocol);
                    }
                    self.phase = Phase::Response;
                    events.push(StreamEvent::MessageCompleted);
                }
            }
            (Some("checkpoint"), Phase::Response) if done && step["text_delta"].is_null() => {
                self.phase = Phase::Checkpoint;
            }
            _ => return Err(AgyError::Unsupported),
        }
        if done {
            self.identity.last_step = Some(index)
        }
        Ok(())
    }

    fn result(&mut self, result: &Value, events: &mut Vec<StreamEvent>) -> Result<()> {
        if result["conversation_id"] != self.identity.conversation {
            return Err(AgyError::Protocol);
        }
        let mut denied = false;
        if result["status"] == "SUCCESS" {
            if let Some(tools) = &mut self.coding {
                tools.finish(result)?;
                denied = tools.denied;
            } else if result
                .get("denied_actions")
                .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty))
            {
                return Err(AgyError::Protocol);
            }
        }
        match result["status"].as_str() {
            Some("SUCCESS")
                if (matches!(self.phase, Phase::Response | Phase::Checkpoint)
                    || (denied && self.phase == Phase::Input))
                    && (!self.text.is_empty() || denied)
                    && result["response"] == self.text.as_str()
                    && (result["error"].is_null() || result["error"] == "")
                    && result["finished_reason"].is_null() =>
            {
                self.text.zeroize();
                self.completed = self.completed.checked_add(1).ok_or(AgyError::Limit)?;
                self.phase = Phase::Idle;
                events.push(StreamEvent::TurnCompleted);
            }
            // The stream-json CLI reports an interruption as an ERROR,
            // including the partial text. Never infer one from exit alone.
            Some("ERROR")
                if self.interrupt_requested
                    && result["finished_reason"] == "interrupted"
                    && result["error"] == "interrupted"
                    && result["response"] == self.text.as_str() =>
            {
                if let Phase::Output(index) = self.phase {
                    // An active step is already occupied but was never DONE.
                    self.identity.occupied_step = Some(index);
                }
                if let Some(index) = self.coding.as_ref().and_then(|t| t.active()) {
                    self.identity.occupied_step = Some(index);
                }
                self.text.zeroize();
                self.phase = Phase::Interrupted;
                events.push(StreamEvent::TurnInterrupted);
            }
            Some("ERROR") if result["error"].as_str().is_some_and(|e| !e.is_empty()) => {
                self.close();
                events.push(StreamEvent::TurnFailed);
            }
            _ => return Err(AgyError::Protocol),
        }
        Ok(())
    }
}
