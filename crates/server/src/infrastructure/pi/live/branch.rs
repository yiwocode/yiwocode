//! Prepare the process before the writer lock. Only a durable opening
//! authorizes one copy into a newly allocated private destination.
use super::{Error, Frame, Result, SealedBranch, data, process::Pipe, valid_id};
use serde_json::json;
use std::{path::Path, time::Duration};
use tokio::time::timeout;

pub(crate) struct Branch {
    pipe: Pipe,
    pub digest: Option<String>,
}

impl Branch {
    pub(crate) async fn prepare() -> Result<Self> {
        Ok(Self {
            pipe: Pipe::launch(None).await?,
            digest: None,
        })
    }

    pub(crate) async fn send(
        &mut self,
        source: &SealedBranch,
        position: Option<u32>,
        destination: &Path,
    ) -> Result<()> {
        let parent = destination.parent().ok_or(Error::Protocol)?;
        if source.directory.parent() != Some(parent) {
            return Err(Error::Protocol);
        }
        data::verify_owner(parent)?;
        data::verify_owner(&source.directory)?;
        data::create_directory(destination)?;
        data::verify_owner(destination)?;
        self.pipe
            .send(json!({
                "directory":source.directory, "history":source.history, "id":source.id,
                "service":source.service,"cwd":source.cwd, "model":source.model, "effort":source.effort,
                "destination":destination, "position":position
            }))
            .await
    }

    pub(crate) async fn observe(&mut self, previous: &str) -> Result<String> {
        timeout(Duration::from_secs(6), async {
            let Frame::Branched { id, hash } = self.pipe.read().await? else {
                return Err(Error::Protocol);
            };
            if !valid_id(&id)
                || id == previous
                || hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            {
                return Err(Error::Protocol);
            }
            self.pipe.finish().await?;
            self.digest = Some(hash);
            Ok(id)
        })
        .await?
    }
}
