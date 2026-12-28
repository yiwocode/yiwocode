//! One isolated native delegation. The launcher keeps collaboration disabled
//! for ordinary turns, which have access to the bound conversation history.
use super::*;

#[derive(Default)]
pub(super) struct Delegate {
    thread: Option<String>,
    turn: Option<String>,
    pub completed: bool,
}

impl Delegate {
    pub(super) fn call(
        &mut self,
        adapter: &mut Codex,
        method: &str,
        item: &Value,
        model: &str,
    ) -> Result<Option<Event>> {
        if item["senderThreadId"] != adapter.thread
            || !matches!(
                item["tool"].as_str(),
                Some("spawnAgent" | "wait" | "waitAgent" | "closeAgent" | "sendInput")
            )
        {
            return Err(CodexError::Protocol.into());
        }
        match method {
            "item/started" if item["status"] == "inProgress" => {
                adapter.observation(item, Some(1))?;
            }
            "item/completed" if item["status"] == "completed" => {
                adapter.observation(item, None)?;
                let receivers = item["receiverThreadIds"]
                    .as_array()
                    .ok_or(CodexError::Protocol)?;
                let [child] = receivers.as_slice() else {
                    return Err(CodexError::Protocol.into());
                };
                let child = child
                    .as_str()
                    .filter(|s| identifier(s) && *s != adapter.thread)
                    .ok_or(CodexError::Protocol)?;
                if item["tool"] == "spawnAgent" {
                    if self.thread.is_some() || item["model"] != model {
                        return Err(CodexError::Protocol.into());
                    }
                    self.thread = Some(child.into());
                } else if self.thread.as_deref() != Some(child) {
                    return Err(CodexError::Protocol.into());
                }
            }
            _ => return Err(CodexError::Protocol.into()),
        }
        Ok(None)
    }

    pub(super) fn observe(&mut self, method: &str, p: &Value) -> Result<()> {
        let Some(child) = &self.thread else {
            return Ok(());
        };
        if p["threadId"] != child.as_str() {
            return Ok(());
        }
        match method {
            "turn/started" if self.turn.is_none() => {
                self.turn = Some(
                    p["turn"]["id"]
                        .as_str()
                        .filter(|s| identifier(s))
                        .ok_or(CodexError::Protocol)?
                        .into(),
                );
                self.completed = false;
            }
            "turn/completed"
                if self.turn.is_some() && p["turn"]["id"].as_str() == self.turn.as_deref() =>
            {
                self.completed = p["turn"]["status"] == "completed" && p["turn"]["error"].is_null();
                self.turn = None;
            }
            "turn/started" | "turn/completed" => return Err(CodexError::Protocol.into()),
            _ => (),
        }
        Ok(())
    }
}
