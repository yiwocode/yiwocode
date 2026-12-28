//! One bounded native operation after the caller verified the authorized
//! model, capability and immutable contents. No local paths or remote URLs.
use super::{CodexError, Live, MAX_FRAME, Phase, Result, line, policy, sandbox, valid_effort};
use crate::domain::attachments::MAX_BYTES;
use crate::infrastructure::coding::{Delivery, Input, valid_prompt};
use data_encoding::BASE64;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use zeroize::Zeroizing;

// Up to eight attachments, each with a text label and optional image.
// Reserve a separate frame's worth for the checked thread, cwd and policy.
const MAX_INPUT: usize = 1024 * 1024;
const PNG_PREFIX: &str = "data:image/png;base64,";

// Describe the client transport separately from authored input. Never
// replace host developer instructions or turn an async message into a reply.
const QUESTION_TRANSPORT: &str = concat!(
    "This client supports only synchronous, blocking user questions via the request_user_input tool. ",
    "If you have a question for the user, use the request_user_input tool. ",
    "Do not use request_user_input_async or other asynchronous user messaging. ",
    "If the synchronous tool is unavailable, report that instead."
);

/// A Message is already routed, including explicitly escaped literals.
/// Only the typed Compact variant can start native compaction.
/// Check encoded size before recording a delivery attempt. Attachment limits
/// apply to original bytes, while quoting and base64 expand the wire input.
pub(crate) fn fits(delivery: &Delivery) -> bool {
    let Delivery::Message(parts) = delivery else {
        return true;
    };
    let Some(Input::Text(first)) = parts.first() else {
        return false;
    };
    if !valid_prompt(first) || parts.len() > 17 {
        return false;
    }
    // Include the array delimiters and each part's type, key and punctuation.
    let mut bytes = 2;
    for part in parts {
        bytes += 32;
        bytes += match part {
            Input::Text(text) if text.len() <= MAX_INPUT => text
                .bytes()
                .map(|b| match b {
                    b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
                    0..=31 => 6,
                    _ => 1,
                })
                .sum::<usize>(),
            Input::Png(png) if png.len() <= MAX_BYTES && png.starts_with(b"\x89PNG\r\n\x1a\n") => {
                PNG_PREFIX.len() + BASE64.encode_len(png.len())
            }
            _ => return false,
        };
        if bytes > MAX_INPUT {
            return false;
        }
    }
    true
}

#[derive(Serialize)]
struct Turn<'a> {
    id: u8,
    method: &'static str,
    params: Params<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Params<'a> {
    thread_id: &'a str,
    additional_context: Value,
    input: Vec<Part<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'a str>,
    model: &'a str,
    cwd: &'a str,
    approval_policy: Value,
    approvals_reviewer: &'static str,
    sandbox_policy: Value,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Part<'a> {
    Text {
        text: &'a str,
    },
    Image {
        #[serde(serialize_with = "data_url")]
        url: &'a [u8],
    },
}

fn data_url<S: Serializer>(png: &[u8], serializer: S) -> std::result::Result<S::Ok, S::Error> {
    let mut url = Zeroizing::new(String::with_capacity(
        PNG_PREFIX.len() + BASE64.encode_len(png.len()),
    ));
    url.push_str(PNG_PREFIX);
    BASE64.encode_append(png, &mut url);
    serializer.serialize_str(&url)
}

impl Live {
    fn message(&self, parts: &[Input], effort: &str) -> Result<Zeroizing<Vec<u8>>> {
        let input = parts
            .iter()
            .map(|part| match part {
                Input::Text(text) => Part::Text { text },
                Input::Png(png) => Part::Image { url: png },
            })
            .collect();
        let turn = Turn {
            id: 4,
            method: "turn/start",
            params: Params {
                thread_id: &self.adapter.thread,
                additional_context: json!({"yiwocode.questions":{
                    "kind":"application", "value":QUESTION_TRANSPORT
                }}),
                input,
                effort: (effort != "default").then_some(effort),
                model: &self.model,
                cwd: &self.cwd,
                approval_policy: policy(),
                approvals_reviewer: "user",
                sandbox_policy: sandbox(),
            },
        };
        let mut frame = Zeroizing::new(Vec::new());
        serde_json::to_writer(&mut *frame, &turn).map_err(CodexError::Encode)?;
        frame.push(b'\n');
        if frame.len() > MAX_INPUT + MAX_FRAME {
            return Err(CodexError::Limit.into());
        }
        Ok(frame)
    }

    /// Write once under the caller's authorization fence. A short write or
    /// cancellation seals this receiver. Only next() can confirm the effect.
    pub(crate) async fn deliver(&mut self, input: &Delivery, effort: &str) -> Result<()> {
        if self.adapter.phase != Phase::Ready || !valid_effort(effort) || !fits(input) {
            return Err(CodexError::State.into());
        }
        let frame = match input {
            Delivery::Codex {
                argument,
                operation,
            } => self.operation_request(argument, operation)?,
            Delivery::Message(parts) => {
                let frame = self.message(parts, effort)?;
                // Codex echoes userMessage twice. Allow only the expected
                // extra payload on those frames, with space for native IDs.
                self.read_limit = MAX_FRAME.max(frame.len() + 8192);
                frame
            }
            Delivery::Compact => {
                self.compact = Some(super::Compaction::Waiting);
                line(json!({"id":4,"method":"thread/compact/start","params":{
                    "threadId":self.adapter.thread
                }}))?
            }
        };
        self.adapter.phase = Phase::Starting;
        self.send(&frame).await
    }
}
