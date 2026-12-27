//! The caller receives bytes only after reauthorization. No client-supplied
//! path or model can reach the SDK, including on cancellation or retry.
use super::{Error, Frame, Result, SealedBranch, data, process::Pipe};
use serde_json::json;
use std::{fs, io, path::PathBuf, time::Duration};
use tokio::time::timeout;
use yiwocode_protocol::native::export::{Format, MAX_BYTES};
use zeroize::Zeroizing;

struct Scratch(PathBuf);

impl Scratch {
    fn create(source: &SealedBranch) -> Result<Self> {
        let parent = source.directory.parent().ok_or(Error::Protocol)?;
        data::verify_owner(parent)?;
        data::verify_owner(&source.directory)?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(io::Error::other)?;
        let root = parent.join(format!("export-{}", data_encoding::HEXLOWER.encode(&nonce)));
        data::create_directory(&root)?;
        let scratch = Self(root);
        data::verify_owner(&scratch.0)?;
        Ok(scratch)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for name in ["conversation.jsonl", "conversation.html"] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

pub(crate) async fn export(source: SealedBranch, format: Format) -> Result<Zeroizing<Vec<u8>>> {
    let scratch = Scratch::create(&source)?;
    timeout(Duration::from_secs(8), async {
        let mut pipe = Pipe::launch(None).await?;
        pipe.send(json!({
            "id":source.id, "history":source.history, "directory":source.directory,
            "service":source.service,"cwd":source.cwd, "model":source.model, "effort":source.effort,
            "exportFormat":format,"output":scratch.0
        }))
        .await?;
        let Frame::Exported {
            history,
            format: rendered,
        } = pipe.read().await?
        else {
            return Err(Error::Protocol);
        };
        pipe.finish().await?;
        if history != source.history || rendered != format {
            return Err(Error::Protocol);
        }
        let path = scratch
            .0
            .join(format!("conversation.{}", format.extension()));
        let meta = tokio::fs::symlink_metadata(&path).await?;
        if data::redirected(&meta) || !meta.is_file() || meta.len() == 0 {
            return Err(Error::Protocol);
        }
        if meta.len() > MAX_BYTES as u64 {
            return Err(Error::ExportSize);
        }
        let bytes = Zeroizing::new(tokio::fs::read(path).await?);
        if bytes.len() as u64 != meta.len() || std::str::from_utf8(&bytes).is_err() {
            return Err(Error::Protocol);
        }
        Ok(bytes)
    })
    .await?
}
