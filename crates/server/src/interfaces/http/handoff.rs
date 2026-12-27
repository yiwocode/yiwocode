//! A comparison draft cannot be submitted as consent. Project only the
//! reviewed transfer, public target policy and source coordinates.
use super::Result;
use crate::{
    application::login::{
        handoff::{Native, Preview, Query},
        preflight::{self, Source},
    },
    domain::{
        authorization::SessionId,
        handoff::{Content, Mode},
        profiles::Overrides,
    },
};
use data_encoding::HEXLOWER;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use yiwocode_protocol::{error::ErrorCode::*, http};

fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Draft {
    target_profile_id: String,
    #[serde(default, deserialize_with = "present")]
    target_model: Option<String>,
    #[serde(default, deserialize_with = "present")]
    target_effort: Option<String>,
    #[serde(default, deserialize_with = "present")]
    target_profile_revision: Option<i64>,
    #[serde(default, deserialize_with = "present")]
    mode: Option<String>,
    #[serde(default, deserialize_with = "present")]
    summary: Option<String>,
    #[serde(default, deserialize_with = "present")]
    references: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    selection: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    first_message: Option<String>,
}

pub(super) fn decode(path: &str, body: &[u8]) -> Result<Query> {
    let session = path
        .strip_prefix("sessions/")
        .and_then(|v| {
            v.strip_suffix("/handoffs/preview")
                .or_else(|| v.strip_suffix("/handoffs"))
        })
        .and_then(SessionId::decode)
        .ok_or(NotFound)?;
    let d: Draft = http::decode(http::VERSION, body).map_err(|_| InvalidArgument)?;
    let mode = match (
        d.mode.as_deref().unwrap_or("Summary"),
        d.summary,
        d.selection,
    ) {
        ("Empty", None, None) if d.references.is_none() => Mode::Empty,
        ("Summary", summary, None) if d.references.as_ref().is_none_or(|v| !v.is_empty()) => {
            Mode::Summary(summary)
        }
        ("Full", None, Some(ids)) if d.references.is_none() => Mode::Full(ids),
        _ => return Err(InvalidArgument),
    };
    let inputs = preflight::Query {
        session,
        sources: d
            .references
            .unwrap_or_default()
            .into_iter()
            .map(Source::Project)
            .collect(),
        settings: Overrides::default(),
        expected: None,
    };
    Ok(Query {
        inputs,
        target: d.target_profile_id,
        native: match (d.target_model, d.target_effort) {
            (Some(model), Some(effort)) => Some(Native {
                model,
                effort,
                revision: d.target_profile_revision.unwrap_or(1),
            }),
            (None, None) if d.target_profile_revision.is_none() => None,
            _ => return Err(InvalidArgument),
        },
        mode,
        first: d.first_message,
    })
}

pub(crate) fn project(p: Preview) -> Result<(Value, [u8; 32])> {
    let mut transfer = match p.content {
        Content::Empty => json!({"mode":"Empty"}),
        Content::Summary(summary) => {
            let mut references = Vec::new();
            for (source, object) in p.inputs.parts {
                let Source::Project(path) = source else {
                    return Err(StorageUnavailable);
                };
                references.push(json!({"path":path,"bytes":object.content().len(),"digest":HEXLOWER.encode(object.digest())}));
            }
            json!({"mode":"Summary","summary":summary,"references":references})
        }
        Content::Full(messages) => {
            let items: Vec<_> = messages
                .into_iter()
                .map(|m| json!({"itemId":m.id,"role":m.role,"text":m.text,"attachments":[]}))
                .collect();
            json!({"mode":"Full","messages":items})
        }
    };
    if let Some(first) = p.first {
        transfer["firstMessage"] = Value::String(first);
    }
    let destination = p.destination;
    let size = transfer.to_string().len();
    if size > destination.capacity() {
        return Err(PayloadTooLarge);
    }
    let source = p.inputs.target;
    let tools = |model: &str| {
        if model == "compact" {
            vec![]
        } else {
            vec!["/status"]
        }
    };
    let changes = match (
        tools(source.launch.model()).is_empty(),
        tools(destination.launch.model()).is_empty(),
    ) {
        (true, false) => vec!["/status available"],
        (false, true) => vec!["/status unavailable"],
        _ => vec![],
    };
    let mut view = json!({
        "state":"draft","sessionId":p.inputs.session.encode(),"revision":source.revision,
        "previousCoverage":p.coverage.previous,"missingTurnIds":p.coverage.missing,"capabilityChanges":changes,
        "sourceBindingId":source.binding,"sourceThroughSeq":p.through,"sourceProfileId":source.profile,
        "sourceProfileRevision":source.profile_revision,"sourceModel":source.launch.model(),
        "targetProfileId":destination.profile,"targetProfileRevision":destination.revision,
        "targetModel":destination.launch.model(),"targetIdentity":format!("Mock / {}@{}",destination.profile,destination.revision),
        "targetAccount":null,"newContext":true,"sourceTools":tools(source.launch.model()),"targetTools":tools(destination.launch.model()),
        "permissions":{"source":"ownerExecute","target":"ownerExecute","inheritGrants":false,"inheritApprovals":false},
        "queueEntryIds":p.queue,"queueDisposition":"keepSource","estimatedTokens":null,"estimatedCost":null,
        "risks":["contextLoss","additionalUsage","workspaceVisible","destinationChange","permissionsChange","toolsChange","reviewPrivateData"],
        "transfer":transfer,"transferBytes":size,"capacityBytes":destination.capacity()
    });
    if let Some(n) = &destination.native {
        let claude = destination.profile == "claude";
        let tools = |enabled| {
            if enabled {
                json!(["Read/Edit/Write/Bash if available (approval required), AskUserQuestion"])
            } else {
                json!(["Read/write/edit/run if available (approval required)"])
            }
        };
        view["sourceModel"] = json!(destination.source_model);
        view["targetModel"] = json!(n.model);
        view["targetEffort"] = json!(n.effort);
        view["targetIdentity"] = json!(if claude { "Claude Code" } else { "RPi" });
        view["sourceTools"] = tools(!claude);
        view["targetTools"] = tools(claude);
        view["capabilityChanges"] = json!([if claude {
            "Check each workspace tool request and answer questions separately"
        } else {
            "Workspace tools require approval when available"
        }]);
    }
    let mut digest = Sha256::new();
    digest.update(b"yiwo.handoff.draft.v1\0");
    digest.update(p.inputs.digest);
    digest.update(view.to_string().as_bytes());
    let digest: [u8; 32] = digest.finalize().into();
    view["digest"] = json!(HEXLOWER.encode(&digest));
    Ok((view, digest))
}
