//! Select only the exact host-owned history for this workspace and UUID.
use super::super::tools::Receipt;
use super::{Error, Result};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

mod agent;
mod compact;
mod signals;
pub(crate) use signals::context;

const LIMIT: u64 = 16 * 1024 * 1024;

pub(super) fn root() -> Result<PathBuf> {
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
pub(super) fn direct(path: &Path) -> io::Result<bool> {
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
    let bytes = bounded(path)?;
    if !bytes.ends_with(b"\n") {
        return Err(Error::Identity);
    }
    Ok(bytes)
}
fn bounded(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    if !path.symlink_metadata()?.is_file() || !direct(path)? {
        return Err(Error::Identity);
    }
    let mut bytes = Zeroizing::default();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(Error::Identity);
    }
    Ok(bytes)
}

// A session lease covers one target only. A native fork also reads the
// parent until the process exits. Keep both IDs exclusive in this service.
static ACTIVE: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

struct Claim(PathBuf);

impl Claim {
    fn acquire(path: PathBuf) -> Result<Self> {
        if !ACTIVE.lock().map_err(|_| Error::Busy)?.insert(path.clone()) {
            return Err(Error::Busy);
        }
        Ok(Self(path))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            active.remove(&self.0);
        }
    }
}

pub(super) struct TurnReceipt<'a> {
    pub request: Option<&'a str>,
    pub prompt: &'a str,
    pub reply: &'a str,
    pub calls: &'a [Receipt],
    pub refused: bool,
    pub model: &'a str,
    pub effort: &'a str,
}

pub(super) struct History {
    path: Claim,
    source: Option<Claim>,
    owner: String,
    prior: Option<(String, usize)>,
    compact: Option<compact::Before>,
    selected: bool,
    host: agent::Location,
    snapshot: Option<agent::Snapshot>,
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
        let path = Claim::acquire(session.join("chat_history.jsonl"))?;
        let host = agent::Location::new(cwd, id)?;
        let snapshot = if host.exists()? {
            if session.try_exists()? || digest.is_none() {
                return Err(Error::Identity);
            }
            let snapshot = host.snapshot(None, None)?;
            if digest != Some(snapshot.digest.as_str()) {
                return Err(Error::Identity);
            }
            Some(snapshot)
        } else {
            None
        };
        let prior = if let Some(expected) = digest.filter(|_| snapshot.is_none()) {
            let bytes = read(&path.0)?;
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
            host,
            snapshot,
            source: None,
            compact: None,
            selected: false,
            owner: owner.into(),
            prior,
        })
    }
    pub(super) fn branch_from(&mut self, cwd: &str, parent: &str, digest: &str) -> Result<()> {
        let source = Self::open(cwd, parent, &self.owner, Some(digest))?;
        // The background service cannot fork into a caller-selected UUID.
        if source.snapshot.is_some() {
            return Err(Error::Identity);
        }
        self.source = Some(source.path);
        self.prior = source.prior;
        Ok(())
    }
    pub(super) fn check(&self) -> Result<()> {
        self.check_selection()?;
        if epoch()? != self.owner {
            return Err(Error::Identity);
        }
        if (self.source.is_some() || self.prior.is_none())
            && self.path.0.parent().ok_or(Error::Identity)?.try_exists()?
        {
            return Err(Error::Identity);
        }
        match &self.snapshot {
            Some(saved) if saved.digest != self.host.snapshot(None, None)?.digest => {
                return Err(Error::Identity);
            }
            None if self.host.exists()? => return Err(Error::Identity),
            _ => (),
        }
        if let Some((old, _)) = &self.prior
            && &hash(&read(&self.source.as_ref().unwrap_or(&self.path).0)?) != old
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
    pub(super) fn finish(self, receipt: TurnReceipt<'_>) -> Result<String> {
        let TurnReceipt {
            prompt,
            reply,
            calls,
            refused,
            model,
            effort,
            request,
        } = receipt;
        if epoch()? != self.owner {
            return Err(Error::Identity);
        }
        if self.host.exists()? {
            if self.source.is_some()
                || self.prior.is_some()
                || self.path.0.parent().ok_or(Error::Identity)?.try_exists()?
            {
                return Err(Error::Identity);
            }
            let completion = agent::Completion {
                request: request.ok_or(Error::Identity)?,
                prompt,
                reply,
                calls,
                model,
                effort,
            };
            let verified = self
                .host
                .snapshot(self.snapshot.as_ref(), Some(&completion))?;
            if epoch()? != self.owner {
                return Err(Error::Identity);
            }
            return Ok(verified.digest);
        }
        if self.snapshot.is_some() {
            return Err(Error::Identity);
        }
        let bytes = read(&self.path.0)?;
        let added = if let Some((old, len)) = self.prior {
            if bytes.len() <= len
                || hash(&bytes[..len]) != old
                || self
                    .source
                    .as_ref()
                    .is_some_and(|p| read(&p.0).map_or(true, |b| hash(&b) != old))
            {
                return Err(Error::Identity);
            }
            &bytes[len..]
        } else {
            &bytes
        };
        verify_tools(added, prompt, reply, calls, refused, model, effort)?;
        Ok(hash(&bytes))
    }
}

fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(test)]
fn verify(added: &[u8], prompt: &str, reply: &str) -> Result<()> {
    verify_tools(
        added,
        prompt,
        reply,
        &[],
        false,
        "example/vendor:1",
        "default",
    )
}

fn verify_tools(
    added: &[u8],
    prompt: &str,
    reply: &str,
    mut calls: &[Receipt],
    refused: bool,
    model: &str,
    effort: &str,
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
                if sent
                    && !answered
                    && pending.is_empty()
                    && v["model_id"] == model
                    && (effort == "default" || v["reasoning_effort"] == effort) =>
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
    assert!(verify_tools(turn, "hello", "world", &[], false, "different", "default").is_err());
    let explicit = |data: &[u8]| {
        verify_tools(
            data,
            "hello",
            "world",
            &[],
            false,
            "example/vendor:1",
            "low",
        )
    };
    assert!(explicit(turn).is_err());
    let selected = std::str::from_utf8(turn)
        .unwrap()
        .replace(r#""model_id""#, r#""reasoning_effort":"low","model_id""#);
    assert!(explicit(selected.as_bytes()).is_ok());
    assert!(explicit(selected.replace("low", "high").as_bytes()).is_err());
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
            "default",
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
                "example/vendor:1",
                "default"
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

#[test]
fn grok_fork_claim_excludes_a_writer_and_releases_on_failure() {
    let path = PathBuf::from("synthetic-grok-fork");
    let parent = Claim::acquire(path.clone()).unwrap();
    assert!(matches!(Claim::acquire(path.clone()), Err(Error::Busy)));
    let other = Claim::acquire(PathBuf::from("synthetic-grok-fork-other")).unwrap();
    drop(parent);
    assert!(Claim::acquire(path).is_ok());
    drop(other);
}

fn bound_id<'a>(binding: &'a str, owner: &str) -> Result<&'a str> {
    let (account, id) = binding.split_once('/').ok_or(Error::Identity)?;
    if account != owner || !super::super::uuid(id) {
        return Err(Error::Identity);
    }
    Ok(id)
}

impl History {
    pub(super) fn inherit(&mut self, cwd: &str, parent: &str, digest: &str) -> Result<()> {
        let id = bound_id(parent, &self.owner)?;
        self.branch_from(cwd, id, digest)?;
        self.check()
    }

    // An unsent fork has no plan file of its own. Native resume reads
    // the pinned parent's plan until the child has completed a turn.
    pub(super) fn host_plan(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.plan)
    }
    pub(super) fn plan(&self) -> Result<bool> {
        if let Some(snapshot) = &self.snapshot {
            return Ok(snapshot.plan);
        }
        let dir = self
            .source
            .as_ref()
            .unwrap_or(&self.path)
            .0
            .parent()
            .ok_or(Error::Identity)?;
        read_plan(&dir.join("plan_mode.json"))
    }

    pub(super) fn select(&mut self) -> Result<()> {
        self.selected = true;
        self.check_selection()
    }
    fn check_selection(&self) -> Result<()> {
        if self.selected && self.plan()? {
            return Err(Error::Identity);
        }
        Ok(())
    }
}

pub(crate) fn inspect(
    cwd: &Path,
    binding: &str,
    parent: Option<(String, String)>,
    digest: Option<&str>,
) -> Result<(bool, bool)> {
    let owner = epoch()?;
    let id = bound_id(binding, &owner)?;
    let cwd = cwd.to_str().ok_or(Error::Identity)?;
    let mut history = History::open(cwd, id, &owner, digest)?;
    if let Some((parent, digest)) = parent {
        history.inherit(cwd, &parent, &digest)?;
    }
    let plan = history.plan()?;
    history.check()?;
    Ok((plan, history.snapshot.is_some()))
}

fn read_plan(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Ok(meta) if meta.is_file() && direct(path)? => (),
        _ => return Err(Error::Identity),
    }
    let mut raw = Zeroizing::new(Vec::new());
    fs::File::open(path)?.take(8193).read_to_end(&mut raw)?;
    if raw.len() > 8192 {
        return Err(Error::Identity);
    }
    match yiwocode_protocol::checked_json(&raw).map_err(super::super::GrokError::Json)?["state"]
        .as_str()
    {
        Some("Active") => Ok(true),
        Some("Inactive") => Ok(false),
        _ => Err(Error::Identity),
    }
}

#[test]
fn grok_first_send_inherits_the_parent_plan_and_rechecks_changes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("grok-plan-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let parent = root.join("parent");
    fs::create_dir(&parent).unwrap();
    let mut child = History {
        host: agent::Location::testing(root.join("agent")),
        snapshot: None,
        path: Claim::acquire(root.join("child/chat_history.jsonl")).unwrap(),
        source: Some(Claim::acquire(parent.join("chat_history.jsonl")).unwrap()),
        prior: None,
        owner: "test".into(),
        compact: None,
        selected: false,
    };
    let plan = parent.join("plan_mode.json");
    child.select().unwrap();
    fs::write(&plan, br#"{"state":"Active"}"#).unwrap();
    assert!(child.plan().unwrap());
    assert!(child.check_selection().is_err());
    assert!(child.select().is_err());
    fs::write(&plan, br#"{"state":"unknown"}"#).unwrap();
    assert!(child.select().is_err());
    fs::write(&plan, br#"{"state":"Inactive"}"#).unwrap();
    child.select().unwrap();
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn grok_same_catalog_cannot_authorize_a_different_login() {
    let binding = "first/01234567-0123-4567-8901-0123456789ab";
    assert!(bound_id(binding, "first").is_ok());
    assert!(bound_id(binding, "second").is_err());
    assert!(bound_id("first/invalid", "first").is_err());
}
