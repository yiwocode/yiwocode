//! A service asking for information after approval is a separate decision.
//! Limit the first-party renderer to closed choices. Do not relay arbitrary
//! form text, credentials or URL handshakes through a chat input.
use super::super::{Phase, identifier};
use super::{Choice, ClaudeError, Duration, Error, Event, Live, Result, Value, Zeroizing, json};
use crate::domain::native::safe_label;
use std::time::Instant;
use yiwocode_protocol::{events::snapshot::ReplyFormat, native::listing::McpTool};

const DECLINE: &str = "Decline";
const CANCEL: &str = "Cancel";
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct Forms {
    count: u8,
    pending: Option<Pending>,
}

struct Pending {
    request: String,
    key: u64,
    until: Instant,
    choices: Vec<(String, Value)>,
}

fn choices(request: &Value) -> Option<(String, Vec<(String, Value)>)> {
    let schema = &request["requested_schema"];
    if request.get("mode").is_some_and(|m| m != "form")
        || request.get("url").is_some()
        || schema["type"] != "object"
        || schema.as_object()?.keys().any(|s| {
            !matches!(
                s.as_str(),
                "type" | "properties" | "required" | "additionalProperties" | "$schema"
            )
        })
    {
        return None;
    }
    let message = request["message"].as_str()?.trim();
    if message.is_empty() || message.len() > 512 || !safe_label(message) || message.contains("://")
    {
        return None;
    }
    let props = schema["properties"].as_object()?;
    if props.len() != 1 {
        return None;
    }
    let (key, field) = props.iter().next()?;
    if key.is_empty()
        || key.len() > 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || schema["required"] != json!([key])
        || request
            .get("property_order")
            .is_some_and(|v| v != &json!([key]))
        || field
            .as_object()?
            .keys()
            .any(|s| !matches!(s.as_str(), "type" | "enum" | "title" | "description"))
    {
        return None;
    }
    let items = match field["type"].as_str()? {
        "boolean" if field.get("enum").is_none() => vec![Value::Bool(true), Value::Bool(false)],
        "string" => {
            let values = field["enum"].as_array()?;
            if values.is_empty() || values.len() > 62 || !values.iter().all(Value::is_string) {
                return None;
            }
            values.clone()
        }
        _ => return None,
    };
    let mut choices = Vec::new();
    for item in items {
        let label = match &item {
            Value::Bool(v) => v.to_string(),
            Value::String(s)
                if s.trim() == s
                    && safe_label(s)
                    && !s.is_empty()
                    && s.len() <= 128
                    && !s.contains("://") =>
            {
                s.clone()
            }
            _ => return None,
        };
        if label.eq_ignore_ascii_case(DECLINE)
            || label.eq_ignore_ascii_case(CANCEL)
            || choices.iter().any(|(n, _)| n == &label)
        {
            return None;
        }
        choices.push((label, json!({(key):item})));
    }
    Some((format!("{message}\n{key}"), choices))
}

impl Live {
    pub(super) fn elicit(&mut self, frame: &Value) -> Result<Event> {
        let Some(Choice::McpTool(item) | Choice::McpCall(item)) = &self.choice else {
            return Err(Error::Identity);
        };
        let (host, _) = McpTool::parts(&item.name).ok_or(Error::Identity)?;
        let ticket = self.ticket.as_mut().ok_or(Error::Identity)?;
        let request = &frame["request"];
        let rid = identifier(&frame["request_id"])?;
        if self.rpc.phase != Phase::Sent
            || ticket.name != item.name
            || !self
                .rpc
                .tool
                .as_ref()
                .is_some_and(|tool| tool.unconfirmed() && tool.name == item.name)
            || request["mcp_server_name"] != host
            || !self.rpc.requests.insert(rid.into())
            || self.forms.pending.is_some()
            || self.forms.count >= 8
        {
            return Err(Error::Identity);
        }
        let (prompt, choices) = choices(request).unwrap_or_else(|| {
            (
                "This form requires a native client. No data will be provided.".into(),
                Vec::new(),
            )
        });
        let mut options: Vec<_> = choices.iter().map(|(n, _)| n.clone()).collect();
        options.extend([DECLINE.to_owned(), CANCEL.to_owned()]);
        let format = ReplyFormat::Select { options };
        if !format.valid() {
            return Err(Error::Identity);
        }
        self.forms.count += 1;
        let key = 1024 + u64::from(self.forms.count);
        let prior = std::mem::replace(&mut ticket.key, key);
        self.forms.pending = Some(Pending {
            key,
            request: rid.into(),
            until: Instant::now() + TIMEOUT,
            choices,
        });
        self.pending.push_back(Event::Question{key,count:1,timeout:TIMEOUT,format:Some(format),
            detail:format!("Claude Code · MCP · {}\n{prompt}\nYour selection goes to the service. Never provide credentials.\n{}",item.name,super::review::recipient(self.choice.as_ref()))});
        Ok(Event::Resolved(prior))
    }
}

impl Forms {
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn answer(&mut self, key: u64, value: &str) -> Result<Zeroizing<Vec<u8>>> {
        let form = self
            .pending
            .as_ref()
            .filter(|p| p.key == key && p.until > Instant::now())
            .ok_or(Error::Identity)?;
        let result = match value {
            DECLINE => json!({"action":"decline"}),
            CANCEL => json!({"action":"cancel"}),
            other => {
                let (_, content) = form
                    .choices
                    .iter()
                    .find(|(label, _)| label == other)
                    .ok_or(Error::Identity)?;
                json!({"action":"accept","content":content})
            }
        };
        let frame = json!({"type":"control_response","response":{"subtype":"success","request_id":form.request,"response":result}});
        let mut wire = Zeroizing::new(serde_json::to_vec(&frame).map_err(ClaudeError::from)?);
        wire.push(b'\n');
        self.pending = None;
        Ok(wire)
    }
}

#[test]
fn claude_mcp_form_preserves_typed_values_and_consumes_one_decision() {
    let mut request = json!({"message":"Choose","requested_schema":{"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"]}});
    let (_, values) = choices(&request).unwrap();
    let mut forms = Forms {
        count: 1,
        pending: Some(Pending {
            key: 12,
            request: "request".into(),
            until: Instant::now() + TIMEOUT,
            choices: values,
        }),
    };
    assert!(forms.answer(11, "true").is_err());
    assert!(forms.answer(12, "other").is_err());
    let reply: Value = serde_json::from_slice(&forms.answer(12, "false").unwrap()).unwrap();
    assert_eq!(
        reply["response"]["response"],
        json!({"action":"accept","content":{"ok":false}})
    );
    assert!(forms.answer(12, "true").is_err());
    for field in [
        json!({"type":"string"}),
        json!({"type":"string","enum":["Cancel"]}),
        json!({"type":"string","enum":["x","x"]}),
        json!({"type":"string","format":"password"}),
    ] {
        request["requested_schema"]["properties"]["ok"] = field;
        assert!(choices(&request).is_none());
    }
}
