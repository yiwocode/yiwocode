//! Read only the current session's native token counters. Never include
//! titles, paths or other signal fields in a client response.
use super::{Error, History, Path, Result, direct};
use serde_json::Value;
use std::{fs, io::Read};
use zeroize::Zeroizing;

fn metadata(path: &Path) -> Result<Value> {
    if !direct(path)? || !path.symlink_metadata()?.is_file() {
        return Err(Error::Identity);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    fs::File::open(path)?.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(Error::Identity);
    }
    Ok(yiwocode_protocol::checked_json(&bytes).map_err(super::super::super::GrokError::Json)?)
}

pub(crate) fn context(
    cwd: &Path,
    binding: &str,
    model: &str,
    request: &str,
    digest: &str,
) -> Result<(u32, u32)> {
    let (owner, id) = binding.split_once('/').ok_or(Error::Identity)?;
    let cwd = cwd.to_str().ok_or(Error::Identity)?;
    if !super::super::super::uuid(id) || super::epoch()? != owner {
        return Err(Error::Identity);
    }
    let history = History::open(cwd, id, owner, Some(digest))?;
    let dir = history.path.0.parent().ok_or(Error::Identity)?;
    let signals = metadata(&dir.join("signals.json"))?;
    let summary = metadata(&dir.join("summary.json"))?;
    let pair = verify(&signals, &summary, id, cwd, model, request).ok_or(Error::Identity)?;
    history.check()?;
    Ok(pair)
}

fn verify(
    signals: &Value,
    summary: &Value,
    id: &str,
    cwd: &str,
    model: &str,
    request: &str,
) -> Option<(u32, u32)> {
    if summary["info"]["id"] != id
        || summary["info"]["cwd"] != cwd
        || summary["current_model_id"] != model
        || summary["request_id"] != request
        || signals["primaryModelId"] != model
    {
        return None;
    }
    let used = u32::try_from(signals["contextTokensUsed"].as_u64()?).ok()?;
    let limit = u32::try_from(signals["contextWindowTokens"].as_u64()?).ok()?;
    (limit > 0).then_some((used, limit))
}

#[test]
fn context_tracks_the_bound_request_and_never_infers_counts() {
    use serde_json::json;
    let check = |s: &Value, request| {
        verify(
            s,
            &json!({"info":{"id":"i","cwd":"/work"},"current_model_id":"m","request_id":"r"}),
            "i",
            "/work",
            "m",
            request,
        )
    };
    let mut s = json!({"primaryModelId":"m","contextTokensUsed":0,"contextWindowTokens":100});
    assert_eq!(check(&s, "r"), Some((0, 100)));
    assert_eq!(check(&s, "old"), None);
    for (name, v) in [
        ("primaryModelId", json!("other")),
        ("contextTokensUsed", Value::Null),
        ("contextTokensUsed", json!(-1)),
        ("contextWindowTokens", json!(0)),
    ] {
        let old = s[name].take();
        s[name] = v;
        assert_eq!(check(&s, "r"), None);
        s[name] = old;
    }
}
