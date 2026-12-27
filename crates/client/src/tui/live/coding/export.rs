//! Only a local, exclusive destination can receive a reauthorized export.
use super::{Error, Room, Wire, command_id, tr};
use serde::Deserialize;
use std::{fs::OpenOptions, io::Write, path::Path};
use yiwocode_protocol::native::export::{Format, MAX_BYTES, Request};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply<'a> {
    session_id: &'a str,
    binding_id: &'a str,
    revision: i64,
    format: Format,
    content: &'a str,
}

fn decode(raw: &[u8], sid: &str, selected: &Request) -> Result<Zeroizing<Vec<u8>>, Error> {
    let reply: Reply<'_> = serde_json::from_slice(raw)?;
    if reply.session_id != sid
        || reply.binding_id != selected.binding_id
        || reply.revision != selected.expected_revision
        || reply.format != selected.format
        || reply.content.is_empty()
        || reply.content.len() > data_encoding::BASE64.encode_len(MAX_BYTES)
    {
        return Err(Error::Protocol);
    }
    let bytes = Zeroizing::new(
        data_encoding::BASE64
            .decode(reply.content.as_bytes())
            .map_err(|_| Error::Protocol)?,
    );
    if bytes.len() > MAX_BYTES || std::str::from_utf8(&bytes).is_err() {
        return Err(Error::Protocol);
    }
    Ok(bytes)
}

fn save(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    let result = file.write_all(data).and_then(|_| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

impl Room {
    pub(super) async fn export_branch(
        &mut self,
        wire: &Wire,
        token: &str,
        format: Format,
    ) -> Result<(), Error> {
        let request = Request {
            binding_id: self.snapshot().binding.binding_id.as_str().into(),
            expected_revision: self
                .snapshot()
                .revision
                .try_into()
                .map_err(|_| Error::Protocol)?,
            format,
        };
        let path = format!("sessions/{}/export", self.id());
        let raw = match wire
            .request(
                &path,
                Some(serde_json::to_string(&request)?),
                Some(token),
                200,
            )
            .await
        {
            Ok(bytes) => bytes,
            Err(Error::Status(413)) => {
                self.notice = tr(
                    "Branch exceeds the 3 MiB download limit.",
                    "分支超过约 3 MiB 的下载限制。",
                )
                .into();
                return Ok(());
            }
            Err(Error::Denied | Error::Status(404)) => return Err(Error::Denied),
            Err(_) => {
                self.notice = tr(
                    "Export failed. Check access and refresh /status before retrying.",
                    "导出失败。请核对权限并刷新 /status 后重试。",
                )
                .into();
                return Ok(());
            }
        };
        let data = decode(&raw, self.id(), &request)?;
        let name = format!("yiwo-{}.{}", &command_id()?[..12], format.extension());
        self.notice = if save(Path::new(&name), &data).is_ok() {
            self.draft.clear();
            self.position.caret = None;
            ui_format!("Saved ./{name}", "已保存 ./{name}")
        } else {
            ui_format!(
                "Could not save ./{name}. Check folder permissions and free space.",
                "无法保存 ./{name}。请检查目录权限和可用空间。"
            )
        };
        Ok(())
    }
}

#[test]
fn only_the_selected_revision_and_format_can_be_saved() {
    let body =
        br#"{"bindingId":"b","sessionId":"s","revision":5,"format":"html","content":"eA=="}"#;
    let mut request = Request {
        binding_id: "b".into(),
        expected_revision: 5,
        format: Format::Html,
    };
    assert_eq!(decode(body, "s", &request).unwrap().as_slice(), b"x");
    assert!(decode(body, "other", &request).is_err());
    request.format = Format::Jsonl;
    assert!(decode(body, "s", &request).is_err());
    request.format = Format::Html;
    request.expected_revision = 6;
    assert!(decode(body, "s", &request).is_err());
}
