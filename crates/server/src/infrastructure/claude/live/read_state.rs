//! Reuse only a complete, previously approved native Read on the same lease.
//! No client can supply the timestamp, digest or filename for this control.
use super::{ClaudeError, Error, Path, Result, Workspace, control, json, supervisor::Owned};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, BufReader};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: String,
    modified: u64,
    witness: String,
}

fn witness(id: &str, bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update((id.len() as u64).to_be_bytes());
    hash.update(id.as_bytes());
    hash.update(bytes);
    data_encoding::HEXLOWER.encode(&hash.finalize())
}

pub(super) fn record(path: &str, id: &str, bytes: &[u8], modified: u64) -> Option<String> {
    serde_json::to_string(&Read {
        path: path.into(),
        witness: witness(id, bytes),
        modified,
    })
    .ok()
    .filter(|s| s.len() <= 8192)
}

impl Read {
    fn verify(&self, reader: &Workspace) -> Result<()> {
        if !crate::domain::workspace::valid_path(&self.path)
            || self.path.split('/').any(|part| part.starts_with('.'))
        {
            return Err(Error::Identity);
        }
        let (id, text) = reader.approval_source(&self.path)?;
        let text = text.ok_or(Error::Identity)?;
        if witness(&id, text.as_bytes()) != self.witness
            || reader.read_stamp(&self.path, &id, text.as_bytes())? != self.modified
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
}

pub(super) async fn seed(
    child: &mut Owned,
    reader: Workspace,
    root: &Path,
    raw: String,
) -> Result<()> {
    let read: Read = serde_json::from_str(&raw).map_err(ClaudeError::from)?;
    let (read, reader) = tokio::task::spawn_blocking(move || {
        read.verify(&reader)?;
        Ok::<_, Error>((read, reader))
    })
    .await??;
    let path = root.join(&read.path);
    let frame = json!({"type":"control_request","request_id":"read-state","request":{
        "subtype":"seed_read_state","path":path.to_str().ok_or(Error::Identity)?,"mtime":read.modified/1_000_000}});
    let mut wire = Zeroizing::new(serde_json::to_vec(&frame).map_err(ClaudeError::from)?);
    wire.push(b'\n');
    child
        .input
        .as_mut()
        .ok_or(Error::Identity)?
        .write_all(&wire)
        .await?;
    let mut output = BufReader::new(&mut child.output);
    let reply = control::receive(&mut output).await?;
    if !control::response(&reply, "read-state")?.is_null() || !output.buffer().is_empty() {
        return Err(Error::Identity);
    }
    tokio::task::spawn_blocking(move || read.verify(&reader)).await?
}
