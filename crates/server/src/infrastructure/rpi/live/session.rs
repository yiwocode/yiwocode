//! Only the binding's private directory can name a resumable RPi history.
use super::{Result, RpiError};
use crate::infrastructure::data;
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub(super) fn check_path(dir: &Path, id: &str, path: &Path) -> Result<()> {
    if !valid_id(id)
        || path.parent() != Some(dir)
        || !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| {
                name.ends_with(&format!("_{id}.jsonl"))
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
    {
        return Err(RpiError::Protocol.into());
    }
    Ok(())
}

// A private, service-owned directory protects RPi's own newly created files,
// which can inherit the service umask. Never follow a link out of this root.
pub(super) fn prepare(
    workspace: &Path,
    dir: &Path,
    prior: Option<(&str, bool)>,
) -> Result<Option<PathBuf>> {
    if !dir.is_absolute() || !workspace.is_absolute() || prior.is_some_and(|(id, _)| !valid_id(id))
    {
        return Err(RpiError::State.into());
    }
    data::verify_owner(dir.parent().ok_or(RpiError::State)?)?;
    if prior.is_none() {
        data::create_directory(dir)?;
    }
    data::verify_owner(dir)?;
    let mut files = fs::read_dir(dir)?;
    let Some(entry) = files.next().transpose()? else {
        if prior.is_some_and(|(_, dispatched)| dispatched) {
            return Err(RpiError::State.into());
        }
        return Ok(None);
    };
    let Some((id, true)) = prior else {
        return Err(RpiError::State.into());
    };
    if files.next().transpose()?.is_some() {
        return Err(RpiError::State.into());
    }
    let path = entry.path();
    check_path(dir, id, &path)?;
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || data::redirected(&meta) || meta.len() > 16 * 1024 * 1024 {
        return Err(RpiError::State.into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if meta.nlink() != 1 || meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(RpiError::State.into());
        }
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let mut line = Vec::new();
    BufReader::new(options.open(&path)?.take(16384)).read_until(b'\n', &mut line)?;
    let header =
        yiwocode_protocol::checked_json(line.strip_suffix(b"\n").ok_or(RpiError::Protocol)?)
            .map_err(RpiError::from)?;
    if header["type"] != "session"
        || header["version"] != 3
        || header["id"] != id
        || header["cwd"] != workspace.to_str().ok_or(RpiError::State)?
    {
        return Err(RpiError::Protocol.into());
    }
    Ok(Some(path))
}

/// Public text that the service observed for one dispatched turn. Thinking
/// blocks have no public representation and must never be copied into events.
pub(crate) enum Exchange {
    Sealed(String),
    Turn {
        state: String,
        prompt: zeroize::Zeroizing<String>,
        answer: zeroize::Zeroizing<String>,
    },
    // Transfer data stays out of the platform database.
    Transfer {
        prompt: Vec<u8>,
        answer: Vec<u8>,
    },
}

impl Exchange {
    pub(crate) const MAX_BYTES: usize = super::MAX_FRAME;

    pub(super) fn matches(&self, user: &super::Value, assistant: &super::Value) -> bool {
        if user["role"] != "user" || assistant["role"] != "assistant" {
            return false;
        }
        let stop = assistant["stopReason"].as_str();
        match self {
            Self::Sealed(_) => false,
            Self::Turn {
                state,
                prompt,
                answer,
            } => {
                matches!(
                    (state.as_str(), stop),
                    ("completed", Some("stop"))
                        | ("interrupted", Some("aborted"))
                        | ("failed", Some("error" | "length"))
                ) && same_text(&user["content"], prompt, false)
                    && same_text(&assistant["content"], answer, true)
            }
            Self::Transfer { prompt, answer } => {
                stop == Some("stop")
                    && text_hash(&user["content"], false).as_deref() == Some(prompt.as_slice())
                    && text_hash(&assistant["content"], true).as_deref() == Some(answer.as_slice())
            }
        }
    }
}

pub(super) fn digest(messages: &[super::Value]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let bytes = zeroize::Zeroizing::new(serde_json::to_vec(messages).ok()?);
    Some(crate::infrastructure::history::hex(&Sha256::digest(&bytes)))
}

// Match the native stream in order, including additions and removals
// from the operator's MCP inventory. No model-generated name is evidence.
fn declaration(message: &super::Value) -> bool {
    message["content"] == ""
        && if let Some(sections) = message.get("sections") {
            // On resume RPi emits changed sections only. The digest must
            // still match the independently streamed system message.
            sections["preamble"] == super::process::CODING
                || sections.as_object().is_some_and(|changes| {
                    !changes.is_empty()
                        && changes.iter().all(|(key, value)| match key.as_str() {
                            "model" => value.as_str().is_some_and(|s| !s.is_empty()),
                            "skills" | "mcp_servers" | "codemode" => {
                                value.is_string() || value.is_null()
                            }
                            _ => false,
                        })
                })
        } else {
            ["toolsAdded", "toolsRemoved"].iter().any(|key| {
                message[*key]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())
            }) && message.as_object().is_some_and(|obj| {
                obj.keys().all(|key| {
                    matches!(
                        key.as_str(),
                        "role" | "content" | "timestamp" | "toolsAdded" | "toolsRemoved"
                    )
                })
            })
        }
}

pub(super) fn matches_input(content: &super::Value, prompt: &str, images: &[String]) -> bool {
    if images.is_empty() {
        return same_text(content, prompt, false);
    }
    let Some((first, parts)) = content.as_array().and_then(|items| items.split_first()) else {
        return false;
    };
    first["type"] == "text"
        && first["text"] == prompt
        && parts.len() == images.len()
        && parts.iter().zip(images).all(|(part, data)| {
            part["type"] == "image"
                && part["mimeType"] == "image/png"
                && part["data"] == data.as_str()
        })
}

pub(super) fn verify_new(messages: &[super::Value], prompt: &str, rpc: &super::Rpi) -> bool {
    if rpc.coding {
        let mut expected = rpc.cycle.history.iter();
        let mut user = false;
        for message in messages {
            match message["role"].as_str() {
                Some("user")
                    if !user && matches_input(&message["content"], prompt, &rpc.images) =>
                {
                    user = true;
                    continue;
                }
                Some("system") if declaration(message) => (),
                Some("user" | "assistant" | "toolResult") if user => (),
                _ => return false,
            }
            if !expected
                .next()
                .is_some_and(|d| super::message_digest(message).as_ref() == Some(d))
            {
                return false;
            }
        }
        return user
            && expected.next().is_none()
            && messages.last().is_some_and(|m| {
                m["role"] == "assistant"
                    || (rpc.abort_requested
                        && rpc.outcome == Some(super::super::Outcome::Aborted)
                        && m["role"] == "user")
            });
    }
    let mut records = messages.iter();
    let Some(first) = records.next() else {
        return false;
    };
    let user = if first["role"] == "system"
        && first["content"] == ""
        && first["sections"]["preamble"] == super::process::PREAMBLE
    {
        let Some(user) = records.next() else {
            return false;
        };
        user
    } else {
        first
    };
    if user["role"] != "user" || !same_text(&user["content"], prompt, false) {
        return false;
    }
    records.next().is_some_and(|m| {
        m["role"] == "assistant"
            && m["model"] == rpc.model
            && m["provider"] == rpc.provider
            && same_text(&m["content"], &rpc.text, true)
    }) && records.next().is_none()
}

fn same_text(content: &super::Value, mut expected: &str, assistant: bool) -> bool {
    if let Some(text) = content.as_str() {
        return !assistant && text == expected;
    }
    let Some(parts) = content.as_array() else {
        return false;
    };
    for part in parts {
        match part["type"].as_str() {
            Some("text") => {
                let Some(rest) = part["text"]
                    .as_str()
                    .and_then(|text| expected.strip_prefix(text))
                else {
                    return false;
                };
                expected = rest;
            }
            Some("thinking" | "redacted_thinking") if assistant => {}
            _ => return false,
        }
    }
    expected.is_empty()
}

fn text_hash(content: &super::Value, assistant: bool) -> Option<Vec<u8>> {
    use sha2::{Digest, Sha256};
    if let Some(text) = content.as_str() {
        return (!assistant).then(|| Sha256::digest(text.as_bytes()).to_vec());
    }
    let mut hash = Sha256::new();
    for part in content.as_array()? {
        match part["type"].as_str()? {
            "text" => hash.update(part["text"].as_str()?.as_bytes()),
            "thinking" | "redacted_thinking" if assistant => {}
            _ => return None,
        }
    }
    Some(hash.finalize().to_vec())
}

#[test]
fn transferred_rpi_prompt_matches_native_parts_and_no_other_content() {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    let item = Exchange::Transfer {
        prompt: Sha256::digest(b"Ping").to_vec(),
        answer: Sha256::digest(b"OK").to_vec(),
    };
    let user = json!({"role":"user","content":[{"type":"text","text":"Ping"}]});
    let mut reply = json!({"role":"assistant","stopReason":"stop","content":[{"type":"thinking"},{"type":"text","text":"OK"}]});
    assert!(item.matches(&user, &reply));
    reply["content"][1]["text"] = json!("NO");
    assert!(!item.matches(&user, &reply));
    reply["content"][1]["text"] = json!("OK");
    reply["content"][0]["type"] = json!("toolCall");
    assert!(!item.matches(&user, &reply));
}

#[test]
fn history_rejects_edited_tool_results_and_duplicate_delivery() {
    use serde_json::json;
    let mut rpc = super::process::target("fixture/model", "max").unwrap();
    rpc.coding = true;
    let mut messages = vec![
        json!({"role":"user","content":"repair"}),
        json!({"role":"assistant","stopReason":"toolUse"}),
        json!({"role":"toolResult","toolCallId":"first","isError":true}),
        json!({"role":"assistant","stopReason":"stop"}),
    ];
    rpc.cycle.history = messages
        .iter()
        .skip(1)
        .map(|m| super::message_digest(m).unwrap())
        .collect();
    assert!(verify_new(&messages, "repair", &rpc));
    messages[2]["isError"] = json!(false);
    assert!(!verify_new(&messages, "repair", &rpc));
    messages[2]["isError"] = json!(true);
    messages.insert(1, messages[0].clone());
    assert!(!verify_new(&messages, "repair", &rpc));
}

#[test]
fn verifies_rpi_tool_catalog_changes_around_a_refused_write() {
    use serde_json::json;
    let mut rpc = super::process::target("fixture/model", "max").unwrap();
    rpc.coding = true;
    let mut messages = vec![
        json!({"role":"system","content":"","toolsRemoved":[{"name":"mcp__fixture__edit"},{"name":"mcp__fixture__run"}],"timestamp":1}),
        json!({"role":"user","content":"create"}),
        json!({"role":"assistant","stopReason":"toolUse"}),
        json!({"role":"toolResult","toolCallId":"one","isError":true}),
        json!({"role":"system","content":"","timestamp":2,"toolsAdded":[{"name":"mcp__fixture__run","description":"Run a shell command in the workspace without network access.","parameters":{"type":"object","required":["command"],"properties":{"command":{"type":"string"}},"additionalProperties":false}}]}),
        json!({"role":"assistant","stopReason":"stop"}),
    ];
    rpc.cycle.history = [0, 2, 3, 4, 5]
        .map(|i| super::message_digest(&messages[i]).unwrap())
        .to_vec();
    assert!(verify_new(&messages, "create", &rpc));
    // Restoring or disabling MCP between ordinary turns changes the
    // native instructions together with the catalog. Both must match.
    for sections in [
        json!({"mcp_servers":"host","codemode":"script"}),
        json!({"mcp_servers":null,"codemode":null}),
    ] {
        messages[0]["sections"] = sections;
        assert!(!verify_new(&messages, "create", &rpc));
        rpc.cycle.history[0] = super::message_digest(&messages[0]).unwrap();
        assert!(verify_new(&messages, "create", &rpc));
    }
    messages[4]["toolsAdded"][0]["description"] = json!("altered");
    assert!(!verify_new(&messages, "create", &rpc));
    messages.remove(4);
    messages[0]["toolsRemoved"][0]["name"] = json!("other");
    assert!(!verify_new(&messages, "create", &rpc));
}

#[test]
fn rpi_model_section_and_image_must_match_the_current_turn() {
    use serde_json::json;
    let mut rpc = super::process::target("fixture/two", "high").unwrap();
    rpc.coding = true;
    rpc.images.push("expected".into());
    let mut messages = vec![
        json!({"role":"system","content":"","sections":{"model":"two"}}),
        json!({"role":"user","content":[{"type":"text","text":"view"},{"type":"image","mimeType":"image/png","data":"expected"}]}),
        json!({"role":"assistant","stopReason":"stop"}),
    ];
    rpc.cycle.history = vec![
        super::message_digest(&messages[0]).unwrap(),
        super::message_digest(&messages[2]).unwrap(),
    ];
    assert!(verify_new(&messages, "view", &rpc));
    messages[1]["content"][1]["data"] = json!("different");
    assert!(!verify_new(&messages, "view", &rpc));
    messages[1]["content"][1]["data"] = json!("expected");
    messages[0]["sections"]["model"] = json!("other");
    assert!(!verify_new(&messages, "view", &rpc));
    messages[0]["sections"]["extra"] = json!("unselected");
    rpc.cycle.history[0] = super::message_digest(&messages[0]).unwrap();
    assert!(!verify_new(&messages, "view", &rpc));
}
