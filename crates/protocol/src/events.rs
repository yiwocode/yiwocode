//! V1 recovery projection for an already authorized session. Drop the entire
//! view on account or permission changes. No subscription or persistence here.

pub mod snapshot;

use crate::{Id, Text, Timestamp, VERSION, json::Checked};
use serde::Deserialize;
use serde_json::Value;
use snapshot::{Attribution, Item, Snapshot};

/// Trusted subscription context. Keep each viewer's state separate.
#[derive(Clone, Copy)]
pub struct Stream<'a> {
    /// Expected server identity.
    pub server_id: &'a str,
    /// Expected restore generation.
    pub epoch: &'a str,
    /// Authorized session.
    pub session_id: &'a str,
}

/// Fixed recovery decisions without untrusted payloads or parser details.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReplayError {
    /// Malformed data or inconsistent page boundaries.
    #[error("Invalid recovery data")]
    Invalid,
    /// Negotiate a supported protocol version.
    #[error("Unsupported protocol version")]
    Version,
    /// Do not combine data from different streams or restore generations.
    #[error("Recovery stream changed")]
    StreamChanged,
    /// Fetch the missing prefix from the last applied position.
    #[error("Missing event sequence")]
    Gap,
    /// Refresh the authorized snapshot before resuming.
    #[error("Snapshot required")]
    SnapshotRequired,
}

/// Result of accepting one event.
#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    /// Projection and contiguous cursor advanced together.
    Applied,
    /// An already applied sequence was ignored.
    Duplicate,
}

fn check(valid: bool) -> Result<(), ReplayError> {
    valid.then_some(()).ok_or(ReplayError::Invalid)
}

fn parse(version: u64, bytes: &[u8]) -> Result<Value, ReplayError> {
    if version != VERSION {
        return Err(ReplayError::Version);
    }
    let Checked(value): Checked =
        serde_json::from_slice(bytes).map_err(|_| ReplayError::Invalid)?;
    check(value.is_object())?;
    Ok(value)
}

fn no_identity(value: &Value) -> Result<(), ReplayError> {
    let fields = value.as_object().ok_or(ReplayError::Invalid)?;
    check(!fields.keys().any(|key| {
        matches!(
            key.as_str(),
            "actor"
                | "actorId"
                | "userId"
                | "clientKind"
                | "deviceId"
                | "deviceName"
                | "loginId"
                | "accessToken"
                | "refreshToken"
                | "nativeKey"
                | "nativeSessionId"
                | "execution"
                | "provider"
                | "profileId"
                | "profileRevision"
        )
    }))
}

/// Read historical attribution for a display-only activity event.
/// The caller must validate the stream, event type and sequence separately.
/// Missing groups stay absent and cannot grant authority.
pub fn activity_attribution(event: &Value) -> Result<Option<Attribution>, ReplayError> {
    origin(event)?;
    let payload = &event["payload"];
    no_identity(payload)?;
    check(payload.get("attribution").is_none())?;
    event
        .get("attribution")
        .map(|value| serde_json::from_value(value.clone()).map_err(|_| ReplayError::Invalid))
        .transpose()
}

fn origin(value: &Value) -> Result<(), ReplayError> {
    no_identity(value)?;
    check(value.get("bindingId").is_none())?;
    if let Some(source) = value.get("attribution") {
        check(
            source.is_object()
                && (source.get("actor").is_some() || source.get("execution").is_some()),
        )?;
        if let Some(actor) = source.get("actor") {
            check(matches!(actor["clientKind"].as_str(), Some("web" | "cli")))?;
        }
        if let Some(exec) = source.get("execution") {
            check(exec.is_object())?;
            if let Some(model) = exec.get("turnModel") {
                check(
                    matches!(exec["provider"].as_str(), Some("codex"))
                        && model.as_str().is_some_and(crate::native::model_id)
                        || matches!(exec["provider"].as_str(), Some("pi" | "rpi"))
                            && model
                                .as_str()
                                .and_then(crate::native::provider_model)
                                .is_some(),
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    session_id: Id,
    seq: u64,
    #[serde(rename = "timestamp")]
    _timestamp: Timestamp,
    #[serde(
        default,
        rename = "requestId",
        deserialize_with = "crate::value::present"
    )]
    _request_id: Option<Id>,
    #[serde(default, deserialize_with = "crate::value::present")]
    attribution: Option<Attribution>,
    #[serde(flatten)]
    change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
enum Change {
    #[serde(rename = "message.started")]
    Start {
        turn_id: Id,
        item_id: Id,
        payload: Start,
    },
    #[serde(rename = "message.delta")]
    Delta {
        turn_id: Id,
        item_id: Id,
        payload: Delta,
    },
    #[serde(rename = "message.completed")]
    Complete { turn_id: Id, item_id: Id },
    #[serde(rename = "turn.completed")]
    Finish { turn_id: Id, payload: Finish },
    #[serde(rename = "event.redacted")]
    Redacted,
}

#[derive(Deserialize)]
struct Start {
    role: Text,
}
#[derive(Deserialize)]
struct Delta {
    text: Text,
}
#[derive(Deserialize)]
struct Finish {
    revision: u64,
}

impl Frame {
    fn decode(value: Value, session: &Id) -> Result<Self, ReplayError> {
        let version = value["version"].as_u64().ok_or(ReplayError::Invalid)?;
        if version != VERSION {
            return Err(ReplayError::Version);
        }
        origin(&value)?;
        let payload = &value["payload"];
        no_identity(payload)?;
        check(value["kind"] == "event" && payload.get("attribution").is_none())?;
        match value["type"].as_str().ok_or(ReplayError::Invalid)? {
            "event.redacted" => check(
                value.as_object().is_some_and(|v| v.len() == 7)
                    && payload.as_object().is_some_and(|v| v.is_empty()),
            )?,
            "message.completed" => check(payload.get("exitCode").is_none_or(Value::is_i64))?,
            "turn.completed" => check(value.get("itemId").is_none_or(|id| {
                id.as_str()
                    .is_some_and(|v| !v.is_empty() && v.chars().count() <= 128)
            }))?,
            "message.started" | "message.delta" => (),
            _ => return Err(ReplayError::SnapshotRequired),
        }
        let frame: Self = serde_json::from_value(value).map_err(|_| ReplayError::Invalid)?;
        check(frame.seq > 0)?;
        if &frame.session_id != session {
            return Err(ReplayError::StreamChanged);
        }
        Ok(frame)
    }
}

/// Per-viewer, per-stream state. The high-water mark is never a resume cursor.
pub struct Replay {
    snapshot: Snapshot,
    high_seq: u64,
    remaining: usize,
}

impl Replay {
    /// Validate a byte-limited snapshot against trusted stream identity. Supply
    /// a cumulative byte budget for new message data and frame overhead until
    /// the next snapshot. Bound each input independently before calling.
    pub fn from_snapshot(
        version: u64,
        stream: Stream<'_>,
        body: &[u8],
        replay_budget: usize,
    ) -> Result<Self, ReplayError> {
        let snapshot = Snapshot::parse(parse(version, body)?)?;
        if snapshot.session_id.as_str() != stream.session_id
            || snapshot.server_id.as_str() != stream.server_id
            || snapshot.epoch.as_str() != stream.epoch
        {
            return Err(ReplayError::StreamChanged);
        }
        Ok(Self {
            high_seq: snapshot.through_seq,
            snapshot,
            remaining: replay_budget,
        })
    }

    /// Current contiguous projection. Resume only at its through_seq.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Highest validated sequence or page watermark seen in this stream.
    pub fn high_seq(&self) -> u64 {
        self.high_seq
    }

    /// Apply one bounded frame from the original authenticated connection.
    /// A gap may raise high_seq but cannot advance the projection.
    pub fn apply(&mut self, version: u64, bytes: &[u8]) -> Result<Progress, ReplayError> {
        let frame = Frame::decode(parse(version, bytes)?, &self.snapshot.session_id)?;
        self.accept(frame, bytes.len())
    }

    /// Validate a bounded HTTP page against its exclusive request cursor and
    /// requested limit. Commit each valid event together with its cursor. If
    /// projection fails, resume from the last applied event or refresh the view.
    pub fn apply_page(
        &mut self,
        version: u64,
        after: u64,
        limit: usize,
        bytes: &[u8],
    ) -> Result<(), ReplayError> {
        let mut page = parse(version, bytes)?;
        let state = &self.snapshot;
        if page["serverId"] != state.server_id.as_str()
            || page["epoch"] != state.epoch.as_str()
            || page["sessionId"] != state.session_id.as_str()
        {
            return Err(ReplayError::StreamChanged);
        }
        let high = page["highSeq"].as_u64().ok_or(ReplayError::Invalid)?;
        let through = page["throughSeq"].as_u64().ok_or(ReplayError::Invalid)?;
        let Value::Array(items) = page["items"].take() else {
            return Err(ReplayError::Invalid);
        };
        check(
            limit > 0
                && items.len() <= limit
                && after <= through
                && through <= high
                && through - after == items.len() as u64
                && (!items.is_empty() || through == high),
        )?;
        let mut frames = Vec::with_capacity(items.len());
        for (index, value) in items.into_iter().enumerate() {
            let frame = Frame::decode(value, &state.session_id)?;
            check(frame.seq == after + index as u64 + 1)?;
            frames.push(frame);
        }
        self.high_seq = self.high_seq.max(high);
        if after > state.through_seq {
            return Err(ReplayError::Gap);
        }
        // Charge the page once only if it contains a new event.
        let mut cost = bytes.len();
        for frame in frames {
            if self.accept(frame, cost)? == Progress::Applied {
                cost = 0;
            }
        }
        Ok(())
    }

    fn accept(&mut self, frame: Frame, cost: usize) -> Result<Progress, ReplayError> {
        let state = &mut self.snapshot;
        if frame.seq <= state.through_seq {
            return Ok(Progress::Duplicate);
        }
        self.high_seq = self.high_seq.max(frame.seq);
        if frame.seq != state.through_seq + 1 {
            return Err(ReplayError::Gap);
        }
        let remaining = self
            .remaining
            .checked_sub(cost)
            .ok_or(ReplayError::SnapshotRequired)?;
        state.project(frame.change, frame.attribution)?;
        state.through_seq = frame.seq;
        self.remaining = remaining;
        Ok(Progress::Applied)
    }
}

impl Snapshot {
    fn project(&mut self, change: Change, source: Option<Attribution>) -> Result<(), ReplayError> {
        use ReplayError::SnapshotRequired;
        match change {
            Change::Redacted => (),
            Change::Start {
                turn_id,
                item_id,
                payload,
            } => {
                if self
                    .active_turn
                    .as_ref()
                    .is_none_or(|turn| turn.turn_id != turn_id)
                    || self
                        .open_items
                        .iter()
                        .chain(&self.recent_items)
                        .any(|item| item.item_id == item_id)
                {
                    return Err(SnapshotRequired);
                }
                self.open_items.push(Item {
                    turn_id,
                    item_id,
                    kind: Text::try_from("message".to_owned()).map_err(|_| ReplayError::Invalid)?,
                    role: Some(payload.role),
                    text: String::new(),
                    attribution: source,
                });
            }
            Change::Delta {
                turn_id,
                item_id,
                payload,
            } => {
                let index = self.message(&turn_id, &item_id, &source)?;
                self.open_items[index].text.push_str(payload.text.as_str());
            }
            Change::Complete { turn_id, item_id } => {
                let index = self.message(&turn_id, &item_id, &source)?;
                self.recent_items.push(self.open_items.remove(index));
            }
            Change::Finish { turn_id, payload } => {
                if self
                    .active_turn
                    .as_ref()
                    .is_none_or(|turn| turn.turn_id != turn_id || turn.attribution != source)
                    || self.open_items.iter().any(|item| item.turn_id == turn_id)
                    || payload.revision < self.revision
                {
                    return Err(SnapshotRequired);
                }
                self.revision = payload.revision;
                self.active_turn = None;
            }
        }
        Ok(())
    }

    fn message(
        &self,
        turn: &Id,
        id: &Id,
        source: &Option<Attribution>,
    ) -> Result<usize, ReplayError> {
        self.open_items
            .iter()
            .position(|item| {
                &item.turn_id == turn
                    && &item.item_id == id
                    && item.kind.as_str() == "message"
                    && &item.attribution == source
            })
            .ok_or(ReplayError::SnapshotRequired)
    }
}
