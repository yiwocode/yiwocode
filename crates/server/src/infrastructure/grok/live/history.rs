//! Select only the exact host-owned history for this workspace and UUID.
use super::super::tools::Receipt;
use super::{Error, Result};
use crate::infrastructure::models;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const LIMIT: u64 = 16 * 1024 * 1024;

fn root() -> Result<PathBuf> {
    let home = env::home_dir()
        .filter(|p| p.is_absolute())
        .ok_or(Error::Identity)?;
    Ok(home.join(".grok"))
}

// The CLI exposes no public account ID. Pin one native login file epoch
// without opening, hashing or copying credentials. A refresh requires a new session.
pub(super) fn epoch() -> Result<String> {
    let base = root()?;
    let file = base.join("auth.json");
    let meta = match file.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Error::SignedOut),
        m => m?,
    };
    if !meta.is_file() || meta.len() == 0 || !direct(&file)? {
        return Err(Error::Identity);
    }
    let mut digest = Sha256::new();
    digest.update(file.as_os_str().as_encoded_bytes());
    digest.update(meta.len().to_le_bytes());
    digest.update(
        meta.modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Identity)?
            .as_nanos()
            .to_le_bytes(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        digest.update(meta.dev().to_le_bytes());
        digest.update(meta.ino().to_le_bytes());
        digest.update(meta.ctime().to_le_bytes());
        digest.update(meta.ctime_nsec().to_le_bytes());
    }
    Ok(hex(&digest.finalize()))
}

fn directory(cwd: &str) -> String {
    let mut result = String::new();
    for byte in cwd.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

// Check the components themselves. Windows canonicalization adds a
// verbatim drive prefix even for a path without aliases.
fn direct(path: &Path) -> io::Result<bool> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Ok(false);
    }
    for component in path.ancestors().take_while(|p| p.is_absolute()) {
        let meta = component.symlink_metadata()?;
        if meta.is_symlink() {
            return Ok(false);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    if !path.symlink_metadata()?.is_file() || !direct(path)? {
        return Err(Error::Identity);
    }
    let mut bytes = Zeroizing::default();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT || !bytes.ends_with(b"\n") {
        return Err(Error::Identity);
    }
    Ok(bytes)
}

pub(super) struct History {
    path: PathBuf,
    owner: String,
    prior: Option<(String, usize)>,
}

impl History {
    pub(super) fn open(cwd: &str, id: &str, owner: &str, digest: Option<&str>) -> Result<Self> {
        let sessions = root()?.join("sessions");
        let project = sessions.join(directory(cwd));
        let session = project.join(id);
        for path in [&sessions, &project, &session] {
            match path.symlink_metadata() {
                Ok(m) if m.is_dir() => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(Error::Identity),
            }
        }
        let path = session.join("chat_history.jsonl");
        let prior = if let Some(expected) = digest {
            let bytes = read(&path)?;
            if hash(&bytes) != expected {
                return Err(Error::Identity);
            }
            Some((expected.into(), bytes.len()))
        } else {
            if session.try_exists()? {
                return Err(Error::Identity);
            }
            None
        };
        Ok(Self {
            path,
            owner: owner.into(),
            prior,
        })
    }
    pub(super) fn check(&self) -> Result<()> {
        if epoch()? != self.owner {
            return Err(Error::Identity);
        }
        match &self.prior {
            Some((old, _)) if &hash(&read(&self.path)?) == old => Ok(()),
            None if !self.path.parent().ok_or(Error::Identity)?.try_exists()? => Ok(()),
            _ => Err(Error::Identity),
        }
    }
    pub(super) fn finish(
        self,
        prompt: &str,
        reply: &str,
        calls: &[Receipt],
        refused: bool,
    ) -> Result<String> {
        if epoch()? != self.owner {
            return Err(Error::Identity);
        }
        let bytes = read(&self.path)?;
        let added = if let Some((old, len)) = self.prior {
            if bytes.len() <= len || hash(&bytes[..len]) != old {
                return Err(Error::Identity);
            }
            &bytes[len..]
        } else {
            &bytes
        };
        let model = models::grok().ok_or(Error::Model)?;
        verify_tools(added, prompt, reply, calls, refused, model)?;
        Ok(hash(&bytes))
    }
}

fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(test)]
fn verify(added: &[u8], prompt: &str, reply: &str) -> Result<()> {
    verify_tools(added, prompt, reply, &[], false, "example/vendor:1")
}

fn verify_tools(
    added: &[u8],
    prompt: &str,
    reply: &str,
    mut calls: &[Receipt],
    refused: bool,
    model: &str,
) -> Result<()> {
    let mut offset = 0;
    let mut pending = std::collections::BTreeMap::new();
    let mut sent = false;
    let mut answered = false;
    for line in added.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        let v = yiwocode_protocol::checked_json(line).map_err(super::super::GrokError::Json)?;
        match v["type"].as_str() {
            Some("system") if !sent => (),
            Some("user") if !sent && v.get("prompt_index").is_none() => (),
            Some("user")
                if !sent
                    && v["prompt_index"].is_u64()
                    && v["content"].as_array().is_some_and(|a| a.len() == 1)
                    && v["content"][0]["type"] == "text"
                    && v["content"][0]["text"]
                        .as_str()
                        .and_then(|s| s.strip_prefix("<user_query>\n"))
                        .and_then(|s| s.strip_suffix("\n</user_query>"))
                        .is_some_and(|s| s == prompt || s == prompt.trim()) =>
            {
                sent = true
            }
            Some("user") if sent && pending.is_empty() && reminder(&v) => (),
            Some("reasoning") if sent && !answered && pending.is_empty() => (),
            Some("assistant")
                if sent && !answered && pending.is_empty() && v["model_id"] == model =>
            {
                let text = v["content"].as_str().ok_or(Error::Identity)?;
                if !reply[offset..].starts_with(text) {
                    return Err(Error::Identity);
                }
                offset += text.len();
                if let Some(batch) = v.get("tool_calls") {
                    let batch = batch
                        .as_array()
                        .filter(|a| !a.is_empty())
                        .ok_or(Error::Identity)?;
                    for entry in batch {
                        let (call, rest) = calls.split_first().ok_or(Error::Identity)?;
                        let args = entry["arguments"].as_str().ok_or(Error::Identity)?;
                        let decoded = yiwocode_protocol::checked_json(args.as_bytes())
                            .map_err(super::super::GrokError::Json)?;
                        if call.offset != offset
                            || entry["id"] != call.id
                            || entry["name"] != call.name
                            || decoded
                                != yiwocode_protocol::checked_json(call.args.as_bytes())
                                    .map_err(super::super::GrokError::Json)?
                            || pending
                                .insert(call.id.as_str(), call.result.ok_or(Error::Identity)?)
                                .is_some()
                        {
                            return Err(Error::Identity);
                        }
                        calls = rest;
                    }
                } else if text.trim().is_empty() {
                    return Err(Error::Identity);
                } else {
                    answered = true;
                }
            }
            Some("tool_result") => {
                let id = v["tool_call_id"].as_str().ok_or(Error::Identity)?;
                let output = v["content"].as_str().ok_or(Error::Identity)?;
                if pending.remove(id) != Some(Sha256::digest(output).into()) {
                    return Err(Error::Identity);
                }
            }
            _ => return Err(Error::Identity),
        }
    }
    if answered == refused || !calls.is_empty() || !pending.is_empty() || offset != reply.len() {
        return Err(Error::Identity);
    }
    Ok(())
}

fn reminder(v: &serde_json::Value) -> bool {
    v.as_object().is_some_and(|map| map.len() == 3)
        && v["synthetic_reason"] == "system_reminder"
        && v["content"]
            .as_array()
            .is_some_and(|blocks| blocks.len() == 1)
        && v["content"][0]
            .as_object()
            .is_some_and(|map| map.len() == 2)
        && v["content"][0]["type"] == "text"
        && v["content"][0]["text"].as_str().is_some_and(|s| {
            let s = s.trim();
            s.starts_with("<system-reminder>")
                && s.ends_with("</system-reminder>")
                && !s.contains("<user_query>")
        })
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| {
            [
                DIGITS[usize::from(b >> 4)] as char,
                DIGITS[usize::from(b & 15)] as char,
            ]
        })
        .collect()
}

#[test]
fn grok_history_checks_exact_visible_prompt_reply_and_model() {
    assert_eq!(
        directory("/tmp/Foo-bar_1.x~ z"),
        "%2Ftmp%2FFoo-bar_1.x~%20z"
    );
    let turn=br#"{"type":"user","content":[{"type":"text","text":"<user_query>\nhello\n</user_query>"}],"prompt_index":0}
{"type":"reasoning","summary":"private"}
{"type":"assistant","content":"world","model_id":"example/vendor:1"}
"#;
    assert!(verify(turn, "hello", "world").is_ok());
    assert!(verify_tools(turn, "hello", "world", &[], false, "different").is_err());
    let reminder=br#"{"type":"user","synthetic_reason":"system_reminder","content":[{"type":"text","text":"<system-reminder>\nExample\n</system-reminder>"}]}"#;
    assert!(verify(&[turn.as_slice(), reminder].concat(), "hello", "world").is_ok());
    for invalid in [
        r#"{"type":"user","content":[]}"#,
        r#"{"type":"user","synthetic_reason":"system_reminder","content":[{"type":"text","text":"extra"}]}"#,
        r#"{"type":"user","prompt_index":1,"synthetic_reason":"system_reminder","content":[{"type":"text","text":"<system-reminder>x</system-reminder>"}]}"#,
    ] {
        assert!(
            verify(
                &[turn.as_slice(), invalid.as_bytes()].concat(),
                "hello",
                "world"
            )
            .is_err()
        );
    }
    assert!(verify(turn, "another", "world").is_err());
    assert!(verify(turn, "hello", "private").is_err());
    assert!(
        verify(
            &[turn.as_slice(), turn.as_slice()].concat(),
            "hello",
            "world"
        )
        .is_err()
    );
}

#[test]
fn grok_history_accepts_direct_files_and_rejects_aliases() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("grok-path-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let original = root.join("original");
    fs::create_dir(&original).unwrap();
    let file = original.join("test");
    fs::write(&file, b"line\n").unwrap();
    assert!(direct(&original).unwrap());
    assert!(read(&file).is_ok());
    assert!(!direct(&original.join("../original/test")).unwrap());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&original, root.join("alias")).unwrap();
        std::os::unix::fs::symlink(&file, root.join("link")).unwrap();
        assert!(read(&root.join("alias/test")).is_err());
        assert!(read(&root.join("link")).is_err());
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn grok_history_requires_the_exact_call_batch_results_and_answer() {
    let calls = ["a", "b"].map(|id| Receipt {
        id: id.into(),
        name: "read_file",
        args: Zeroizing::new(r#"{"target_file":"src.py"}"#.into()),
        offset: 3,
        result: Some(Sha256::digest(id).into()),
    });
    let receipt = r#"{"type":"user","content":[{"type":"text","text":"<user_query>\nhello\n</user_query>"}],"prompt_index":0}
{"type":"assistant","content":"one","model_id":"example/vendor:1","tool_calls":[{"id":"a","name":"read_file","arguments":"{\"target_file\":\"src.py\"}"},{"id":"b","name":"read_file","arguments":"{\"target_file\":\"src.py\"}"}]}
{"type":"tool_result","tool_call_id":"b","content":"b"}
{"type":"tool_result","tool_call_id":"a","content":"a"}
"#;
    let turn =
        format!(r#"{receipt}{{"type":"assistant","content":"two","model_id":"example/vendor:1"}}"#);
    let valid = |s: &str| {
        verify_tools(
            s.as_bytes(),
            "hello",
            "onetwo",
            &calls,
            false,
            "example/vendor:1",
        )
        .is_ok()
    };
    assert!(valid(&turn));
    assert!(!valid(&turn.replacen("example/vendor:1", "other", 1)));
    for blank in ["", "  "] {
        assert!(
            verify_tools(
                turn.replace("two", blank).as_bytes(),
                "hello",
                &format!("one{blank}"),
                &calls,
                false,
                "example/vendor:1"
            )
            .is_err()
        );
    }
    assert!(!valid(receipt));
    assert!(!valid(&turn.replace("src.py", "other.py")));
    assert!(!valid(&turn.replace("read_file", "write")));
    assert!(!valid(
        &turn.replace(r#""content":"b""#, r#""content":"a""#)
    ));
    assert!(!valid(
        &turn.replace(r#""tool_call_id":"b""#, r#""tool_call_id":"a""#)
    ));
    assert!(!valid(&turn.replace("two", "three")));
    assert!(verify(turn.as_bytes(), "hello", "onetwo").is_err());
}
