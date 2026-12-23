//! Preview metadata without uploading. Confirmation repeats the read and
//! compares the complete review before the first potentially durable request.
use super::{Room, visible};
use crate::{
    Error,
    profiles::{Overrides, Parameters},
    sessions::{id, key},
};
use data_encoding::{BASE64, HEXLOWER};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(crate) const LIMIT: usize = 256 * 1024;

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub session_id: String,
    pub request_id: String,
    #[serde(default, deserialize_with = "present")]
    pub local_name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub local_data: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub project_path: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub confirm_digest: Option<String>,
    #[serde(default, deserialize_with = "crate::profiles::turn_settings")]
    pub overrides: Overrides,
}

pub(crate) struct Local {
    name: String,
    pub(crate) data: Zeroizing<Vec<u8>>,
}

pub(super) fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Request {
    pub(crate) fn selection(&mut self) -> Result<Selection, Error> {
        if !id(&self.session_id)
            || !key(&self.request_id)
            || matches!(self.request_id.as_str(), "." | "..")
            || !self.overrides.valid()
            || self.confirm_digest.as_deref().is_some_and(|d| !digest(d))
        {
            return Err(Error::ScriptUsage);
        }
        let local = match (self.local_name.take(), self.local_data.take()) {
            (None, None) => None,
            (Some(name), Some(data)) => {
                let encoded = Zeroizing::new(data);
                let bytes = BASE64
                    .decode(encoded.as_bytes())
                    .map_err(|_| Error::ScriptUsage)?;
                Some(Local::new(name, Zeroizing::new(bytes))?)
            }
            _ => return Err(Error::ScriptUsage),
        };
        Selection::new(self.request_id.clone(), local, self.project_path.take())
    }
}

impl Local {
    pub(crate) fn new(name: String, data: Zeroizing<Vec<u8>>) -> Result<Self, Error> {
        if name.is_empty()
            || name.len() > 200
            || name.trim() != name
            || name.ends_with('.')
            || name.contains(['/', '\\', ':'])
            || !visible(&name)
            || data.len() > LIMIT
        {
            return Err(Error::ScriptUsage);
        }
        Ok(Self { name, data })
    }
    pub(crate) fn info(&self) -> Result<Info, Error> {
        let media = if self.data.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if self.name.to_ascii_lowercase().ends_with(".png") {
            return Err(Error::ScriptUsage);
        } else if std::str::from_utf8(&self.data).is_ok() && !self.data.contains(&0) {
            "text/plain"
        } else {
            "application/octet-stream"
        };
        Ok(Info {
            name: self.name.clone(),
            media_type: media.into(),
            size: self.data.len(),
            sha256: HEXLOWER.encode(&Sha256::digest(self.data.as_slice())),
        })
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Info {
    pub name: String,
    pub media_type: String,
    pub size: usize,
    pub sha256: String,
}

pub(crate) struct Selection {
    request: String,
    local: Option<Local>,
    path: Option<String>,
}

impl Selection {
    pub(crate) fn new(
        request: String,
        local: Option<Local>,
        path: Option<String>,
    ) -> Result<Self, Error> {
        if (local.is_none() && path.is_none())
            || path
                .as_deref()
                .is_some_and(|s| s.is_empty() || s.len() > 4096 || !visible(s))
        {
            return Err(Error::ScriptUsage);
        }
        Ok(Self {
            request,
            local,
            path,
        })
    }
}

struct Inspection<'a> {
    settings: &'a Parameters,
    overrides: &'a Overrides,
    parts: Vec<Value>,
}

impl Room<'_> {
    async fn inspect(
        &self,
        query: &Inspection<'_>,
        expected: Option<&str>,
    ) -> Result<(String, Vec<Info>), Error> {
        let mut body = json!({"parts":query.parts,"overrides":query.overrides});
        if let Some(d) = expected {
            body["expectedDigest"] = json!(d);
        }
        let data = self
            .call("inputs/preflight", Some(body.to_string()), None)
            .await?;
        let observed = data["digest"]
            .as_str()
            .filter(|d| digest(d))
            .ok_or(Error::Protocol)?;
        let parts = data["parts"].as_array().ok_or(Error::Protocol)?;
        if data["state"]
            != if expected.is_some() {
                "verified"
            } else {
                "preview"
            }
            || expected.is_some_and(|d| observed != d)
            || data["model"] != query.settings.model
            || data["reasoning"] != query.settings.reasoning
            || parts.len() != query.parts.len()
        {
            return Err(Error::Conflict);
        }
        let mut files = Vec::new();
        let mut total = 0;
        for (part, source) in parts.iter().zip(&query.parts) {
            let info: Info = serde_json::from_value(part.clone())?;
            if source
                .as_object()
                .is_none_or(|fields| fields.iter().any(|(k, v)| part[k] != *v))
                || info.size > LIMIT
                || !digest(&info.sha256)
                || !visible(&info.name)
                || !matches!(
                    info.media_type.as_str(),
                    "text/plain" | "image/png" | "application/octet-stream"
                )
                || (query.settings.model == "compact" && info.media_type != "text/plain")
                || source["path"]
                    .as_str()
                    .is_some_and(|p| p.rsplit('/').next() != Some(info.name.as_str()))
            {
                return Err(Error::Protocol);
            }
            total += info.size;
            files.push(info);
        }
        if data["totalBytes"] != total {
            return Err(Error::Protocol);
        }
        Ok((observed.into(), files))
    }

    pub(crate) async fn files(
        &self,
        selection: &Selection,
        overrides: &Overrides,
        confirm: Option<&str>,
        before_upload: impl Future<Output = std::io::Result<()>>,
    ) -> Result<Value, Error> {
        let sid = self.session()?;
        let settings = self.wire.preview(self.token, sid, overrides).await?;
        let local = selection.local.as_ref().map(Local::info).transpose()?;
        if settings.model == "compact"
            && local.as_ref().is_some_and(|v| v.media_type != "text/plain")
        {
            return Err(Error::Status(422));
        }
        let mut query = Inspection {
            settings: &settings,
            overrides,
            parts: Vec::new(),
        };
        let mut files = Vec::new();
        let mut metadata = Vec::new();
        if let Some(info) = local {
            let mut file = serde_json::to_value(&info)?;
            file["source"] = json!("local");
            files.push(file);
            metadata.push(info);
        }
        let mut remote = None;
        if let Some(path) = &selection.path {
            query
                .parts
                .push(json!({"type":"file_reference","path":path}));
            let (digest, mut items) = self.inspect(&query, None).await?;
            let info = items.pop().ok_or(Error::Protocol)?;
            let mut file = serde_json::to_value(&info)?;
            file["source"] = json!("project");
            file["path"] = json!(path);
            files.push(file);
            metadata.push(info);
            remote = Some(digest);
        }
        let state = self.state;
        let mut output = json!({"state":"preview","serverId":state.server_id,"epoch":state.epoch,"sessionId":sid,
            "requestId":selection.request,"bindingId":state.binding.binding_id,"revision":state.revision,
            "profileId":state.binding.profile_id,"profileRevision":state.binding.profile_revision,
            "model":settings.model,"reasoning":settings.reasoning,"files":files,"agentDelivery":false,
            "visibility":"sessionReaders"});
        let bytes = serde_json::to_vec(&(
            &self.wire.address,
            &self.wire.user,
            &output,
            overrides,
            &remote,
        ))?;
        // Scope the comparison to this login, even without a server-side
        // reference. Never serialize the credential or send the tag as a grant.
        let mut tag =
            Hmac::<Sha256>::new_from_slice(self.token.as_bytes()).map_err(|_| Error::Denied)?;
        tag.update(b"yiwo.files.review.v1\0");
        tag.update(&bytes);
        let review = HEXLOWER.encode(&tag.finalize().into_bytes());
        output["digest"] = json!(review);
        let Some(expected) = confirm else {
            return Ok(output);
        };
        if expected != review {
            return Err(Error::Conflict);
        }
        if let Some(digest) = remote.as_deref() {
            let (verified, actual) = self.inspect(&query, Some(digest)).await?;
            // The reference is always last and is the only part before upload.
            if actual.first() != metadata.last() {
                return Err(Error::Conflict);
            }
            if selection.local.is_none() {
                output["selectionDigest"] = json!(verified);
                output["state"] = json!("verified");
                return Ok(output);
            }
        }
        let local = selection.local.as_ref().ok_or(Error::ScriptUsage)?;
        let unconfirmed = |e| Error::UploadUnconfirmed(selection.request.clone(), Box::new(e));

        let info = metadata.first().ok_or(Error::Protocol)?;
        let mut body = serde_json::to_value(info)?;
        body["data"] = json!(BASE64.encode(&local.data));
        before_upload.await?;
        let saved = self
            .call(
                "attachments",
                Some(body.to_string()),
                Some(&selection.request),
            )
            .await
            .map_err(|e| match e {
                Error::Denied | Error::Conflict | Error::RateLimited | Error::Status(400..=499) => {
                    e
                }
                _ => unconfirmed(e),
            })?;
        async {
            let aid = saved["attachmentId"]
                .as_str()
                .filter(|v| id(v))
                .ok_or(Error::Protocol)?;
            if saved["state"] != "ready" || serde_json::from_value::<Info>(saved.clone())? != *info
            {
                return Err(Error::Protocol);
            }
            let kind = if info.media_type == "image/png" {
                "image"
            } else {
                "file"
            };
            query
                .parts
                .insert(0, json!({"type":kind,"attachmentId":aid}));
            output["attachmentId"] = json!(aid);
            let (digest, actual) = self.inspect(&query, None).await?;
            if actual != metadata || self.inspect(&query, Some(&digest)).await?.1 != metadata {
                return Err(Error::Conflict);
            }
            if let Some(expected) = remote.as_deref() {
                query.parts.remove(0);
                let (_, reference) = self.inspect(&query, Some(expected)).await?;
                if reference.first() != metadata.last() {
                    return Err(Error::Conflict);
                }
            }
            output["selectionDigest"] = json!(digest);
            output["state"] = json!("verified");
            Ok(output)
        }
        .await
        .map_err(unconfirmed)
    }
}
