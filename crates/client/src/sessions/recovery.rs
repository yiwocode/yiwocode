//! Project contiguous pages using the shared protocol validator. A refresh
//! replaces the view in full. Never merge epochs or keep a revoked projection.

use super::{Error, Value, Wire, json, key};
use crate::{display::View, prompt::Prompts};
use yiwocode_protocol::{
    VERSION,
    events::{Replay, ReplayError, Stream, snapshot::Item},
};
use zeroize::Zeroizing;

fn message(item: &Item) -> Value {
    let mut value = json!({"itemId":item.item_id,"turnId":item.turn_id,"role":item.role,"kind":item.kind,"text":item.text});
    if let Some(origin) = &item.attribution {
        if let Some(actor) = &origin.actor {
            value["attribution"]["actor"] =
                json!({"actorId":actor.actor_id,"clientKind":actor.client_kind});
        }
        if let Some(execution) = &origin.execution {
            value["attribution"]["execution"] = json!({"provider":execution.provider,"bindingId":execution.binding_id,
                "profileId":execution.profile_id,"profileRevision":execution.profile_revision});
        }
    }
    value
}

fn output(replay: Replay) -> Value {
    let state = replay.snapshot();
    let items: Vec<_> = state
        .recent_items
        .iter()
        .chain(&state.open_items)
        .map(message)
        .collect();
    let active = state
        .active_turn
        .as_ref()
        .map(|t| json!({"turnId":t.turn_id,"state":t.state}));
    json!({"serverId":state.server_id,"epoch":state.epoch,"sessionId":state.session_id,
        "shared":state.shared,"state":state.state,"readOnly":state.shared||state.state.as_str()=="archived"||state.binding.profile_id.as_str()=="rpi-history",
        "revision":state.revision,"throughSeq":state.through_seq,"activeTurn":active,"items":items})
}

impl Wire {
    pub(crate) async fn snapshot(&self, token: &str, session: &str) -> Result<Replay, Error> {
        self.read_snapshot(token, session, false)
            .await
            .map(|(replay, _)| replay)
    }

    pub(crate) async fn live_snapshot(
        &self,
        token: &str,
        session: &str,
    ) -> Result<(Replay, Option<View>), Error> {
        self.read_snapshot(token, session, true).await
    }

    async fn read_snapshot(
        &self,
        token: &str,
        session: &str,
        display: bool,
    ) -> Result<(Replay, Option<View>), Error> {
        let info = self.request("server", None, Some(token), 200).await?;
        let info: Value = serde_json::from_slice(&info)?;
        let epoch = info["epoch"]
            .as_str()
            .filter(|s| key(s))
            .ok_or(Error::Protocol)?;
        if info["serverId"] != self.server {
            return Err(Error::Conflict);
        }
        let stream = Stream {
            server_id: &self.server,
            session_id: session,
            epoch,
        };
        let path = format!("sessions/{session}/snapshot");
        let bytes = if display {
            self.display_snapshot(&path, token).await?
        } else {
            self.request(&path, None, Some(token), 200).await?
        };
        let replay = Replay::from_snapshot(VERSION, stream, &bytes, 4 * 1024 * 1024)?;
        let view = if display {
            View::snapshot(&bytes, replay.snapshot())
        } else {
            None
        };
        Ok((replay, view))
    }

    // Fetch the final timeline and the projection together. An events page
    // cannot attest to current visibility, even at an unchanged cursor.
    async fn attached(&self, token: &str, previous: &Replay) -> Result<Value, Error> {
        let before = previous.snapshot();
        let (fresh, view) = self
            .live_snapshot(token, before.session_id.as_str())
            .await?;
        let after = fresh.snapshot();
        if after.epoch != before.epoch
            || after.through_seq < before.through_seq
            || after.revision < before.revision
        {
            return Err(ReplayError::StreamChanged.into());
        }
        let mut result = output(fresh);
        if let Some(view) = view {
            result["display"] = serde_json::to_value(view)?;
        }
        Ok(result)
    }

    async fn next_page(&self, token: &str, replay: &Replay) -> Result<Zeroizing<Vec<u8>>, Error> {
        let state = replay.snapshot();
        let path = format!(
            "sessions/{}/events?epoch={}&afterSeq={}&limit=100",
            state.session_id.as_str(),
            state.epoch.as_str(),
            state.through_seq
        );
        self.request(&path, None, Some(token), 200).await
    }

    pub(crate) async fn attach(
        &self,
        token: &str,
        session: &str,
        prompts: &mut Prompts,
    ) -> Result<Value, Error> {
        let mut replay = self.snapshot(token, session).await?;
        let mut previous = None;
        let mut retried = false;
        let mut refreshed = false;
        for _ in 0..32 {
            prompts.check().await?;
            let cursor = replay.snapshot().through_seq;
            let page = self.next_page(token, &replay).await;
            let result = match page {
                // A repeated response to the previous request is not evidence
                // of progress. Discard it once, then read the same cursor.
                Ok(raw) if previous.as_ref() == Some(&raw) => {
                    previous = None;
                    continue;
                }
                Ok(raw) => {
                    let applied = replay.apply_page(VERSION, cursor, 100, &raw);
                    previous = Some(raw);
                    applied
                }
                Err(Error::CursorExpired) => Err(ReplayError::SnapshotRequired),
                Err(Error::Transport(_) | Error::Timeout(_) | Error::Io(_)) if !retried => {
                    retried = true;
                    continue;
                }
                Err(e) => return Err(e),
            };
            match result {
                Ok(()) if replay.snapshot().through_seq == replay.high_seq() => {
                    return self.attached(token, &replay).await;
                }
                Ok(()) if replay.snapshot().through_seq > cursor => continue,
                Err(ReplayError::Version) => return Err(ReplayError::Version.into()),
                // A continuously advancing turn may require several snapshots
                // for lifecycle events outside the message projection.
                Err(ReplayError::SnapshotRequired) if refreshed => {
                    prompts.check().await?;
                    let fresh = self.snapshot(token, session).await?;
                    if fresh.snapshot().epoch != replay.snapshot().epoch
                        || fresh.snapshot().through_seq <= cursor
                    {
                        return Err(ReplayError::Gap.into());
                    }
                    return self.attached(token, &fresh).await;
                }
                _ if !refreshed => {
                    prompts.check().await?;
                    let fresh = self.snapshot(token, session).await?;
                    if fresh.snapshot().epoch == replay.snapshot().epoch
                        && fresh.snapshot().through_seq < cursor
                    {
                        return Err(ReplayError::StreamChanged.into());
                    }
                    previous = None;
                    replay = fresh;
                    refreshed = true;
                }
                Err(e) => return Err(e.into()),
                _ => return Err(ReplayError::Gap.into()),
            }
        }
        Err(ReplayError::Gap.into())
    }
}
