//! Observations for one verified 2.1.353 print submission.
use super::{Claude, ClaudeError, Phase, Result, Value};
use crate::domain::display::{
    Measurement,
    usage::{Count, Usage},
};
use yiwocode_protocol::capabilities::Offer;

impl Claude {
    /// Intersect with current host and client policy. A pending question
    /// is not authority to approve a tool.
    pub fn capabilities(&self) -> Offer {
        if matches!(self.phase, Phase::Init | Phase::Lost | Phase::Failed) {
            return Offer::support(&[], &[]);
        }
        let mut available = Vec::new();
        if self.phase != Phase::Complete {
            available.push("stream");
        }
        if self.phase == Phase::Pending {
            available.push(
                if self
                    .tool
                    .as_ref()
                    .is_some_and(|t| t.name == "AskUserQuestion")
                {
                    "input"
                } else {
                    "approval"
                },
            );
        }
        if self.usage.is_some() {
            available.extend(["usage", "display"]);
        }
        Offer::support(
            &available,
            &["history", "interrupt", "subagents", "nativeCommands"],
        )
    }

    /// Consume the final native counters once for the authorized turn.
    pub fn take_usage(&mut self) -> Option<Usage> {
        self.usage.take()
    }
}

pub(super) fn parse(value: &Value) -> Result<Option<Usage>> {
    if value.is_null() {
        return Ok(None);
    }
    let fields = value.as_object().ok_or(ClaudeError::Protocol)?;
    let count = |name: &str| -> Result<Option<Count>> {
        match fields.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(n) => Ok(Some(Count {
                tokens: n.as_u64().ok_or(ClaudeError::Protocol)?,
                source: Measurement::Native,
            })),
        }
    };
    let usage = Usage {
        input: count("input_tokens")?,
        output: count("output_tokens")?,
        cache_read: count("cache_read_input_tokens")?,
        cache_write: count("cache_creation_input_tokens")?,
        ..Usage::default()
    };
    let observed = [
        usage.input,
        usage.output,
        usage.cache_read,
        usage.cache_write,
    ]
    .iter()
    .any(Option::is_some);
    Ok(observed.then_some(usage))
}
