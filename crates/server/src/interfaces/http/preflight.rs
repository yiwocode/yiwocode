//! Read-only comparison. Do not serialize source bytes, native identities
//! or host filesystem metadata.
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
                Part::FileReference { path } => Source::Project(path.as_str().into()),
                Part::Image { attachment_id } => Source::Upload(
                    AttachmentId::decode(attachment_id.as_str()).ok_or(InvalidArgument)?,
                    true,
                ),
                Part::File { attachment_id } => Source::Upload(
                    AttachmentId::decode(attachment_id.as_str()).ok_or(InvalidArgument)?,
                    false,
                ),
                Part::Text { .. } => return Err(InvalidArgument),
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
