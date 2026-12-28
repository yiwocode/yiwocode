//! Manual compaction replaces history. Verify both sides of the rewrite
//! using the native request and checkpoint created during this operation.
use super::{Error, History, Result, bounded, direct, epoch, hash, read};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub(super) struct Before {
    history: Zeroizing<Vec<u8>>,
    requests: BTreeSet<PathBuf>,
    checkpoints: BTreeSet<PathBuf>,
}

fn entries(dir: &Path) -> Result<BTreeSet<PathBuf>> {
    match dir.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Ok(meta) if meta.is_dir() && direct(dir)? => (),
        _ => return Err(Error::Identity),
    }
    let mut result = BTreeSet::new();
    for (i, entry) in fs::read_dir(dir)?.enumerate() {
        if i >= 4096 {
            return Err(Error::Identity);
        }
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == "json") {
            result.insert(path);
        }
    }
    Ok(result)
}

fn decode(bytes: &[u8]) -> Result<Value> {
    Ok(yiwocode_protocol::checked_json(bytes).map_err(super::super::super::GrokError::Json)?)
}

fn added(dir: &Path, before: &BTreeSet<PathBuf>, key: &str) -> Result<Value> {
    let after = entries(dir)?;
    if after.len() != before.len() + 1 || !before.is_subset(&after) {
        return Err(Error::Identity);
    }
    let path = after.difference(before).next().ok_or(Error::Identity)?;
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| super::super::super::uuid(s))
        .ok_or(Error::Identity)?;
    let value = decode(&bounded(path)?)?;
    if value[key] != id {
        return Err(Error::Identity);
    }
    Ok(value)
}

fn matches_history(rows: &[Value], bytes: &[u8], allow_reminders: bool) -> Result<()> {
    if rows.is_empty() {
        return Err(Error::Identity);
    }
    let mut lines = bytes
        .strip_suffix(b"\n")
        .ok_or(Error::Identity)?
        .split(|b| *b == b'\n');
    for row in rows {
        if &decode(lines.next().ok_or(Error::Identity)?)? != row {
            return Err(Error::Identity);
        }
    }
    for line in lines {
        let v = decode(line)?;
        if !allow_reminders || v["type"] != "user" || !super::reminder(&v) {
            return Err(Error::Identity);
        }
    }
    Ok(())
}

fn verify(
    before: &[u8],
    after: &[u8],
    request: &Value,
    checkpoint: &Value,
    model: &str,
) -> Result<()> {
    if request["model"] != model || request["trigger"] != "manual" || !request["error"].is_null() {
        return Err(Error::Identity);
    }
    let summary = request["summary"]
        .as_str()
        .map(str::trim)
        .ok_or(Error::Identity)?;
    let summary = summary
        .strip_prefix("<summary>")
        .and_then(|s| s.strip_suffix("</summary>"))
        .unwrap_or(summary)
        .trim();
    let (instruction, original) = request["chat_history"]
        .as_array()
        .and_then(|v| v.split_last())
        .ok_or(Error::Identity)?;
    if instruction["type"] != "user"
        || instruction.get("prompt_index").is_some()
        || summary.is_empty()
    {
        return Err(Error::Identity);
    }
    matches_history(original, before, false)?;
    let compacted = checkpoint["compacted_history"]
        .as_array()
        .ok_or(Error::Identity)?;
    if !compacted.iter().any(|row| {
        row["type"] == "user"
            && row["synthetic_reason"] == "compaction_meta"
            && row["content"][0]["text"]
                .as_str()
                .is_some_and(|s| s.contains(summary))
    }) {
        return Err(Error::Identity);
    }
    matches_history(compacted, after, true)
}

impl History {
    pub(in super::super) fn before_compact(&mut self) -> Result<()> {
        if self.snapshot.is_some() {
            return self.check();
        }
        let dir = self.path.0.parent().ok_or(Error::Identity)?;
        let history = read(&self.path.0)?;
        if self.source.is_some()
            || self
                .prior
                .as_ref()
                .is_none_or(|(digest, _)| hash(&history) != *digest)
        {
            return Err(Error::Identity);
        }
        self.compact = Some(Before {
            history,
            requests: entries(&dir.join("compaction_requests"))?,
            checkpoints: entries(&dir.join("compaction_checkpoints"))?,
        });
        Ok(())
    }

    pub(in super::super) fn finish_compact(self, model: &str) -> Result<String> {
        let dir = self.path.0.parent().ok_or(Error::Identity)?;
        if let Some(prior) = self.snapshot.as_ref() {
            let snapshot = self.host.snapshot(Some(prior), None)?;
            if epoch()? != self.owner || dir.try_exists()? {
                return Err(Error::Identity);
            }
            return Ok(snapshot.digest);
        }
        let before = self.compact.ok_or(Error::Identity)?;
        let request = added(
            &dir.join("compaction_requests"),
            &before.requests,
            "request_id",
        )?;
        let checkpoint = added(
            &dir.join("compaction_checkpoints"),
            &before.checkpoints,
            "checkpoint_id",
        )?;
        let after = read(&self.path.0)?;
        verify(&before.history, &after, &request, &checkpoint, model)?;
        if epoch()? != self.owner || after == before.history {
            return Err(Error::Identity);
        }
        Ok(hash(&after))
    }
}

#[test]
fn rewrite_requires_both_histories_and_exact_summary() {
    use serde_json::json;
    let prior = json!({"type":"assistant","content":"old"});
    let next = json!({"type":"user","synthetic_reason":"compaction_meta","content":[{"type":"text","text":"Summary: accepted"}]});
    let request = json!({"trigger":"manual","model":"test","error":null,"summary":"<summary>accepted</summary>","chat_history":[prior,{"type":"user"}]});
    let checkpoint = json!({"compacted_history":[next]});
    let a = format!("{prior}\n");
    let b = format!("{next}\n");
    let valid = |old: &str, new: &str, q: &Value| {
        verify(old.as_bytes(), new.as_bytes(), q, &checkpoint, "test").is_ok()
    };
    assert!(valid(&a, &b, &request));
    let reminder = json!({"type":"user","synthetic_reason":"system_reminder",
        "content":[{"type":"text","text":"<system-reminder>context</system-reminder>"}]});
    let suffix = |row: &Value| valid(&a, &format!("{b}{row}\n"), &request);
    assert!(suffix(&reminder));
    for (field, value) in [
        ("content", json!(null)),
        ("prompt_index", json!(null)),
        ("extra", json!(true)),
        (
            "content",
            json!([reminder["content"][0],{"type":"text","text":"<user_query>other"}]),
        ),
        (
            "content",
            json!([{"type":"text","text":"<system-reminder><user_query>other</system-reminder>"}]),
        ),
    ] {
        let mut row = reminder.clone();
        row[field] = value;
        assert!(!suffix(&row));
    }
    assert!(!suffix(
        &json!({"type":"user","synthetic_reason":"system_reminder"})
    ));
    assert!(!valid(&b, &a, &request));
    assert!(!valid(&a, &format!("{b}{a}"), &request));
    assert!(!valid(&format!("{a}{a}"), &b, &request));
    for (field, value) in [
        ("trigger", "auto"),
        ("model", "other"),
        ("summary", "uncorrelated"),
        ("error", "failed"),
    ] {
        let mut q = request.clone();
        q[field] = json!(value);
        assert!(!valid(&a, &b, &q));
    }
}
