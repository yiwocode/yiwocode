//! No callback opens files, executes code, grants permissions or invokes
//! a native adapter. Only accept a unique reject-once option from the peer.
use super::*;

pub(super) fn cancelled(key: &Value) -> Result<Line> {
    line(json!({"jsonrpc":"2.0","id":key,"result":{"outcome":{"outcome":"cancelled"}}}))
}

impl Acp {
    pub(super) fn callback(
        &mut self,
        rights: AcpFeatures,
        key: &Value,
        method: &str,
        p: &Value,
    ) -> Result<AcpEvent> {
        if !key.is_i64() {
            id(key)?;
        }
        if self.seen.len() >= 128 {
            return Err(AcpError::Limit);
        }
        if !self.seen.insert(key.to_string()) {
            return Err(AcpError::Protocol);
        }
        if method != "session/request_permission"
            || !rights.permission
            || !matches!(self.phase, Phase::Prompt | Phase::Cancel)
        {
            return Ok(AcpEvent::Reply(line(
                json!({"jsonrpc":"2.0","id":key,"error":{"code":-32601,"message":"Method not found"}}),
            )?));
        }
        if Some(id(&p["sessionId"])?) != self.session.as_deref() {
            return Err(AcpError::Protocol);
        }
        if self.phase == Phase::Cancel {
            return Ok(AcpEvent::Reply(cancelled(key)?));
        }
        if self.pending.is_some() {
            return Err(AcpError::Unsupported);
        }
        id(&p["toolCall"]["toolCallId"])?;
        let options = p["options"]
            .as_array()
            .filter(|o| !o.is_empty() && o.len() <= 16)
            .ok_or(AcpError::Protocol)?;
        let mut ids = HashSet::new();
        let mut reject = None;
        for option in options {
            let choice = id(&option["optionId"])?;
            if !ids.insert(choice) || !option["name"].is_string() {
                return Err(AcpError::Protocol);
            }
            match id(&option["kind"])? {
                "reject_once" if reject.is_none() => reject = Some(choice.to_owned()),
                "allow_once" | "allow_always" | "reject_always" => {}
                _ => return Err(AcpError::Unsupported),
            }
        }
        let request = Arc::new(Decision {
            id: key.clone(),
            reject,
        });
        self.pending = Some(request.clone());
        Ok(AcpEvent::Permission(AcpPermission(request)))
    }

    /// Reply once to the original native request. If the peer offered no
    /// reject-once choice, cancel the inquiry without inventing an option.
    pub fn reject(&mut self, access: AcpAccess<'_>, ticket: &AcpPermission) -> Result<Line> {
        if !self.rights(access)?.permission {
            return Err(AcpError::Denied);
        }
        if self.phase != Phase::Prompt
            || !self
                .pending
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, &ticket.0))
        {
            return Err(AcpError::State);
        }
        let r = &ticket.0;
        let bytes = match &r.reject {
            Some(choice) => line(
                json!({"jsonrpc":"2.0","id":r.id,"result":{"outcome":{"outcome":"selected","optionId":choice}}}),
            )?,
            None => cancelled(&r.id)?,
        };
        self.pending = None;
        Ok(bytes)
    }
}
