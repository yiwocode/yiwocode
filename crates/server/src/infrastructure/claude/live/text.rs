//! Import only complete, linear Claude text exchanges reviewed by the host.
//! The original native file remains authoritative for resume.
use super::{Error, Result, process};
use crate::infrastructure::history::Message;
use serde_json::Value;
use std::{collections::HashSet, path::Path};
use zeroize::Zeroizing;

pub(super) fn transcript(
    bytes: &[u8],
    cwd: &Path,
    native: &str,
    model: &str,
) -> Result<Vec<Message>> {
    let mut messages = Vec::new();
    let mut ids = HashSet::new();
    let mut previous = Value::Null;
    let mut thinking = false;
    let directory = cwd.to_str().ok_or(Error::Identity)?;
    for (position, line) in bytes
        .strip_suffix(b"\n")
        .ok_or(Error::Identity)?
        .split(|c| *c == b'\n')
        .enumerate()
    {
        if position >= 512 {
            return Err(Error::Identity);
        }
        let row: Value = serde_json::from_slice(line).map_err(Error::Transcript)?;
        if row["sessionId"] != native {
            return Err(Error::Identity);
        }
        let kind = row["type"].as_str().ok_or(Error::Identity)?;
        match kind {
            "agent-setting" | "api-request-route" | "queue-operation" | "atis-latch"
            | "api-request-shape" | "api-request-blob" | "api-request" | "last-prompt"
            | "cost-state" | "mode"
                if row.get("parentUuid").is_none() =>
            {
                continue;
            }
            "assistant" | "user" | "attachment" => (),
            _ => return Err(Error::Identity),
        }
        let uuid = row["uuid"]
            .as_str()
            .filter(|s| super::super::uuid(s))
            .ok_or(Error::Identity)?;
        if !ids.insert(uuid.to_owned())
            || row.get("parentUuid") != Some(&previous)
            || row["isSidechain"] != false
            || row.get("isMeta").is_some_and(|v| v != false)
            || row["version"] != process::VERSION
            || row["cwd"] != directory
        {
            return Err(Error::Identity);
        }
        previous = row["uuid"].clone();
        let user = messages.len().is_multiple_of(2);
        if kind == "attachment" {
            if user
                || thinking
                || !matches!(
                    row["attachment"]["type"].as_str(),
                    Some(
                        "sandbox_instructions"
                            | "environment"
                            | "model"
                            | "session_context"
                            | "date"
                            | "remote_session_change"
                    )
                )
            {
                return Err(Error::Identity);
            }
            continue;
        }
        let role = if user { "user" } else { "assistant" };
        let message = &row["message"];
        if kind != role || message["role"] != role || messages.len() >= 20 {
            return Err(Error::Identity);
        }
        let text = if user {
            message["content"].as_str().ok_or(Error::Identity)?
        } else {
            if row["requestedModel"] != model || message["stop_reason"] != "end_turn" {
                return Err(Error::Identity);
            }
            let [block] = message["content"]
                .as_array()
                .ok_or(Error::Identity)?
                .as_slice()
            else {
                return Err(Error::Identity);
            };
            match block["type"].as_str() {
                Some("thinking" | "redacted_thinking") if !thinking => {
                    thinking = true;
                    continue;
                }
                Some("text") => block["text"].as_str().ok_or(Error::Identity)?,
                _ => return Err(Error::Identity),
            }
        };
        if text.trim().is_empty()
            || text.len() > 65536
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        {
            return Err(Error::Identity);
        }
        thinking = false;
        messages.push(Message {
            id: uuid.to_owned(),
            role,
            text: Zeroizing::new(text.to_owned()),
        });
    }
    if messages.is_empty() || !messages.len().is_multiple_of(2) {
        return Err(Error::Identity);
    }
    Ok(messages)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn claude_handoff_requires_a_complete_linear_bound_text_prefix() {
        let id = "a1111111-1111-4111-8111-111111111111";
        let mut rows = Vec::new();
        let mut parent = Value::Null;
        for (index, role) in ["user", "assistant", "assistant"].into_iter().enumerate() {
            let uuid = format!("b1111111-1111-4111-8111-11111111111{index}");
            let content = match index {
                0 => json!("remember atlas"),
                1 => json!([{"type":"thinking","thinking":"hidden"}]),
                _ => json!([{"type":"text","text":"noted"}]),
            };
            rows.push(json!({"type":role,"message":{"role":role,"content":content,"stop_reason":"end_turn"},
            "uuid":uuid,"parentUuid":parent,"cwd":"/atlas","version":process::VERSION,"requestedModel":"model",
            "isSidechain":false,"sessionId":id}));
            parent = json!(uuid);
        }
        let parse = |rows: &[Value]| {
            let input = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
            transcript(input.as_bytes(), Path::new("/atlas"), id, "model")
        };
        let messages = parse(&rows).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text.as_str(), "remember atlas");
        assert_eq!(messages[1].text.as_str(), "noted");
        assert!(parse(&rows[..2]).is_err());
        for (key, value) in [
            ("sessionId", json!("other")),
            ("cwd", json!("/elsewhere")),
            ("version", json!("0")),
            ("isSidechain", json!(true)),
            ("parentUuid", Value::Null),
            ("isMeta", json!(true)),
            ("requestedModel", json!("other")),
            ("uuid", rows[0]["uuid"].clone()),
        ] {
            let mut invalid = rows.clone();
            invalid[2][key] = value;
            assert!(parse(&invalid).is_err(), "{key}");
        }
        rows[2]["message"]["content"][0]["type"] = json!("tool_use");
        assert!(parse(&rows).is_err());
    }
}
