//! Prepare an empty native context outside the service lock. A transfer never
//! resumes a previous context, forwards an approval or invokes a tool.
use super::super::{Store, coding::native_error, locations, settings};
use crate::{
    MockLimits,
    application::login::{
        Failure,
        delivery::{Binding, Capture, Outcome},
        handoff::{Native, Query},
        projects::{Error, ProjectResult},
    },
    domain::{authorization::SessionId, native::Status},
    infrastructure::{
        claude::live as claude,
        coding::{Event, Live},
        rpi::live as rpi,
    },
};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::time::timeout;

pub(crate) struct Launch {
    path: PathBuf,
    directory: SessionId,
    sessions: PathBuf,
    claude: bool,
    target: Native,
    slot: Arc<()>,
}

pub(crate) struct Receiver {
    live: Live,
    binding: Binding,
    _slot: Arc<()>,
}

pub(super) async fn plan(
    store: &mut Store,
    q: &Query,
    limits: MockLimits,
) -> ProjectResult<Launch> {
    let target = q.native.clone().ok_or(Error::Invalid)?;
    let parent = store.2.as_ref().ok_or(Error::Forbidden)?;
    let id = q.inputs.session;
    let (workspace, random): (String, String) = sqlx::query_as(
        "SELECT workspace_id,lower(hex(randomblob(16))) FROM sessions WHERE session_id=?",
    )
    .bind(id.encode())
    .fetch_one(&mut store.0)
    .await?;
    let location = locations::resolve(&mut store.0, parent, &workspace).await?;
    location.verify_checkout().map_err(Error::Worktree)?;
    let path = parent
        .coding_path(&location.root, &location.identity)
        .map_err(Error::Worktree)?;
    let directory = SessionId::decode(&random).ok_or(Failure::InvalidState)?;
    let sessions = parent.rpi_sessions(directory);
    store.4.transfers.retain(|(_, s)| s.strong_count() != 0);
    if store.4.transfers.iter().any(|(other, _)| *other == id)
        || store.4.slots_full(&mut store.0, limits, true, true).await?
    {
        return Err(Error::Busy);
    }
    let budget = limits
        .resolve(&settings::current(&mut store.0).await?)
        .residents();
    let slot = store.4.reserve_acp(budget)?;
    store.4.transfers.push((id, Arc::downgrade(&slot)));
    Ok(Launch {
        path,
        directory,
        sessions,
        claude: q.target == "claude",
        target,
        slot,
    })
}

impl Launch {
    pub(super) async fn open(self) -> ProjectResult<Receiver> {
        let probe = if self.claude {
            claude::probe().await
        } else {
            rpi::probe().await
        };
        let Native { model, effort } = self.target;
        if probe.status != Status::Ready
            || !probe
                .models
                .iter()
                .any(|m| m.id == model && m.efforts.contains(&effort))
        {
            return Err(Error::Conflict);
        }
        let (live, id) = if self.claude {
            let id = claude::binding().map_err(native_error)?;
            let live = claude::Live::open(self.path, &id, false, &model)
                .await
                .map_err(native_error)?;
            (Live::Claude(Box::new(live)), id)
        } else {
            let live = rpi::Live::open(&self.path, &self.sessions, &model, &effort, None, None)
                .await
                .map_err(native_error)?;
            let id = live.native_id().to_owned();
            (Live::Rpi(Box::new(live)), id)
        };
        Ok(Receiver {
            live,
            binding: Binding {
                id,
                directory: self.directory.encode(),
                effort,
                answer: [0; 32],
            },
            _slot: self.slot,
        })
    }
}
impl Receiver {
    pub(super) async fn write(&mut self, text: &str, attempt: &str) -> ProjectResult<()> {
        match &mut self.live {
            Live::Rpi(live) => live.start(text, attempt).await.map_err(native_error),
            Live::Claude(live) => live.start(text, attempt).await.map_err(native_error),
            _ => Err(Error::Unsupported),
        }
    }
    pub(super) async fn observe(mut self, capture: Capture) -> ProjectResult<Outcome> {
        timeout(Duration::from_secs(90), async {
            let mut hash = Sha256::new();
            let mut started = false;
            loop {
                // Claude yields after a bounded batch of private frames. Resume the same read, never repeat the write.
                let Ok(event) = timeout(Duration::from_millis(100), self.live.next()).await else {
                    continue;
                };
                match event.map_err(native_error)? {
                    Event::Started(_) if !started => started = true,
                    Event::Text(text) if started => hash.update(text.as_bytes()),
                    Event::Completed(_) if started => {
                        self.binding.answer = hash.finalize().into();
                        return Ok(Outcome::Native(capture, self.binding));
                    }
                    _ => return Ok(Outcome::Uncertain),
                }
            }
        })
        .await
        .map_err(native_error)?
    }
}
