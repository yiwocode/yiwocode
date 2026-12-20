//! The upload exception is limited to this one route. Even image
//! downloads are JSON data pages, never browser-executable responses.
use super::{Result, projects::key};
use crate::{
    application::login::sessions::Operation,
    domain::{
        attachments::{MAX_BYTES, Object},
        authorization::{AttachmentId, SessionId},
    },
};
use data_encoding::{BASE64, HEXLOWER};
use hyper::{Method, Request};
use serde::Deserialize;
use yiwocode_protocol::{error::ErrorCode::*, http};
use zeroize::Zeroizing;

pub(super) const MAX_BODY: usize = 352 * 1024;

pub(super) fn collection(path: &str) -> Option<SessionId> {
    path.strip_prefix("sessions/")?
        .strip_suffix("/attachments")
        .and_then(SessionId::decode)
}

pub(super) fn item(path: &str) -> Option<(SessionId, AttachmentId)> {
    let (parent, id) = path.rsplit_once('/')?;
    Some((collection(parent)?, AttachmentId::decode(id)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Upload {
    name: String,
    media_type: String,
    size: u64,
    sha256: String,
    data: String,
}

pub(super) fn decode(request: &Request<()>, path: &str, data: &[u8]) -> Result<Operation> {
    if request.method() == Method::GET {
        let (session, id) = item(path).ok_or(NotFound)?;
        let offset = request
            .uri()
            .query()
            .and_then(|q| q.strip_prefix("offset="))
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or(InvalidArgument)?;
        return Ok(Operation::Download(session, id, offset));
    }
    if request.method() != Method::POST {
        return Err(NotFound);
    }
    let session = collection(path).ok_or(NotFound)?;
    let key = key(request)?;
    let body: Upload = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
    let encoded = Zeroizing::new(body.data);
    if body.size > MAX_BYTES as u64 || encoded.len() > BASE64.encode_len(MAX_BYTES) {
        return Err(PayloadTooLarge);
    }
    if body.sha256.len() != 64 {
        return Err(InvalidArgument);
    }
    let digest = HEXLOWER
        .decode(body.sha256.as_bytes())
        .map_err(|_| InvalidArgument)?
        .try_into()
        .map_err(|_| InvalidArgument)?;
    let bytes = Zeroizing::new(
        BASE64
            .decode(encoded.as_bytes())
            .map_err(|_| InvalidArgument)?,
    );
    if bytes.len() as u64 != body.size {
        return Err(InvalidArgument);
    }
    let object =
        Object::checked(body.name, body.media_type, bytes, digest).ok_or(InvalidArgument)?;
    Ok(Operation::Upload(session, object, key))
}
