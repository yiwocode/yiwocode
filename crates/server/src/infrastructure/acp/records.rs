//! Response correlation and staged, text-only history projection.
use super::*;

impl ModelExpectation {
    // A config update is a replacement list. Omission does not switch a
    // model. A declared selection must agree with the original host target.
    pub(super) fn accepts_options(&self, options: &Value) -> bool {
        let Some(rows) = options.as_array() else {
            return false;
        };
        let mut selected = false;
        for row in rows {
            let Some(option) = row["id"].as_str().filter(|s| identifier(s)) else {
                return false;
            };
            let category = match row.get("category") {
                None | Some(Value::Null) => "",
                Some(Value::String(name)) => name.as_str(),
                _ => return false,
            };
            if option.eq_ignore_ascii_case("model") || category.eq_ignore_ascii_case("model") {
                let Self::Named(expected) = self else {
                    return false;
                };
                if selected || row["currentValue"].as_str() != Some(expected.as_str()) {
                    return false;
                }
                selected = true;
            }
        }
        true
    }
}

fn flag(v: &Value, key: &str) -> Result<bool> {
    match v.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(AcpError::Protocol),
    }
}

// ACP permits absent or null annotations. An explicit audience must
// contain the user and consist entirely of understood roles.
fn visible(content: &Value) -> Result<bool> {
    let annotations = &content["annotations"];
    if !annotations.is_null() && !annotations.is_object() {
        return Err(AcpError::Protocol);
    }
    match &annotations["audience"] {
        Value::Null => Ok(true),
        Value::Array(roles)
            if roles
                .iter()
                .all(|role| role == "user" || role == "assistant") =>
        {
            Ok(roles.iter().any(|role| role == "user"))
        }
        _ => Err(AcpError::Protocol),
    }
}

impl Acp {
    /// Receive one bounded LF-terminated stdout record with fresh server
    /// authorization. The host caps its reader and stops the peer on error.
    pub fn receive(
        &mut self,
        generation: u64,
        access: AcpAccess<'_>,
        bytes: &[u8],
    ) -> Result<Option<AcpEvent>> {
        self.tools.event = None;
        let result = self.record(generation, access, bytes);
        if result.is_err() {
            self.close()
        }
        result
    }

    fn record(
        &mut self,
        generation: u64,
        access: AcpAccess<'_>,
        bytes: &[u8],
    ) -> Result<Option<AcpEvent>> {
        if generation != self.generation.get()
            || matches!(self.phase, Phase::Fresh | Phase::Settled | Phase::Closed)
        {
            return Err(AcpError::State);
        }
        let rights = self.rights(access)?;
        if !rights.context {
            self.context = None;
        }
        if (self.phase == Phase::Loading && !rights.history)
            || (self.phase == Phase::Creating && access.session.is_some())
        {
            return Err(AcpError::Denied);
        }
        self.records += 1;
        if self.records > 4096 || bytes.len() > MAX_FRAME {
            return Err(AcpError::Limit);
        }
        let body = bytes
            .strip_suffix(b"\n")
            .filter(|b| !b.contains(&b'\n'))
            .ok_or(AcpError::Protocol)?;
        let v = yiwocode_protocol::checked_json(body)?;
        if v["jsonrpc"] != "2.0" {
            return Err(AcpError::Protocol);
        }
        if let Some(error) = v.get("error") {
            if matches!(self.phase, Phase::Creating | Phase::Loading)
                && v["id"].as_u64() == Some(2)
                && ["method", "result", "params"]
                    .iter()
                    .all(|k| v.get(*k).is_none())
                && error["code"].as_i64() == Some(-32000)
                && error["message"].is_string()
            {
                return Err(AcpError::Login);
            }
            return Err(AcpError::Protocol);
        }
        if let Some(method) = v.get("method") {
            if v.get("result").is_some() {
                return Err(AcpError::Protocol);
            }
            let method = id(method)?;
            if let Some(key) = v.get("id") {
                if self.proof.is_some() {
                    return Err(AcpError::Denied);
                }
                return self.callback(rights, key, method, &v["params"]).map(Some);
            }
            return match method {
                "session/update" => self.update(&v["params"], rights.context),
                _ if self.proof.is_some() => Err(AcpError::Protocol),
                _ => Ok(None),
            };
        }
        let request = v["id"].as_u64().ok_or(AcpError::Protocol)?;
        if !v["result"].is_object() || v.get("params").is_some() {
            return Err(AcpError::Protocol);
        }
        let result = &v["result"];
        match (self.phase, request) {
            (Phase::Initializing, 1) => {
                if result["protocolVersion"].as_u64() != Some(1) {
                    return Err(AcpError::Unsupported);
                }
                let caps = &result["agentCapabilities"];
                let prompt = &caps["promptCapabilities"];
                if (!caps.is_null() && !caps.is_object())
                    || (!prompt.is_null() && !prompt.is_object())
                {
                    return Err(AcpError::Protocol);
                }
                // Cancellation and permission requests are v1 core interactions.
                // Only history and embedded context need extra peer declarations.
                self.peer_load = flag(caps, "loadSession")?;
                self.features = rights.intersect(AcpFeatures {
                    history: self.peer_load,
                    embedded: flag(prompt, "embeddedContext")?,
                    cancel: true,
                    permission: true,
                    // No dedicated v1 handshake bit for usage_update.
                    context: true,
                });
                self.phase = Phase::Connected;
                Ok(Some(AcpEvent::Negotiated(self.features)))
            }
            (Phase::Creating | Phase::Loading, 2) => {
                if self.phase == Phase::Creating {
                    self.session = Some(id(&result["sessionId"])?.into());
                }
                let session = self.session.clone().ok_or(AcpError::State)?;
                if result.get("sessionId").is_some_and(|s| *s != session) {
                    return Err(AcpError::Protocol);
                }
                if let Some(proof) = self.proof.take() {
                    if !proof.complete() {
                        return Err(AcpError::Protocol);
                    }
                    self.remaining = MAX_TEXT;
                }
                self.phase = Phase::Ready;
                Ok(Some(AcpEvent::Ready {
                    session,
                    history: std::mem::take(&mut self.history),
                }))
            }
            (Phase::Prompt | Phase::Cancel, id)
                if id == self.prompt_id && self.pending.is_none() =>
            {
                let event = match (self.phase, result["stopReason"].as_str()) {
                    (_, Some("cancelled")) => AcpEvent::Interrupted,
                    (Phase::Prompt, Some("end_turn")) => AcpEvent::Completed,
                    (Phase::Prompt, Some("refusal" | "max_tokens" | "max_turn_requests")) => {
                        AcpEvent::Failed
                    }
                    _ => return Err(AcpError::Protocol),
                };
                if matches!(event, AcpEvent::Completed) && self.tools.unfinished() {
                    return Err(AcpError::Protocol);
                }
                self.tools.interrupt();
                self.phase = Phase::Settled;
                self.context = None;
                Ok(Some(event))
            }
            _ => Err(AcpError::Protocol),
        }
    }

    fn update(&mut self, p: &Value, enabled: bool) -> Result<Option<AcpEvent>> {
        if Some(id(&p["sessionId"])?) != self.session.as_deref() {
            return Err(AcpError::Protocol);
        }
        let u = &p["update"];
        let user = match id(&u["sessionUpdate"])? {
            "tool_call" | "tool_call_update"
                if matches!(self.phase, Phase::Prompt | Phase::Cancel) =>
            {
                self.tools.receive(u, u["sessionUpdate"] == "tool_call")?;
                return Ok(None);
            }
            "agent_message_chunk" => false,
            "user_message_chunk" if self.phase == Phase::Loading => true,
            "agent_thought_chunk" if self.proof.is_some() => return Err(AcpError::Unsupported),
            "agent_thought_chunk" => {
                let content = &u["content"];
                if self.phase == Phase::Prompt
                    && content["type"] == "text"
                    && visible(content)?
                    && let Some(text) = content["text"].as_str()
                {
                    self.thought = Some(Zeroizing::new(text.into()));
                }
                return Ok(None);
            }
            "config_option_update" => {
                if let Some(expected) = &self.expected_model
                    && !expected.accepts_options(&u["configOptions"])
                {
                    return Err(AcpError::Protocol);
                }
                return Ok(None);
            }
            "available_commands_update" | "current_mode_update" | "session_info_update" => {
                return Ok(None);
            }
            "usage_update" => {
                if self.phase == Phase::Prompt {
                    let used = u["used"].as_u64().ok_or(AcpError::Protocol)?;
                    let size = u["size"]
                        .as_u64()
                        .filter(|&n| n > 0 && used <= n)
                        .ok_or(AcpError::Protocol)?;
                    self.context = enabled.then_some((used, size));
                }
                return Ok(None);
            }
            _ => return Err(AcpError::Unsupported),
        };
        if matches!(self.phase, Phase::Ready | Phase::Cancel) {
            return Ok(None);
        }
        if u["content"]["type"] != "text" {
            return Err(AcpError::Unsupported);
        }
        let text = u["content"]["text"].as_str().ok_or(AcpError::Protocol)?;
        self.remaining = self
            .remaining
            .checked_sub(text.len())
            .ok_or(AcpError::Limit)?;
        if let Some(proof) = &mut self.proof {
            if !visible(&u["content"])? {
                return Err(AcpError::Denied);
            }
            proof.accept(user, u.get("messageId"), text)?;
            return Ok(None);
        }
        if !visible(&u["content"])? {
            return Ok(None);
        }
        if self.phase == Phase::Prompt {
            return Ok(Some(AcpEvent::Text(text.into())));
        }
        if self.phase != Phase::Loading {
            return Err(AcpError::Protocol);
        }
        let key = id(&u["messageId"])?;
        if let Some(last) = self.history.last_mut().filter(|last| last.id == key) {
            if last.user != user {
                return Err(AcpError::Protocol);
            }
            last.text.push_str(text);
        } else {
            if self.history.len() >= 128 {
                return Err(AcpError::Limit);
            }
            if self.history.iter().any(|h| h.id == key) {
                return Err(AcpError::Protocol);
            }
            self.history.push(AcpHistory {
                id: key.into(),
                user,
                text: text.into(),
            });
        }
        Ok(None)
    }
}
