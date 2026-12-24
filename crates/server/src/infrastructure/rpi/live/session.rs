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
