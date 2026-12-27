//! One approved wake-up inside the supervised turn. The native process owns
//! the timer. Never enqueue or replay a prompt when a process goes away.
use super::super::{Phase, uuid};
use super::{Claude, Error, Event, Path, Result, ToolStage, Value, job, json};
use crate::domain::{display::usage::Usage, native::safe_label};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn preview(input: &Value, root: &Path, ordinal: u64) -> Option<String> {
    let fields = input.as_object()?;
    let seconds = input["delaySeconds"].as_u64()?;
    let prompt = input["prompt"].as_str()?;
    let reason = input["reason"].as_str()?;
    if ordinal != 1
        || !(60..=480).contains(&seconds)
        || !fields
            .keys()
            .all(|k| matches!(k.as_str(), "delaySeconds" | "prompt" | "reason" | "noop"))
        || fields.get("noop").is_some_and(|v| !v.is_boolean())
        || prompt.trim_start().starts_with(['/', '!'])
        || [prompt, reason].iter().any(|v| {
            v.trim().is_empty()
                || !safe_label(v)
                || v.len() > 2048
                || v.contains(root.to_string_lossy().as_ref())
        })
    {
        return None;
    }
    Some(format!(
        "Claude Code · ScheduleWakeup · One follow-up in this turn. Timing is approximate and may be early or late. May incur usage. The reason may be sent to native telemetry. Interrupt to cancel.\n{input}"
    ))
}

// Keep the cursor across cancelled scheduler polls. A repeated request
// never creates an approval, even if the first request was refused.
pub(super) struct Refusal {
    pub id: super::ClaudePermission,
    wire: super::Zeroizing<Vec<u8>>,
    sent: usize,
}

impl Refusal {
    pub(super) fn new(rpc: &mut Claude, id: super::ClaudePermission) -> Result<Self> {
        let wire = rpc.block_extra_wake(&id)?;
        Ok(Self { id, wire, sent: 0 })
    }
    pub(super) fn writing(&self) -> bool {
        self.sent < self.wire.len()
    }
    pub(super) async fn write(&mut self, input: &mut super::ChildStdin) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        let n = input.write(&self.wire[self.sent..]).await?;
        if n == 0 {
            return Err(Error::Identity);
        }
        self.sent += n;
        Ok(())
    }
}

#[derive(Default)]
pub(super) enum Wake {
    #[default]
    Idle,
    Scheduled(u64),
    Cron(u64),
    WaitingCron(u64, Option<Usage>),
    Waiting(u64, Option<Usage>),
    Starting(String, Option<Usage>),
    Replying(String, Option<Usage>),
    Closing(String),
    Complete,
}

fn now_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or(Error::Identity)
}

impl Wake {
    pub(super) fn management_open(&self) -> bool {
        match self {
            Self::Idle => true,
            Self::Cron(at) => now_ms().is_ok_and(|now| now < *at),
            _ => false,
        }
    }

    pub(super) fn finished(&self) -> bool {
        matches!(self, Self::Idle | Self::Complete)
    }
    pub(super) fn replying(&self) -> bool {
        matches!(self, Self::Replying(..))
    }

    pub(super) fn schedule(&mut self, input: &Value, result: &Value) -> Result<()> {
        let seconds = input["delaySeconds"]
            .as_u64()
            .filter(|n| (60..=480).contains(n))
            .ok_or(Error::Identity)?;
        let at = result["scheduledFor"].as_u64().ok_or(Error::Identity)?;
        let expected = now_ms()?.saturating_add(seconds * 1000);
        if !matches!(self, Self::Idle)
            || at < expected.saturating_sub(5000)
            || at > expected.saturating_add(60_000)
            || result
                != &json!({"scheduledFor":at,"clampedDelaySeconds":seconds,"wasClamped":false,"endsTurnWhenAlone":false})
        {
            return Err(Error::Identity);
        }
        *self = Self::Scheduled(at);
        Ok(())
    }

    pub(super) fn observe(&mut self, rpc: &mut Claude, frame: &Value) -> Result<Option<Event>> {
        if frame["type"] == "command_lifecycle" {
            let command = frame["command_uuid"]
                .as_str()
                .filter(|s| uuid(s))
                .ok_or(Error::Identity)?;
            if !rpc.completed()
                || frame["session_id"] != rpc.session
                || !frame["parent_tool_use_id"].is_null()
                || !frame["uuid"].as_str().is_some_and(uuid)
            {
                return Err(Error::Identity);
            }
            if let Self::Closing(expected) = self {
                if command != expected
                    || frame["state"] != "completed"
                    || !frame["wakeup_source"].is_null()
                    || !frame["scheduled_for"].is_null()
                {
                    return Err(Error::Identity);
                }
                *self = Self::Complete;
                return Ok(Some(Event::Tool {
                    ordinal: 67,
                    stage: ToolStage::Snapshot("Claude Code"),
                    text: "Wake-up reply received".into(),
                }));
            }
            if frame["state"] != "started" {
                return Err(Error::Identity);
            }
            let usage = match self {
                Self::Waiting(at, usage)
                    if frame["wakeup_source"] == "loop_wakeup" && frame["scheduled_for"] == *at =>
                {
                    usage
                }
                // Cron omits scheduled_for. The isolated process can have at most
                // one job. Also reject unrelated or stale lifecycle events.
                Self::WaitingCron(at, usage)
                    if frame["wakeup_source"] == "schedule_wakeup"
                        && frame["scheduled_for"].is_null()
                        && now_ms()?.abs_diff(*at) <= 60_000 =>
                {
                    usage
                }
                _ => return Err(Error::Identity),
            };
            *self = Self::Starting(command.into(), usage.take());
            return Ok(Some(Event::Tool {
                ordinal: 66,
                stage: ToolStage::Snapshot("Claude Code"),
                text: "Wake-up started · Waiting for the model reply".into(),
            }));
        }
        if let Self::Starting(command, usage) = self
            && frame["type"] == "system"
            && frame["subtype"] == "init"
            && rpc.completed()
        {
            rpc.phase = Phase::Init;
            *self = Self::Replying(std::mem::take(command), usage.take());
        }
        Ok(None)
    }

    pub(super) fn answer(&mut self, rpc: &mut Claude, frame: &Value) -> Result<()> {
        if matches!(self, Self::Idle) {
            return Ok(());
        }
        if !rpc.completed() || !frame["origin"].is_null() || frame["queued_turn_count"] != 0 {
            return Err(Error::Identity);
        }
        *self = match self {
            Self::Cron(at) if frame["result_index"] == 0 => {
                Self::WaitingCron(*at, rpc.take_usage())
            }
            Self::Scheduled(at) if frame["result_index"] == 0 => {
                Self::Waiting(*at, rpc.take_usage())
            }
            Self::Replying(command, first) if frame["result_index"] == 1 => {
                rpc.usage = first
                    .take()
                    .zip(rpc.take_usage())
                    .map(|(a, b)| job::sum(a, b));
                Self::Closing(std::mem::take(command))
            }
            _ => return Err(Error::Identity),
        };
        Ok(())
    }
}

#[test]
fn claude_wake_requires_one_explicit_bounded_plain_prompt() {
    let root = Path::new("/atlas");
    let input =
        json!({"delaySeconds":60,"reason":"Check again","prompt":"Reply once","noop":false});
    assert!(preview(&input, root, 1).unwrap().contains("Reply once"));
    assert!(preview(&input, root, 2).is_none());
    for (key, value) in [
        ("prompt", json!(" /loop do more")),
        ("delaySeconds", json!(59)),
        ("delaySeconds", json!(481)),
        ("reason", json!("/atlas/private")),
        ("stop", json!(true)),
        ("noop", json!(2)),
        ("prompt", json!("x\ny")),
    ] {
        let mut other = input.clone();
        other[key] = value;
        assert!(preview(&other, root, 1).is_none());
    }
    let mut wake = Wake::default();
    let mut receipt = json!({"scheduledFor":now_ms().unwrap()+60_000,"clampedDelaySeconds":60,"wasClamped":true,"endsTurnWhenAlone":false});
    assert!(wake.schedule(&input, &receipt).is_err());
    receipt["wasClamped"] = json!(false);
    wake.schedule(&input, &receipt).unwrap();
    assert!(wake.schedule(&input, &receipt).is_err());
    assert!(!wake.finished());
}

#[test]
fn claude_wake_does_not_complete_on_the_first_answer_or_an_unrelated_timer() {
    let id = "11111111-2222-3333-4444-555555555555";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    rpc.phase = Phase::Complete;
    let mut wake = Wake::Scheduled(5000);
    let mut reply = json!({"queued_turn_count":0,"result_index":0});
    let mut start = json!({"type":"command_lifecycle","session_id":id,"state":"started","command_uuid":id,"uuid":id,"wakeup_source":"loop_wakeup","scheduled_for":4000});
    assert!(wake.observe(&mut rpc, &start).is_err());
    wake.answer(&mut rpc, &reply).unwrap();
    assert!(!wake.finished());
    assert!(wake.observe(&mut rpc, &start).is_err());
    start["scheduled_for"] = json!(5000);
    start["session_id"] = json!("other");
    assert!(wake.observe(&mut rpc, &start).is_err());
    start["session_id"] = json!(id);
    assert!(wake.observe(&mut rpc, &start).unwrap().is_some());
    assert!(wake.observe(&mut rpc, &start).is_err());
    assert!(wake.answer(&mut rpc, &reply).is_err());
    wake.observe(
        &mut rpc,
        &json!({"type":"system","subtype":"init","session_id":id}),
    )
    .unwrap();
    rpc.phase = Phase::Complete;
    assert!(wake.answer(&mut rpc, &reply).is_err());
    reply["result_index"] = json!(1);
    wake.answer(&mut rpc, &reply).unwrap();
    assert!(!wake.finished());
    let mut done = json!({"type":"command_lifecycle","session_id":id,"command_uuid":"wrong","uuid":"22222222-3333-4444-5555-666666666666","state":"completed"});
    assert!(wake.observe(&mut rpc, &done).is_err());
    done["command_uuid"] = json!(id);
    assert!(wake.observe(&mut rpc, &done).unwrap().is_some());
    assert!(wake.finished());
    assert!(wake.observe(&mut rpc, &done).is_err());
}

#[test]
fn claude_cron_closes_management_at_the_deadline_or_wake() {
    use super::cron::{Requests, State};
    let id = "11111111-2222-3333-4444-555555555555";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    rpc.phase = Phase::Complete;
    let at = now_ms().unwrap() + 30_000;
    let mut wake = Wake::Cron(at);
    let state = State::Pending(json!({"id":"abcdef12","nextFireAt":at}));
    let blocked = |w: &Wake, name| Requests::default().blocked(w, &state, name);
    for name in ["CronList", "CronDelete"] {
        assert!(!blocked(&wake, name));
        assert!(blocked(&Wake::Cron(now_ms().unwrap()), name));
    }
    wake.answer(&mut rpc, &json!({"queued_turn_count":0,"result_index":0}))
        .unwrap();
    let start = json!({"type":"command_lifecycle","session_id":id,"state":"started","command_uuid":id,"uuid":id,"wakeup_source":"schedule_wakeup"});
    wake.observe(&mut rpc, &start).unwrap();
    assert!(blocked(&wake, "CronList"));
    wake.observe(&mut rpc, &json!({"type":"system","subtype":"init"}))
        .unwrap();
    assert!(wake.replying());
    for name in ["CronList", "CronDelete", "CronCreate"] {
        assert!(blocked(&wake, name));
    }
}
