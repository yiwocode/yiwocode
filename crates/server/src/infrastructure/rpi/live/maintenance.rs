//! One typed operation on an already verified, service-owned history.
//! Native Bash RPC bypasses the tool hook, so never write it before approval.
use super::{Event, Live, Path, Phase, Result, RpiError, Value, session};
use crate::infrastructure::coding::display::display;
use serde_json::json;
use std::collections::VecDeque;
use yiwocode_protocol::native::{local::Local, turn::Choice};

enum Operation {
    Rename(String),
    Bash(String),
    Compact,
}

pub(super) struct Action {
    op: Operation,
    cwd: String,
    waiting: bool,
    abort: Option<&'static str>,
    result: Option<Value>,
    pub(super) report: Option<String>,
    pub(super) events: VecDeque<Event>,
}

impl Action {
    pub(super) fn consume_stop(&mut self, frame: &Value) -> bool {
        frame["success"] == true
            && self
                .abort
                .take()
                .is_some_and(|method| frame["command"] == method)
    }
    pub(super) fn notification(&self, frame: &Value) -> bool {
        match &self.op {
            Operation::Rename(name) => {
                frame["type"] == "session_info_changed" && frame["name"] == name.as_str()
            }
            Operation::Bash(_) => {
                !self.waiting
                    && frame["type"] == "bash_execution_update"
                    && frame["id"] == "maintenance"
                    && frame["delta"].is_string()
            }
            Operation::Compact => matches!(
                frame["type"].as_str(),
                Some("compaction_start" | "compaction_end")
            ),
        }
    }

    fn method(&self) -> &'static str {
        match self.op {
            Operation::Rename(_) => "set_session_name",
            Operation::Bash(_) => "bash",
            Operation::Compact => "compact",
        }
    }

    pub(super) fn waiting(&self, key: u64) -> bool {
        self.waiting && key == 1
    }

    pub(super) fn valid_state(&self, data: &Value) -> bool {
        !matches!(&self.op,Operation::Rename(name) if self.result.is_some() && data["sessionName"]!=name.as_str())
    }

    pub(super) fn verified(
        &self,
        messages: &[Value],
        prior: Option<&String>,
        entries: usize,
        previous: &[String],
    ) -> bool {
        let Some(data) = &self.result else {
            return session::digest(messages).as_ref() == prior;
        };
        match &self.op {
            Operation::Rename(_) => session::digest(messages).as_ref() == prior,
            Operation::Bash(command) => {
                let Some((last, head)) = messages.split_last() else {
                    return false;
                };
                head.len() == entries
                    && session::digest(head).as_ref() == prior
                    && last["role"] == "bashExecution"
                    && last["command"] == command.as_str()
                    && last["excludeFromContext"] == true
                    && ["output", "exitCode", "cancelled", "truncated"]
                        .iter()
                        .all(|k| last[*k] == data[*k])
            }
            Operation::Compact => {
                let [system, summary, tail @ ..] = messages else {
                    return false;
                };
                system["role"] == "system"
                    && system["content"] == ""
                    && system["sections"]["preamble"] == super::process::CODING
                    && summary["role"] == "compactionSummary"
                    && summary["summary"] == data["summary"]
                    && summary["tokensBefore"] == data["tokensBefore"]
                    && tail.len() < previous.len()
                    && tail
                        .iter()
                        .rev()
                        .zip(previous.iter().rev())
                        .all(|(m, d)| super::message_digest(m).as_ref() == Some(d))
            }
        }
    }
}

impl Live {
    pub(crate) fn prepare(
        &mut self,
        action: Option<Choice>,
        compact: bool,
        cwd: &Path,
    ) -> Result<()> {
        let op = match (action, compact) {
            (Some(Choice::Local(Local::Rename(name))), false) => Operation::Rename(name),
            (Some(Choice::Local(Local::Bash(command))), false) => Operation::Bash(command),
            (None, true) => Operation::Compact,
            (None, false) => return Ok(()),
            _ => return Err(RpiError::State.into()),
        };
        if !self.rpc.coding || self.entries == 0 || self.prior.is_none() || !self.rpc.ready() {
            return Err(RpiError::State.into());
        }
        #[cfg(target_os = "linux")]
        if matches!(op, Operation::Bash(_)) && !self.tools.as_ref().is_some_and(|g| g.bash) {
            return Err(RpiError::State.into());
        }
        self.maintenance = Some(Box::new(Action {
            op,
            cwd: cwd.to_str().ok_or(RpiError::State)?.into(),
            waiting: false,
            abort: None,
            result: None,
            report: None,
            events: VecDeque::new(),
        }));
        Ok(())
    }

    pub(super) async fn begin_action(&mut self, turn: &str, compact: bool) -> Result<()> {
        let action = self.maintenance.as_mut().ok_or(RpiError::State)?;
        if !self.turn.is_empty()
            || turn.is_empty()
            || compact != matches!(action.op, Operation::Compact)
        {
            return Err(RpiError::State.into());
        }
        self.turn = format!("rpi-{turn}");
        action.events.push_back(Event::Started(self.turn.clone()));
        let mut request = json!({"id":"maintenance","type":action.method()});
        match &action.op {
            Operation::Rename(name) => request["name"] = json!(name),
            Operation::Compact => (),
            Operation::Bash(command) => {
                action.waiting = true;
                let detail = format!(
                    "RPi · bash\nCommand\n{command}\nHost access · Can reach files outside the project, external services and the network.\nOutput stays in history and is excluded from model context."
                );
                action.events.push_back(Event::Approval {
                    key: 1,
                    detail,
                    allow: true,
                });
                return Ok(());
            }
        }
        self.reply(request).await
    }

    #[cfg(target_os = "linux")]
    pub(super) async fn approve_action(&mut self, key: u64, allow: bool) -> Result<()> {
        let action = self
            .maintenance
            .as_mut()
            .filter(|a| a.waiting(key))
            .ok_or(RpiError::State)?;
        let Operation::Bash(command) = &action.op else {
            return Err(RpiError::State.into());
        };
        action.waiting = false;
        action.events.push_back(Event::Resolved(key));
        if !allow {
            self.denied = true;
            return self.verify_action(Event::Failed);
        }
        let request =
            json!({"id":"maintenance","type":"bash","command":command,"excludeFromContext":true});
        self.reply(request).await
    }

    pub(super) async fn stop_action(&mut self) -> Result<()> {
        let action = self.maintenance.as_mut().ok_or(RpiError::State)?;
        if action.waiting {
            action.waiting = false;
            action.events.push_back(Event::Resolved(1));
            return self.verify_action(Event::Interrupted);
        }
        let method = match action.op {
            Operation::Rename(_) => return Ok(()),
            Operation::Bash(_) => "abort_bash",
            Operation::Compact => "abort",
        };
        action.abort = Some(method);
        self.rpc.abort_requested = true;
        self.reply(json!({"type":method,"id":"maintenance-stop"}))
            .await
    }

    fn verify_action(&mut self, event: Event) -> Result<()> {
        self.rpc.phase = Phase::Verify;
        self.outgoing = self.rpc.probe()?;
        self.terminal = Some(event);
        Ok(())
    }

    pub(super) fn observe_action(&mut self, frame: &Value) -> Result<()> {
        let action = self.maintenance.as_mut().ok_or(RpiError::State)?;
        if action.waiting || frame["type"] != "response" || !frame["success"].is_boolean() {
            return Err(RpiError::Protocol.into());
        }
        if frame["id"] != "maintenance" || frame["command"] != action.method() {
            return Err(RpiError::Protocol.into());
        }
        if frame["success"] == false {
            let reason = if matches!(action.op, Operation::Compact)
                && frame["error"] == "Nothing to compact (session too small)"
            {
                "RPi needs more history to compact. Continue the conversation first."
            } else {
                "RPi refused this action. Check the session and host settings."
            };
            action.report = Some(reason.into());
            return self.verify_action(if self.rpc.abort_requested {
                Event::Interrupted
            } else {
                Event::Failed
            });
        }
        let data = &frame["data"];
        let mut event = Event::Completed(None);
        let text = match &action.op {
            Operation::Rename(name) => format!("RPi session name · {name}"),
            Operation::Bash(_) => {
                let output = display(
                    data["output"].as_str().ok_or(RpiError::Protocol)?,
                    &action.cwd,
                );
                let label = if data["cancelled"] == true {
                    event = Event::Interrupted;
                    "Cancelled".into()
                } else {
                    let code = data["exitCode"].as_i64().ok_or(RpiError::Protocol)?;
                    if code != 0 {
                        event = Event::Failed;
                    }
                    format!("Exit {code}")
                };
                let truncated = if data["truncated"] == true {
                    " · truncated"
                } else {
                    ""
                };
                format!("RPi · {label}{truncated}\n{output}")
            }
            Operation::Compact => {
                let before = data["tokensBefore"].as_u64().ok_or(RpiError::Protocol)?;
                if !data["summary"].as_str().is_some_and(|s| !s.is_empty()) {
                    return Err(RpiError::Protocol.into());
                }
                format!("RPi compacted the session · {before} tokens before compaction")
            }
        };
        action.result = Some(data.clone());
        action.report = Some(text);
        self.verify_action(event)
    }
}
