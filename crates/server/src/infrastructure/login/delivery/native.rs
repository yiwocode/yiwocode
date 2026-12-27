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
        let Native {
            model,
            effort,
            revision,
        } = self.target;
        if probe.status != Status::Ready
            || !probe.models.iter().any(|m| {
                m.id == model
                    && m.efforts.contains(&effort)
                    && m.service_revision.unwrap_or(1) == revision
            })
        {
            return Err(Error::Conflict);
        }
        let (live, id) = if self.claude {
            let id = claude::binding().map_err(native_error)?;
            let live = claude::Live::open(
                self.path,
                &id,
                claude::Purpose::Transfer,
                Default::default(),
                &model,
                "default",
                None,
            )
            .await
            .map_err(native_error)?;
            (Live::Claude(Box::new(live)), id)
        } else {
            let live = rpi::Live::open(
                &self.path,
                &self.sessions,
                &model,
                &effort,
                revision,
                None,
                None,
            )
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
            let mut answer = Answer::default();
            loop {
                // Claude yields after a bounded batch of private frames. Resume the same read, never repeat the write.
                let Ok(event) = timeout(Duration::from_millis(100), self.live.next()).await else {
                    continue;
                };
                match answer.accept(event.map_err(native_error)?) {
                    Progress::Completed => {
                        self.binding.answer = answer.hash.finalize().into();
                        return Ok(Outcome::Native(capture, self.binding));
                    }
                    Progress::Uncertain => return Ok(Outcome::Uncertain),
                    Progress::Reading => {}
                }
            }
        })
        .await
        .map_err(native_error)?
    }
}

#[derive(Default)]
struct Answer {
    started: bool,
    hash: Sha256,
}

#[derive(Debug, PartialEq)]
enum Progress {
    Reading,
    Completed,
    Uncertain,
}

impl Answer {
    fn accept(&mut self, event: Event) -> Progress {
        match event {
            Event::Started(_) if !self.started => self.started = true,
            // A handoff has no display stream. Only answer text contributes to the receipt.
            Event::Thinking(_) if self.started => {}
            Event::Text(text) if self.started => self.hash.update(text.as_bytes()),
            Event::Completed(_) if self.started => return Progress::Completed,
            _ => return Progress::Uncertain,
        }
        Progress::Reading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::display::thinking::Signal;

    #[test]
    fn transfer_only_hashes_answer_text() {
        let mut answer = Answer::default();
        for event in [
            Event::Started("turn".into()),
            Event::Thinking(Signal::Start),
            Event::Thinking(Signal::End),
            Event::Text("one".into()),
            Event::Thinking(Signal::Delta("private".into())),
            Event::Thinking(Signal::Transition),
            Event::Text("two".into()),
        ] {
            assert_eq!(answer.accept(event), Progress::Reading);
        }
        assert_eq!(answer.accept(Event::Completed(None)), Progress::Completed);
        assert_eq!(answer.hash.finalize(), Sha256::digest(b"onetwo"));
        for event in [
            Event::ChildRequest,
            Event::UnsupportedQuestion,
            Event::Failed,
            Event::Started("other".into()),
        ] {
            let mut attempt = Answer::default();
            attempt.accept(Event::Started("turn".into()));
            assert_eq!(attempt.accept(event), Progress::Uncertain);
        }
        assert_eq!(
            Answer::default().accept(Event::Completed(None)),
            Progress::Uncertain
        );
    }
}
