//! One temporary, tool-free goal with a native turn limit. Verify the command
//! note before the first model event and check the goal again in this peer.
use super::super::{Phase, readings, uuid};
use super::{AsyncWriteExt, ChildStdin, Claude, Error, Event, Result, Value, json};
use yiwocode_protocol::native::local::Local;

#[derive(Default)]
pub(super) struct Goal {
    accepted: bool,
    turns: u8,
    limited: bool,
    evaluator_error: bool,
    query: Option<Vec<u8>>,
    sent: usize,
}

impl Goal {
    pub(super) fn writing(&self) -> bool {
        self.query.as_ref().is_some_and(|q| self.sent < q.len())
    }
    pub(super) async fn write(&mut self, input: &mut ChildStdin) -> Result<()> {
        let bytes = self.query.as_ref().ok_or(Error::Identity)?;
        let n = input.write(&bytes[self.sent..]).await?;
        if n == 0 {
            return Err(Error::Identity);
        }
        self.sent += n;
        Ok(())
    }
    pub(super) fn reading(&self) -> bool {
        self.query.is_some()
    }
    pub(super) fn summary(&self, status: &str) -> Result<String> {
        let outcome = match (status, self.limited, self.evaluator_error) {
            ("Goal active", true, false) => "Turn limit reached. The temporary goal ended.",
            ("Goal active", false, true) => "Evaluation failed. The temporary goal ended.",
            ("No goal set", false, false) => "No active goal after evaluation.",
            _ => return Err(Error::Identity),
        };
        Ok(format!(
            "\n\nClaude Code · {outcome} Native history unchanged."
        ))
    }

    /// Only synthetic notes pass outside ordinary message handling.
    pub(super) fn note(&mut self, rpc: &Claude, op: &Local, f: &Value) -> Result<()> {
        let m = &f["message"];
        let text = format!("Goal set: {}", op.argument());
        if self.accepted
            || rpc.phase != Phase::Ready
            || f["type"] != "assistant"
            || f["session_id"] != rpc.session
            || !f["uuid"].as_str().is_some_and(uuid)
            || f.get("parent_tool_use_id") != Some(&Value::Null)
            || f["local_command_run"] != json!({"command":"goal","args":op.argument()})
            || m["model"] != "<synthetic>"
            || m["role"] != "assistant"
            || m["content"] != json!([{"type":"text","text":text}])
            || f["local_command_source"]
                != format!("<local-command-stdout>{text}</local-command-stdout>")
        {
            return Err(Error::Identity);
        }
        self.accepted = true;
        self.turns = 1;
        Ok(())
    }

    pub(super) fn consume(&mut self, rpc: &mut Claude, f: &Value) -> Result<Option<Event>> {
        if !self.accepted
            || f["session_id"] != rpc.session
            || f["type"] == "control_request"
            || f["event"]["content_block"]["type"] == "tool_use"
        {
            return Err(Error::Identity);
        }
        if rpc.phase != Phase::Result {
            return Ok(None);
        }
        let is_user = f["type"] == "user";
        let feedback = &f["message"]["content"];
        if is_user
            && !self.limited
            && !self.evaluator_error
            && f["uuid"].as_str().is_some_and(uuid)
            && f["isSynthetic"] == true
            && f.get("parent_tool_use_id") == Some(&Value::Null)
            && f["message"]["role"] == "user"
            && !f["goal_not_met"].is_null()
            && !f["hook_feedback"].is_null()
            && feedback.as_array().is_some_and(|a| a.len() == 1)
            && feedback[0]["type"] == "text"
            && feedback[0]["text"].is_string()
        {
            self.turns += 1;
            self.limited = self.turns > 2;
            if !self.limited {
                rpc.phase = Phase::Ready;
            }
            return Ok(Some(Event::Text("\n\n".into())));
        }
        if f["type"] == "system"
            && f["subtype"] == "notification"
            && f["key"] == "stop-hook-error"
            && f["uuid"].as_str().is_some_and(uuid)
            && !self.evaluator_error
            && !self.limited
        {
            self.evaluator_error = true;
            return Ok(Some(Event::Text("\n".into())));
        }
        if f["type"] != "result" {
            return Ok(None);
        }
        if f["num_turns"] != self.turns
            || !f["uuid"].as_str().is_some_and(uuid)
            || f["permission_denials"] != json!([])
            || !f["origin"].is_null()
        {
            return Err(Error::Identity);
        }
        if self.limited {
            if f["subtype"] != "error_max_turns"
                || f["is_error"] != true
                || f.get("result").is_some()
            {
                return Err(Error::Identity);
            }
            rpc.usage = readings::parse(&f["usage"])?;
        } else {
            rpc.accept(f)?;
        }
        let mut query=serde_json::to_vec(&json!({"type":"user","session_id":rpc.session,"parent_tool_use_id":null,"message":{"role":"user","content":Local::Goal.line()}})).map_err(super::ClaudeError::from)?;
        query.push(b'\n');
        self.query = Some(query);
        rpc.phase = Phase::Init;
        Ok(None)
    }
}

#[test]
fn claude_goal_requires_a_note_and_consistent_readback() {
    let mut goal = Goal::default();
    let id = "01234567-89ab-4cde-8123-456789abcdef";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    let op = Local::RunGoal("reply".into());
    let note = json!({"type":"assistant","uuid":id,"session_id":id,"parent_tool_use_id":null,"local_command_run":{"command":"goal","args":"reply"},"message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Goal set: reply"}]},"local_command_source":"<local-command-stdout>Goal set: reply</local-command-stdout>"});
    assert!(goal.note(&rpc, &op, &note).is_err());
    rpc.phase = Phase::Ready;
    assert!(
        goal.note(&rpc, &Local::RunGoal("other".into()), &note)
            .is_err()
    );
    goal.note(&rpc, &op, &note).unwrap();
    assert!(goal.note(&rpc, &op, &note).is_err());
    assert!(goal.summary("Goal active").is_err());
    goal.limited = true;
    assert!(goal.summary("No goal set").is_err());
    assert!(goal.summary("Goal active").unwrap().contains("limit"));
}
