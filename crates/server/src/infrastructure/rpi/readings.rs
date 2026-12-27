//! RPi 0.1.11 terminal usage. Only matching counters in all three final
//! assistant copies survive. Cost and timing are separate evidence.
use super::{Phase, Rpi, Value};
use crate::domain::display::{
    Measurement,
    usage::{Count, Usage},
};
use yiwocode_protocol::capabilities::Offer;

#[derive(Default)]
pub(super) struct Readings {
    input: Option<u64>,
    output: Option<u64>,
    delivered: bool,
    prior: Option<[Option<u64>; 2]>,
}

impl Readings {
    // The cycle checks message_end against turn_end before a later
    // response can consume these totals. Missing fields stay unknown.
    pub(super) fn add_round(&mut self, raw: &Value) {
        let totals = self.prior.get_or_insert([Some(0); 2]);
        for (total, key) in totals.iter_mut().zip(["input", "output"]) {
            *total = total.and_then(|n| n.checked_add(raw[key].as_u64()?));
        }
    }

    pub(super) fn continue_round(&mut self) {
        let totals = self.prior.get_or_insert([Some(0); 2]);
        for (total, observed) in totals
            .iter_mut()
            .zip([self.input.take(), self.output.take()])
        {
            *total = total.and_then(|n| n.checked_add(observed?));
        }
    }

    pub(super) fn begin(&mut self, raw: &Value) {
        self.input = raw["input"].as_u64();
        self.output = raw["output"].as_u64();
    }

    pub(super) fn confirm(&mut self, raw: &Value) {
        if self.input != raw["input"].as_u64() {
            self.input = None;
        }
        if self.output != raw["output"].as_u64() {
            self.output = None;
        }
    }

    fn observed(&self) -> bool {
        self.input.is_some() || self.output.is_some()
    }
}

impl Rpi {
    /// Adapter evidence only. A verified fixed model is not permission
    /// to override it. The host must still check the target and turn.
    pub fn capabilities(&self) -> Offer {
        if !self.negotiated || matches!(self.phase, Phase::Closed | Phase::Verify | Phase::Probe) {
            return Offer::support(&[], &[]);
        }
        let supported: &[&str] = if self.ready() && self.readings.observed() {
            &[
                "stream",
                "history",
                "resume",
                "interrupt",
                "usage",
                "display",
            ]
        } else {
            &["stream", "history", "resume", "interrupt"]
        };
        Offer::support(supported, &["model", "approval", "input", "nativeCommands"])
    }

    /// Consume the last terminal report once after the post-turn state
    /// probe. Bind it to that dispatch before starting the next prompt.
    pub fn take_usage(&mut self) -> Option<Usage> {
        if !self.ready() || self.readings.delivered || !self.readings.observed() {
            return None;
        }
        self.readings.delivered = true;
        if let Some([input, output]) = self.readings.prior {
            self.readings.input = self.readings.input.and_then(|n| n.checked_add(input?));
            self.readings.output = self.readings.output.and_then(|n| n.checked_add(output?));
            if !self.readings.observed() {
                return None;
            }
        }
        let native = |tokens| Count {
            tokens,
            source: Measurement::Native,
        };
        Some(Usage {
            input: self.readings.input.map(native),
            output: self.readings.output.map(native),
            ..Usage::default()
        })
    }
}

#[test]
fn sum_verified_tool_rounds_once_and_keep_overflow_unknown() {
    use serde_json::json;
    let mut rpc = Rpi::new(std::num::NonZeroU64::MIN, "p", "m").unwrap();
    rpc.phase = Phase::Ready;
    rpc.readings
        .add_round(&json!({"input":12,"output":u64::MAX}));
    rpc.readings.add_round(&json!({"input":6,"output":0}));
    rpc.readings.begin(&json!({"input":0,"output":1}));
    let usage = rpc.take_usage().unwrap();
    assert_eq!(usage.input.unwrap().tokens, 18);
    assert!(usage.output.is_none());
    assert!(rpc.take_usage().is_none());
}
