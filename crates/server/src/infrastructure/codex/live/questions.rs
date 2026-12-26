//! Codex 0.179.0 supplies one RPC for a batch of questions. Keep the native
//! field IDs private and consume all answers in one correlated response.
use super::{CodexError, Duration, Event, Result, Value, Zeroizing, identifier, json, line, tools};
use crate::infrastructure::coding::valid_answers;
use std::time::Instant;

pub(super) struct Questions {
    ids: Vec<String>,
    expires: Instant,
    sent: bool,
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(CodexError::Protocol.into())
}

impl Questions {
    pub(super) fn parse(key: u64, p: &Value) -> Result<(Self, Event)> {
        let questions = p["questions"].as_array().ok_or(CodexError::Protocol)?;
        if !(1..=8).contains(&questions.len()) || !p["isBlocking"].is_boolean() {
            return Err(CodexError::Unsupported.into());
        }
        // Both blocking and nonblocking native requests can be withdrawn.
        // Never extend a native auto-resolution interval or infer an answer.
        let timeout = match &p["autoResolutionMs"] {
            Value::Null => Duration::from_secs(600),
            ms => Duration::from_millis(ms.as_u64().ok_or(CodexError::Protocol)?.min(600_000)),
        };
        let expires = Instant::now() + timeout;
        let mut ids = Vec::with_capacity(questions.len());
        let mut detail =
            String::from("Codex · Answer one question per line. Do not enter secrets.");
        for (index, q) in questions.iter().enumerate() {
            let id = text(&q["id"])?;
            if !identifier(id)
                || ids.iter().any(|seen| seen == id)
                || q.get("isSecret").is_some_and(|v| v != false)
                || q.get("isOther").is_some_and(|v| !v.is_boolean())
            {
                return Err(CodexError::Unsupported.into());
            }
            ids.push(id.to_owned());
            let header = text(&q["header"])?;
            let question = text(&q["question"])?;
            detail.push_str(&format!("\n{}. {header} · {question}", index + 1));
            if !q["options"].is_null() {
                for option in q["options"].as_array().ok_or(CodexError::Protocol)? {
                    let label = text(&option["label"])?;
                    let description = option["description"].as_str().ok_or(CodexError::Protocol)?;
                    detail.push_str(&format!("\n  • {label} — {description}"));
                }
            }
        }
        let detail = tools::visible(&detail);
        if detail.len() > 16384 {
            return Err(CodexError::Limit.into());
        }
        let count = ids.len() as u8;
        Ok((
            Self {
                ids,
                expires,
                sent: false,
            },
            Event::Question {
                format: None,
                key,
                detail,
                count,
                timeout,
            },
        ))
    }

    pub(super) fn answer(&mut self, rpc: &Value, value: &str) -> Result<Zeroizing<Vec<u8>>> {
        if self.sent
            || self.expires <= Instant::now()
            || !valid_answers(value, self.ids.len() as u8)
        {
            return Err(CodexError::State.into());
        }
        let answers = self
            .ids
            .iter()
            .zip(value.lines())
            .map(|(id, answer)| (id.clone(), json!({"answers":[answer]})))
            .collect::<serde_json::Map<_, _>>();
        let reply = line(json!({"id":rpc,"result":{"answers":answers}}))?;
        self.sent = true;
        Ok(reply)
    }
}
