//! Versioned draft metadata and single-attempt attachment storage. Neither local
//! paths nor file bytes are part of a turn. Only a checked receipt supplies an ID.
use super::{
    Room,
    files::{Info, LIMIT, Local, digest},
    visible,
};
use crate::{Error, sessions::id};
use data_encoding::BASE64;
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{VERSION, http};

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Context {
    pub items: Vec<Item>,
    pub audience: Option<Audience>,
    pub reasoning: Option<String>,
    pub turn_model: Option<String>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Audience {
    pub site: String,
    pub owner: String,
    pub others: Vec<String>,
    pub revision: u64,
}

#[derive(Clone, PartialEq)]
pub(crate) enum Upload {
    Pending,
    Unknown,
    Stored(String),
}

#[derive(Clone, PartialEq)]
pub(crate) enum Source {
    Project {
        version: String,
        lines: Option<(usize, usize)>,
    },
    Device {
        key: String,
        upload: Upload,
    },
}

#[derive(Clone, PartialEq)]
pub(crate) struct Item {
    pub path: String,
    pub source: Source,
    pub info: Info,
    pub sample: String,
}

impl Item {
    pub fn device(&self) -> bool {
        matches!(self.source, Source::Device { .. })
    }

    pub fn upload(&self) -> Option<&Upload> {
        match &self.source {
            Source::Project { .. } => None,
            Source::Device { upload, .. } => Some(upload),
        }
    }

    pub fn check(&self, file: &Local) -> Result<(), Error> {
        if !self.device() || self.info != file.info()? {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

impl Context {
    pub fn active(&self) -> bool {
        self.reasoning.is_some() || !self.items.is_empty()
    }

    pub fn push(&mut self, item: Item) -> Result<(), Error> {
        if item.info.size > LIMIT
            || self.items.len() >= 8
            || self.items.iter().map(|i| i.info.size).sum::<usize>() + item.info.size > 2 * LIMIT
        {
            return Err(Error::TransferSize(Box::new(Error::FileUsage)));
        }
        if !matches!(item.info.media_type.as_str(), "text/plain" | "image/png") {
            return Err(Error::TransferContent(Box::new(Error::FileUsage)));
        }
        if self
            .items
            .iter()
            .any(|i| i.path == item.path && i.device() == item.device())
        {
            return Err(Error::Conflict);
        }
        self.items.push(item);
        Ok(())
    }

    // Validate the complete command before an upload using IDs of identical
    // encoded length. No placeholder may reach the actual submission.
    pub fn payload(&self, text: &str, preflight: bool) -> Result<Value, Error> {
        if text.trim().is_empty() || text.trim() == "/compact" {
            return Err(Error::ScriptUsage);
        }
        let mut parts = vec![json!({"type":"text","text":text})];
        for item in &self.items {
            parts.push(match &item.source {
                Source::Project { version, lines:Some((start,end)) } =>
                    json!({"type":"line_reference","version":version,"path":item.path,"startLine":start,"endLine":end}),
                Source::Project { version, lines:None } => {
                    json!({"type":"file_reference","version":version,"path":item.path})
                }
                Source::Device { key, upload } => {
                    let aid = match upload {
                        Upload::Stored(aid) => aid,
                        Upload::Pending if preflight => key,
                        _ => return Err(Error::Conflict),
                    };
                    let kind = if item.info.media_type == "image/png" {
                        "image"
                    } else {
                        "file"
                    };
                    json!({"type":kind,"attachmentId":aid})
                }
            });
        }
        let mut body = json!({"content":parts});
        if let Some(effort) = &self.reasoning {
            body["overrides"] = json!({"reasoning":effort});
        }
        if let Some(model) = &self.turn_model {
            if self.reasoning.is_none()
                || yiwocode_protocol::native::provider_model(model).is_none()
            {
                return Err(Error::Conflict);
            }
            body["overrides"]["modelForTurn"] = json!(model);
        }
        Ok(body)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct References {
    session_id: String,
    items: Vec<Reference>,
}

#[derive(Deserialize)]
struct Reference {
    path: String,
    version: String,
    #[serde(flatten)]
    info: Info,
}

fn references(raw: &[u8], sid: &str, paths: &[&str]) -> Result<Vec<Item>, Error> {
    let data: References = http::decode(VERSION, raw)?;
    if data.session_id != sid || data.items.len() != paths.len() {
        return Err(Error::Protocol);
    }
    data.items
        .into_iter()
        .zip(paths)
        .map(|(r, &path)| {
            if r.path != path
                || !visible(path)
                || !crate::review::valid(path)
                || r.info.media_type != "text/plain"
                || r.info.size > LIMIT
                || path.rsplit('/').next() != Some(r.info.name.as_str())
                || !digest(&r.info.sha256)
                || !digest(&r.version)
            {
                return Err(Error::Protocol);
            }
            Ok(Item {
                path: r.path,
                info: r.info,
                source: Source::Project {
                    version: r.version,
                    lines: None,
                },
                sample: String::new(),
            })
        })
        .collect()
}

fn stored(raw: &[u8], sid: &str, info: &Info) -> Result<String, Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Saved {
        session_id: String,
        state: String,
        attachment_id: String,
        #[serde(flatten)]
        info: Info,
    }
    let data: Saved = http::decode(VERSION, raw)?;
    if data.session_id != sid
        || data.state != "ready"
        || !id(&data.attachment_id)
        || data.info != *info
    {
        return Err(Error::Protocol);
    }
    Ok(data.attachment_id)
}

impl Room<'_> {
    pub(crate) async fn audience(&self) -> Result<Audience, Error> {
        let members = self.wire.members(self.token, self.session()?).await?;
        let mut others: Vec<_> = members.items.into_iter().map(|m| m.user_id).collect();
        others.sort();
        Ok(Audience {
            site: self.wire.address.clone(),
            owner: self.wire.user.clone(),
            others,
            revision: members.acl_revision,
        })
    }

    pub(crate) async fn review_source(&self, path: &str) -> Result<(Item, String, String), Error> {
        let sid = self.session()?;
        let raw = self
            .wire
            .request(
                &format!(
                    "sessions/{sid}/inputs/review?path={}",
                    crate::review::encode(path)
                ),
                None,
                Some(self.token),
                200,
            )
            .await?;
        let item = references(&raw, sid, &[path])?
            .pop()
            .ok_or(Error::Protocol)?;
        #[derive(Deserialize)]
        struct Review {
            items: Vec<Content>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Content {
            text: String,
            git_blob: String,
        }
        let mut review: Review = http::decode(VERSION, &raw)?;
        let Content { text, git_blob } = review.items.pop().ok_or(Error::Protocol)?;
        if git_blob.len() != 40
            || !git_blob.bytes().all(|b| b.is_ascii_hexdigit())
            || text.len() != item.info.size
            || text.contains('\0')
        {
            return Err(Error::Protocol);
        }
        Ok((item, text, git_blob))
    }

    pub(crate) async fn claude_suggestions(&self, query: &str) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Suggestions {
            session_id: String,
            paths: Vec<String>,
        }
        let sid = self.session()?;
        let raw = self
            .wire
            .request(
                &format!("sessions/{sid}/inputs/context"),
                Some(json!({"claude":"suggest","query":query}).to_string()),
                Some(self.token),
                200,
            )
            .await?;
        let result: Suggestions = http::decode(VERSION, &raw)?;
        if result.session_id != sid
            || result.paths.len() > 8
            || result.paths.iter().enumerate().any(|(i, p)| {
                !visible(p)
                    || !crate::review::valid(p)
                    || p.split('/').any(|s| s.starts_with('.') || s.trim() != s)
                    || result.paths[..i].contains(p)
            })
        {
            return Err(Error::Protocol);
        }
        Ok(result.paths)
    }
    pub(crate) async fn claude_reference(&self, path: &str) -> Result<Item, Error> {
        let sid = self.session()?;
        let raw = self
            .wire
            .request(
                &format!("sessions/{sid}/inputs/context"),
                Some(json!({"claude":"read","path":path}).to_string()),
                Some(self.token),
                200,
            )
            .await?;
        references(&raw, sid, &[path])?.pop().ok_or(Error::Protocol)
    }

    pub(crate) async fn references(&self, paths: &[&str]) -> Result<Vec<Item>, Error> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let sid = self.session()?;
        let raw = self
            .wire
            .request(
                &format!("sessions/{sid}/inputs/context"),
                Some(json!({"paths":paths}).to_string()),
                Some(self.token),
                200,
            )
            .await?;
        references(&raw, sid, paths)
    }

    pub(crate) async fn verify_references(&self, items: &[Item]) -> Result<(), Error> {
        let refs = items.iter().filter(|i| !i.device());
        let paths: Vec<_> = refs.clone().map(|i| i.path.as_str()).collect();
        for (old, new) in refs.zip(self.references(&paths).await?) {
            if !matches!((&old.source,&new.source),(Source::Project{version:a,..},Source::Project{version:b,..}) if a==b)
                || old.info != new.info
            {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }

    pub(crate) async fn store(
        &self,
        item: &mut Item,
        file: &Local,
        revision: u64,
    ) -> Result<(), Error> {
        let sid = self.session()?;
        item.check(file)?;
        let Source::Device { key, upload } = &mut item.source else {
            return Err(Error::Conflict);
        };
        if *upload != Upload::Pending {
            return Err(Error::Conflict);
        }
        let mut body = serde_json::to_value(&item.info)?;
        body["data"] = json!(BASE64.encode(&file.data));
        body["aclRevision"] = json!(revision);
        *upload = Upload::Unknown;
        let raw = match self
            .wire
            .exchange(
                &format!("sessions/{sid}/attachments"),
                Some(body.to_string()),
                Some(self.token),
                201,
                Some(key),
            )
            .await
        {
            Ok(raw) => raw,
            Err(
                e @ (Error::Conflict
                | Error::Denied
                | Error::RateLimited
                | Error::Status(400 | 404 | 413 | 422)),
            ) => {
                *upload = Upload::Pending;
                return Err(e);
            }
            Err(e) => return Err(Error::UploadUnconfirmed(key.clone(), Box::new(e))),
        };
        *upload = Upload::Stored(
            stored(&raw, sid, &item.info)
                .map_err(|e| Error::UploadUnconfirmed(key.clone(), Box::new(e)))?,
        );
        Ok(())
    }

    pub(crate) async fn lookup_upload(&self, item: &mut Item) -> Result<(), Error> {
        let sid = self.session()?;
        let Source::Device { key, upload } = &mut item.source else {
            return Err(Error::Conflict);
        };
        let raw = self
            .wire
            .request(
                &format!("sessions/{sid}/attachments/lookup"),
                Some(json!({"key":key}).to_string()),
                Some(self.token),
                200,
            )
            .await?;
        let aid = stored(&raw, sid, &item.info)?;
        if matches!(upload, Upload::Stored(previous) if *previous!=aid) {
            return Err(Error::Conflict);
        }
        *upload = Upload::Stored(aid);
        Ok(())
    }

    pub(crate) async fn remove_upload(&self, item: &Item) -> Result<(), Error> {
        let sid = self.session()?;
        let Some(Upload::Stored(aid)) = item.upload() else {
            return Err(Error::Conflict);
        };
        if !id(aid) {
            return Err(Error::Protocol);
        }
        self.wire
            .delete_attachment(&format!("sessions/{sid}/attachments/{aid}"), self.token)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    fn local(text: &str) -> Local {
        Local::new("same.txt".into(), Zeroizing::new(text.as_bytes().to_vec())).unwrap()
    }
    fn device(upload: Upload) -> Item {
        Item {
            path: "private/same.txt".into(),
            source: Source::Device {
                key: "1".repeat(32),
                upload,
            },
            info: local("device").info().unwrap(),
            sample: "device".into(),
        }
    }
    fn response() -> Value {
        json!({"sessionId":"sid","items":[{"path":"same.txt","name":"same.txt","version":"a".repeat(64),
            "sha256":"b".repeat(64),"mediaType":"text/plain","size":7}]})
    }

    #[test]
    fn project_resolution_pins_the_exact_order_session_and_both_hashes() {
        let decode = |v: &Value| references(v.to_string().as_bytes(), "sid", &["same.txt"]);
        assert!(decode(&response()).is_ok());
        for (name, value) in [
            ("path", json!("other.txt")),
            ("name", json!("other.txt")),
            ("version", json!("a".repeat(63))),
            ("sha256", json!("A".repeat(64))),
            ("mediaType", json!("image/png")),
            ("size", json!(LIMIT + 1)),
        ] {
            let mut v = response();
            v["items"][0][name] = value;
            assert!(decode(&v).is_err(), "{name}");
        }
        assert!(references(response().to_string().as_bytes(), "other", &["same.txt"]).is_err());
        assert!(
            references(
                response().to_string().as_bytes(),
                "sid",
                &["same.txt", "other"]
            )
            .is_err()
        );
    }

    #[test]
    fn unacknowledged_uploads_never_turn_into_partial_or_text_only_messages() {
        let mut ctx = Context {
            reasoning: Some("high".into()),
            ..Context::default()
        };
        ctx.push(device(Upload::Pending)).unwrap();
        ctx.push(
            references(response().to_string().as_bytes(), "sid", &["same.txt"])
                .unwrap()
                .remove(0),
        )
        .unwrap();
        assert!(ctx.payload("hello", false).is_err());
        assert!(ctx.payload("hello", true).is_ok());
        ctx.items[0] = device(Upload::Unknown);
        assert!(ctx.payload("hello", true).is_err());
        assert!(ctx.payload("hello", false).is_err());
        ctx.items[0] = device(Upload::Stored("2".repeat(32)));
        let mut image = device(Upload::Stored("3".repeat(32)));
        image.path = "other/image.png".into();
        image.info.media_type = "image/png".into();
        ctx.push(image).unwrap();
        assert_eq!(
            ctx.payload("hello", false).unwrap(),
            json!({"content":[
            {"type":"text","text":"hello"},
            {"type":"file","attachmentId":"2".repeat(32)},
            {"type":"file_reference","version":"a".repeat(64),"path":"same.txt"},
            {"type":"image","attachmentId":"3".repeat(32)}
        ],"overrides":{"reasoning":"high"}})
        );
        assert!(ctx.payload(" /compact ", false).is_err());
    }

    #[test]
    fn changed_device_bytes_and_wrong_upload_receipts_are_rejected() {
        let item = device(Upload::Pending);
        assert!(item.check(&local("device")).is_ok());
        assert!(item.check(&local("change")).is_err());
        let mut response = serde_json::to_value(&item.info).unwrap();
        response["attachmentId"] = json!("a".repeat(32));
        response["state"] = json!("ready");
        response["sessionId"] = json!("sid");
        let decode = |v: &Value| stored(v.to_string().as_bytes(), "sid", &item.info);
        assert!(decode(&response).is_ok());
        for (name, value) in [
            ("attachmentId", json!("../escape")),
            ("state", json!("pending")),
            ("sessionId", json!("other")),
            ("size", json!(7)),
            ("sha256", json!("f".repeat(64))),
            ("mediaType", json!("image/png")),
        ] {
            let mut v = response.clone();
            v[name] = value;
            assert!(decode(&v).is_err(), "{name}");
        }
    }

    #[test]
    fn reject_duplicate_excess_and_oversized_selections_without_mutation() {
        let mut ctx = Context::default();
        let mut item = device(Upload::Pending);
        item.info.size = LIMIT;
        ctx.push(item.clone()).unwrap();
        assert!(ctx.push(item.clone()).is_err());
        item.path = "another".into();
        ctx.push(item.clone()).unwrap();
        item.path = "excess".into();
        assert!(ctx.push(item).is_err());
        assert_eq!(ctx.items.len(), 2);
        ctx.items.clear();
        for n in 0..9 {
            let mut item = device(Upload::Pending);
            item.path = n.to_string();
            assert_eq!(ctx.push(item).is_ok(), n < 8);
        }
    }
}
