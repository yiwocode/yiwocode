//! Claude estimates cost after a response. Only an authenticated, tool-free
//! result followed by exit code one can establish this failure.
use super::super::{Phase, readings, uuid};
use super::{Claude, Error, Event, Live, Result, ToolStage, Value};

impl Live {
    pub(super) fn budget_started(&mut self, n: u32) -> Result<Event> {
        self.pending.push_back(Event::Tool {
            ordinal: 65,
            stage: ToolStage::Snapshot("Claude Code"),
            text: format!(
                "USD {}.{:06} · Estimate checked after each response · May exceed · No tools",
                n / 1_000_000,
                n % 1_000_000
            ),
        });
        Ok(Event::Started(self.turn.clone()))
    }
}

pub(super) fn verify(rpc: &Claude, frame: &Value, limit: u32) -> Result<()> {
    if rpc.phase != Phase::Result
        || frame["session_id"] != rpc.session
        || !frame["uuid"].as_str().is_some_and(uuid)
        || frame["terminal_reason"] != "budget_exhausted"
        || frame["is_error"] != true
        || frame["num_turns"] != 1
        || frame["stop_reason"] != "end_turn"
        || !frame["result"].is_null()
        || !frame["structured_output"].is_null()
        || !frame["api_error_status"].is_null()
        || !frame["error"].is_null()
        || !frame["permission_denials"]
            .as_array()
            .is_some_and(Vec::is_empty)
        || rpc.tool.is_some()
        || !rpc.waiting.is_empty()
        || !rpc.settled.is_empty()
        || !frame["total_cost_usd"]
            .as_f64()
            .is_some_and(|v| v >= f64::from(limit) / 1_000_000.)
        || readings::parse(&frame["usage"])?.is_none()
    {
        return Err(Error::Identity);
    }
    Ok(())
}

#[test]
fn claude_budget_needs_a_confirmed_result_for_this_session_and_amount() {
    let id = "11111111-1111-4111-8111-111111111111";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    let mut frame = super::json!({"session_id":id,"uuid":id,"terminal_reason":"budget_exhausted","is_error":true,"num_turns":1,"stop_reason":"end_turn","permission_denials":[],"total_cost_usd":0.00001,"usage":{"input_tokens":15}});
    assert!(verify(&rpc, &frame, 1).is_err());
    rpc.phase = Phase::Result;
    verify(&rpc, &frame, 10).unwrap();
    assert!(verify(&rpc, &frame, 11).is_err());
    frame["session_id"] = Value::Null;
    assert!(verify(&rpc, &frame, 10).is_err());
}
