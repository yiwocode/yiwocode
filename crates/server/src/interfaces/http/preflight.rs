//! Read-only comparison. Only explicit single-file review returns source text.
use super::{Result, response::Reply};
use crate::{
    application::login::preflight::{Preview, Query, Source},
    domain::authorization::{AttachmentId, SessionId},
    interfaces::commands::overrides,
};
use data_encoding::HEXLOWER;
use serde::Deserialize;
use serde_json::json;
use yiwocode_protocol::{command::Part, error::ErrorCode::*, http};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    parts: Vec<Part>,
    #[serde(default, deserialize_with = "present")]
    overrides: Option<http::OverrideFields>,
    #[serde(default, deserialize_with = "present")]
    expected_digest: Option<String>,
}

fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub(super) fn decode(path: &str, data: &[u8]) -> Result<Query> {
    let session = path
        .strip_prefix("sessions/")
        .and_then(|p| p.strip_suffix("/inputs/preflight"))
        .and_then(SessionId::decode)
        .ok_or(NotFound)?;
    // Internally tagged Serde enums also accept numeric variant indices.
    // Inspect shape separately, then decode the original bytes to preserve
    // duplicate-field rejection.
    #[derive(Deserialize)]
    struct Shapes {
        parts: Vec<serde_json::Value>,
    }
    let shapes: Shapes = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
    if shapes.parts.iter().any(|item| !item["type"].is_string()) {
        return Err(InvalidArgument);
    }
    let input: Selection = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
    let settings = input
        .overrides
        .as_ref()
        .map(|o| overrides(&o.0))
        .transpose()?
        .unwrap_or_default();
    let expected = input
        .expected_digest
        .map(|d| {
            HEXLOWER
                .decode(d.as_bytes())
                .map_err(|_| InvalidArgument)?
                .try_into()
                .map_err(|_| InvalidArgument)
        })
        .transpose()?;
    let sources = input
        .parts
        .into_iter()
        .map(|part| {
            Ok(match part {
                Part::FileReference {
                    path,
                    version: None,
                } => Source::Project(path.as_str().into()),
                Part::Image { attachment_id } => Source::Upload(
                    AttachmentId::decode(attachment_id.as_str()).ok_or(InvalidArgument)?,
                    true,
                ),
                Part::File { attachment_id } => Source::Upload(
                    AttachmentId::decode(attachment_id.as_str()).ok_or(InvalidArgument)?,
                    false,
                ),
                _ => return Err(InvalidArgument),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Query {
        session,
        sources,
        settings,
        expected,
    })
}

pub(super) fn reply(preview: Preview) -> Reply {
    let parts: Vec<_> = preview
        .parts
        .iter()
        .map(|(source, object)| {
            let mut item = json!({
                "name": object.name(), "mediaType": object.media(),
                "size": object.content().len(), "sha256": HEXLOWER.encode(object.digest())
            });
            match source {
                Source::Project(path) => {
                    item["type"] = json!("file_reference");
                    item["path"] = json!(path);
                }
                Source::Upload(id, image) => {
                    item["type"] = json!(if *image { "image" } else { "file" });
                    item["attachmentId"] = json!(id.encode());
                }
            }
            item
        })
        .collect();
    let target = preview.target;
    Reply::new(json!({"sessionId":preview.session.encode(),"revision":target.revision,
        "bindingId":target.binding,"profileId":target.profile,"profileRevision":target.profile_revision,
        "model":target.launch.model(),"reasoning":target.launch.reasoning(),
        "totalBytes":preview.total,"parts":parts,"digest":HEXLOWER.encode(&preview.digest),
        "state":if preview.verified{"verified"}else{"preview"}}).to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paths {
    paths: Vec<String>,
}

pub(super) async fn context<S: crate::application::login::commands::CommandStore>(
    service: &tokio::sync::Mutex<super::State<'_, S>>,
    actor: &crate::application::login::PasswordSession,
    path: &str,
    data: &[u8],
    query: Option<&str>,
) -> Result<Reply> {
    let review = path.ends_with("/inputs/review");
    let suffix = if review {
        "/inputs/review"
    } else {
        "/inputs/context"
    };
    let session = path
        .strip_prefix("sessions/")
        .and_then(|p| p.strip_suffix(suffix))
        .and_then(SessionId::decode)
        .ok_or(NotFound)?;
    let paths = if review {
        let raw = query
            .and_then(|q| q.strip_prefix("path="))
            .filter(|q| !q.contains('&') && !q.is_empty())
            .ok_or(InvalidArgument)?;
        vec![super::workspace::form(raw)?]
    } else {
        let Paths { paths } = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
        paths
    };
    if paths.is_empty() {
        return Err(InvalidArgument);
    }
    let plan = service
        .lock()
        .await
        .flow
        .context_plan(actor, session)
        .await
        .map_err(super::projects::error)?;
    let result = plan.inspect(paths).await;
    let current = service
        .lock()
        .await
        .flow
        .context_plan(actor, session)
        .await
        .map_err(super::projects::error)?;
    if plan.scope != current.scope {
        return Err(PreviewExpired);
    }
    let mut items = Vec::new();
    for reference in result.map_err(super::projects::error)? {
        let object = reference.file.object;
        let bytes = object.content();
        let mut value = json!({"name":object.name(),"path":reference.path,"version":HEXLOWER.encode(&reference.version),
            "size":bytes.len(),"mediaType":object.media(),"sha256":HEXLOWER.encode(object.digest())});
        if review {
            // Match the postimage printed by Git. Only the binding-scoped version authorizes a selection.
            use sha1::{Digest, Sha1};
            let oid = Sha1::new()
                .chain_update(format!("blob {}\0", bytes.len()))
                .chain_update(bytes)
                .finalize();
            value["gitBlob"] = json!(HEXLOWER.encode(&oid));
            value["text"] = json!(std::str::from_utf8(bytes).map_err(|_| InvalidArgument)?);
        }
        items.push(value);
    }
    Ok(Reply::new(
        json!({"sessionId":session.encode(),"items":items}).to_string(),
    ))
}
