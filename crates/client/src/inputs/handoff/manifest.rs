//! Reject unreviewable content before returning a reservation to either UI.
use super::{Draft, Mode, hash};
use crate::{Error, sessions::id};
use serde_json::{Value, json};
use yiwocode_protocol::{Timestamp, events::snapshot::Snapshot};

fn check(ok: bool) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(Error::Protocol) }
}

fn outbound(data: &Value, s: &Snapshot, d: &Draft) -> Result<(), Error> {
    let mut expected = json!({"mode":d.mode});
    if let Some(first) = &d.first_message {
        expected["firstMessage"] = json!(first);
    }
    match d.mode {
        Mode::Empty => (),
        Mode::Summary => {
            let summary = data["summary"].as_str().ok_or(Error::Protocol)?;
            check(!summary.trim().is_empty() && d.summary.as_ref().is_none_or(|v| v == summary))?;
            let paths = d.references.as_deref().unwrap_or_default();
            let refs = data["references"].as_array().ok_or(Error::Protocol)?;
            check(refs.len() == paths.len())?;
            for (entry, path) in refs.iter().zip(paths) {
                check(
                    entry.as_object().is_some_and(|o| o.len() == 3)
                        && entry["path"] == *path
                        && entry["bytes"].is_u64()
                        && entry["digest"].as_str().is_some_and(hash),
                )?;
            }
            expected["summary"] = json!(summary);
            expected["references"] = json!(refs);
        }
        Mode::Full => {
            let mut items = Vec::new();
            for key in d.selection.as_ref().ok_or(Error::Protocol)? {
                let found = s
                    .recent_items
                    .iter()
                    .find(|m| m.item_id.as_str() == key)
                    .ok_or(Error::Protocol)?;
                let role = found.role.as_ref().ok_or(Error::Protocol)?.as_str();
                check(matches!(role, "user" | "assistant"))?;
                items.push(json!({"itemId":key,"text":found.text,"role":role,"attachments":[]}));
            }
            expected["messages"] = json!(items);
        }
    }
    check(data == &expected)
}

pub(super) fn validate(p: &Value, s: &Snapshot, d: &Draft) -> Result<(), Error> {
    const FIELDS: &[&str] = &[
        "state",
        "sessionId",
        "revision",
        "previousCoverage",
        "missingTurnIds",
        "capabilityChanges",
        "sourceBindingId",
        "sourceThroughSeq",
        "sourceProfileId",
        "sourceProfileRevision",
        "sourceModel",
        "targetProfileId",
        "targetProfileRevision",
        "targetModel",
        "targetIdentity",
        "targetAccount",
        "newContext",
        "sourceTools",
        "targetTools",
        "permissions",
        "queueEntryIds",
        "queueDisposition",
        "estimatedTokens",
        "estimatedCost",
        "risks",
        "transfer",
        "transferBytes",
        "capacityBytes",
        "digest",
        "previewId",
        "expiresAt",
        "heldEntryIds",
    ];
    check(p.as_object().is_some_and(|o| {
        o.len() == FIELDS.len() + usize::from(d.target_model.is_some())
            && FIELDS.iter().all(|k| o.contains_key(*k))
    }))?;
    let target = p["targetProfileRevision"].as_u64().ok_or(Error::Protocol)?;
    let binding = &s.binding;
    check(
        p["state"] == "previewed"
            && p["revision"] == s.revision + 1
            && p["sessionId"] == s.session_id.as_str()
            && p["sourceBindingId"] == binding.binding_id.as_str()
            && p["sourceThroughSeq"] == s.through_seq
            && p["sourceProfileId"] == binding.profile_id.as_str()
            && p["sourceProfileRevision"] == binding.profile_revision
            && p["targetProfileId"] == d.target_profile_id
            && p["newContext"] == true
            && p["targetAccount"].is_null()
            && p["estimatedTokens"].is_null()
            && p["estimatedCost"].is_null(),
    )?;
    check(
        p["previewId"].as_str().is_some_and(hash)
            && p["digest"].as_str().is_some_and(hash)
            && p["expiresAt"]
                .as_str()
                .is_some_and(|v| Timestamp::try_from(v.to_owned()).is_ok()),
    )?;
    if let Some(model) = &d.target_model {
        let claude = d.target_profile_id == "claude";
        let tools = |allowed| {
            if allowed {
                json!(["Read/Edit/Write/Bash if available (approval required), AskUserQuestion"])
            } else {
                json!(["Read/write/edit/run if available (approval required)"])
            }
        };
        check(
            target == d.target_profile_revision.unwrap_or(1)
                && p["targetModel"] == model.as_str()
                && p["targetEffort"].as_str() == d.target_effort.as_deref()
                && p["sourceModel"].as_str() == binding.model.as_ref().map(|s| s.as_str())
                && binding.profile_id.as_str() == if claude { "rpi" } else { "claude" }
                && p["targetIdentity"] == if claude { "Claude Code" } else { "RPi" }
                && p["sourceTools"] == tools(!claude)
                && p["targetTools"] == tools(claude)
                && p["capabilityChanges"]
                    == json!([if claude {
                        "Check each workspace tool request and answer questions separately"
                    } else {
                        "Workspace tools require approval when available"
                    }]),
        )?;
    } else {
        check(p["targetIdentity"] == format!("Mock / {}@{}", d.target_profile_id, target))?;
        for field in ["sourceModel", "targetModel"] {
            check(matches!(
                p[field].as_str(),
                Some("compact" | "deterministic")
            ))?;
        }
        for field in ["sourceTools", "targetTools", "capabilityChanges"] {
            check(p[field].as_array().is_some_and(|a| {
                a.iter().all(|v| {
                    matches!(
                        v.as_str(),
                        Some("/status" | "/status available" | "/status unavailable")
                    )
                })
            }))?;
        }
    }
    check(
        p["permissions"]
            == json!({"source":"ownerExecute","target":"ownerExecute","inheritGrants":false,"inheritApprovals":false})
            && p["risks"]
                == json!([
                    "contextLoss",
                    "additionalUsage",
                    "workspaceVisible",
                    "destinationChange",
                    "permissionsChange",
                    "toolsChange",
                    "reviewPrivateData"
                ]),
    )?;
    let queue: Vec<_> = s.queue.iter().map(|q| q.entry_id.as_str()).collect();
    check(
        p["queueDisposition"] == "keepSource"
            && p["queueEntryIds"] == json!(queue)
            && p["heldEntryIds"] == p["queueEntryIds"],
    )?;
    let missing = p["missingTurnIds"].as_array().ok_or(Error::Protocol)?;
    check(
        missing.len() <= 4096
            && missing.iter().all(|v| v.as_str().is_some_and(id))
            && ((p["previousCoverage"].is_null() && missing.is_empty())
                || p["previousCoverage"]
                    .as_u64()
                    .is_some_and(|v| v <= s.through_seq)),
    )?;
    outbound(&p["transfer"], s, d)?;
    let size = p["transfer"].to_string().len() as u64;
    check(p["transferBytes"] == size && p["capacityBytes"].as_u64().is_some_and(|v| v >= size))
}
