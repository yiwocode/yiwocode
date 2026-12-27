//! CronList can read project schedules even in restricted mode. Give each
//! timer a fresh private directory and native session with persistence off.
use super::{
    Error, Options, Path, PathBuf, Purpose, Result, Value, Workspace, json, process, wake::Wake,
};
use crate::domain::native::safe_label;
use time::OffsetDateTime;

pub(super) fn scope(
    reader: &Workspace,
    purpose: Purpose,
    options: &Options,
) -> Result<(PathBuf, String)> {
    if purpose != (Purpose::Conversation { resume: true })
        || options.fork.is_some()
        || options.restore.is_some()
        || options.prior_read.is_some()
    {
        return Err(Error::Identity);
    }
    let fresh = process::binding()?;
    let path = reader.parent.timer_directory(process::session(&fresh)?);
    Ok((path, fresh))
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Empty,
    Pending(Value),
    Cancelled,
}

// A denial must survive changes to argument spelling. A list is worth
// asking about again only after a verified state transition.
#[derive(Default)]
pub(super) struct Requests {
    create: bool,
    delete: bool,
    listed: Option<std::mem::Discriminant<State>>,
}

impl Requests {
    pub(super) fn blocked(&mut self, wake: &Wake, state: &State, name: &str) -> bool {
        matches!(name, "CronCreate" | "CronList" | "CronDelete")
            && (!wake.management_open() || self.repeated(state, name))
    }
    pub(super) fn repeated(&mut self, state: &State, name: &str) -> bool {
        match name {
            "CronCreate" => std::mem::replace(&mut self.create, true),
            "CronDelete" => std::mem::replace(&mut self.delete, true),
            "CronList" => {
                let key = std::mem::discriminant(state);
                self.listed.replace(key) == Some(key)
            }
            _ => false,
        }
    }
}

#[test]
fn claude_timer_refusal_survives_rephrasing_and_list_requires_a_change() {
    let mut requests = Requests::default();
    for name in ["CronCreate", "CronList"] {
        assert!(!requests.repeated(&State::Empty, name));
        assert!(requests.repeated(&State::Empty, name));
    }
    let pending = State::Pending(json!({"id":"abcdef12"}));
    for name in ["CronList", "CronDelete"] {
        assert!(!requests.repeated(&pending, name));
        assert!(requests.repeated(&pending, name));
    }
    assert!(requests.repeated(&State::Cancelled, "CronCreate"));
    assert!(!requests.repeated(&State::Cancelled, "CronList"));
    assert!(requests.repeated(&State::Cancelled, "CronList"));
}

// Match a specific UTC hour and minute. An optional day and month must
// both match. The native non-recurring flag is mandatory in either form.
fn target(pattern: &str, now: OffsetDateTime) -> Option<u64> {
    let parts: Vec<_> = pattern.split(' ').collect();
    if parts.len() != 5 || parts[4] != "*" {
        return None;
    }
    let dated = parts[2..4] != ["*", "*"];
    let mut fields = [0u8; 4];
    for (field, part) in fields.iter_mut().zip(parts).take(if dated { 4 } else { 2 }) {
        if part.len() > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *field = part.parse().ok()?;
    }
    let minute = now.replace_second(0).ok()?.replace_nanosecond(0).ok()?;
    (1..=8).find_map(|n| {
        let date = minute + time::Duration::minutes(n);
        (fields[..2] == [date.minute(), date.hour()]
            && (!dated || fields[2..] == [date.day(), date.month() as u8]))
        .then(|| date.unix_timestamp() as u64 * 1000)
    })
}

impl State {
    pub(super) fn preview(&self, name: &str, input: &Value, root: &Path) -> Option<String> {
        let fields = input.as_object()?;
        let scope = match name {
            "CronCreate"
                if matches!(self, Self::Empty)
                    && fields.len() == 4
                    && input["durable"] == false
                    && input["recurring"] == false =>
            {
                target(input["cron"].as_str()?, OffsetDateTime::now_utc())?;
                let prompt = input["prompt"].as_str()?;
                if prompt.trim().is_empty()
                    || prompt.len() > 2048
                    || prompt.trim_start().starts_with(['/', '!'])
                    || !safe_label(prompt)
                    || prompt.contains(root.to_string_lossy().as_ref())
                {
                    return None;
                }
                "One reminder in this turn · UTC minute, hour, day, month, * · Timing may vary. Additional model usage. Interrupt to cancel."
            }
            "CronList" if fields.is_empty() => "List reminders in this isolated turn only.",
            "CronDelete"
                if fields.len() == 1
                    && matches!(self,Self::Pending(job) if input["id"]==job["id"]) =>
            {
                "Cancel this turn's reminder."
            }
            _ => return None,
        };
        Some(format!("Claude Code · {name} · {scope}\n{input}"))
    }

    pub(super) fn finish(
        &mut self,
        name: &str,
        input: &Value,
        result: &Value,
        wake: &mut Wake,
    ) -> Result<String> {
        match name {
            "CronCreate" if matches!(self, Self::Empty) && matches!(wake, Wake::Idle) => {
                let id = result["id"]
                    .as_str()
                    .filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or(Error::Identity)?;
                let at = target(
                    input["cron"].as_str().ok_or(Error::Identity)?,
                    OffsetDateTime::now_utc(),
                )
                .ok_or(Error::Identity)?;
                let label = result["humanSchedule"]
                    .as_str()
                    .filter(|s| s.len() <= 128 && safe_label(s))
                    .ok_or(Error::Identity)?;
                if result
                    != &json!({"id":id,"humanSchedule":label,"nextFireAt":at,"durable":false,"recurring":false})
                {
                    return Err(Error::Identity);
                }
                *self = Self::Pending(
                    json!({"id":id,"cron":input["cron"],"prompt":input["prompt"],"humanSchedule":label,"durable":false,"nextFireAt":at}),
                );
                *wake = Wake::Cron(at);
                Ok(format!(
                    "Reminder {id} scheduled · UTC {} · Interrupt to cancel",
                    input["cron"]
                ))
            }
            "CronDelete"
                if matches!(self,Self::Pending(job) if input["id"]==job["id"])
                    && matches!(wake, Wake::Cron(_))
                    && result == input =>
            {
                *wake = Wake::Idle;
                *self = Self::Cancelled;
                Ok("Reminder cancelled".into())
            }
            "CronList" => {
                let jobs = match self {
                    Self::Pending(job) => std::slice::from_ref(job),
                    _ => &[],
                };
                if result != &json!({"jobs":jobs}) {
                    return Err(Error::Identity);
                }
                Ok(format!("Reminders in this turn · {}", jobs.len()))
            }
            _ => Err(Error::Identity),
        }
    }
}

#[test]
fn claude_cron_only_manages_the_confirmed_job_in_this_turn() {
    let now = OffsetDateTime::now_utc() + time::Duration::minutes(5);
    let cron = format!(
        "{} {} {} {} *",
        now.minute(),
        now.hour(),
        now.day(),
        now.month() as u8
    );
    let input = json!({"cron":cron,"prompt":"Reply once","durable":false,"recurring":false});
    let mut state = State::Empty;
    let daily = format!("{} {} * * *", now.minute(), now.hour());
    assert_eq!(
        target(&daily, OffsetDateTime::now_utc()),
        target(&cron, OffsetDateTime::now_utc())
    );
    assert!(target(&daily, now).is_none());
    let mut wake = Wake::Idle;
    let root = Path::new("/atlas");
    for (k, v) in [
        ("cron", json!("* * * * *")),
        ("prompt", json!("/run")),
        ("recurring", json!(true)),
        ("durable", json!(true)),
        ("id", json!("other")),
    ] {
        let mut invalid = input.clone();
        invalid[k] = v;
        assert!(state.preview("CronCreate", &invalid, root).is_none());
    }
    assert!(state.preview("CronCreate", &input, root).is_some());
    let result = json!({"id":"abcdef12","humanSchedule":cron,"durable":false,"recurring":false,"nextFireAt":now.unix_timestamp()/60*60000});
    assert!(
        state
            .finish("CronCreate", &input, &json!({}), &mut wake)
            .is_err()
    );
    state
        .finish("CronCreate", &input, &result, &mut wake)
        .unwrap();
    assert!(state.preview("CronCreate", &input, root).is_none());
    assert!(
        state
            .preview("CronDelete", &json!({"id":"foreign"}), root)
            .is_none()
    );
    let delete = json!({"id":"abcdef12"});
    assert!(state.preview("CronDelete", &delete, root).is_some());
    let empty = json!({"jobs":[]});
    assert!(
        state
            .finish("CronList", &json!({}), &empty, &mut wake)
            .is_err()
    );
    state
        .finish("CronDelete", &delete, &delete, &mut wake)
        .unwrap();
    assert!(wake.finished());
    assert!(state.preview("CronDelete", &delete, root).is_none());
    assert!(state.preview("CronCreate", &input, root).is_none());
    state
        .finish("CronList", &json!({}), &empty, &mut wake)
        .unwrap();
}
