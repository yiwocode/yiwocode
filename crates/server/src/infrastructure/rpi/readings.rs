//! RPi 0.1.11 terminal usage. Only matching counters in all three final
//! assistant copies survive. Cost and timing are separate evidence.
use super::{Phase, Rpi, Value};
use crate::domain::display::{
    Measurement,
    usage::{Count, Usage},
};
use yiwocode_protocol::capabilities::Offer;

const KEYS: [&str; 5] = ["input", "output", "cacheRead", "cacheWrite", "totalTokens"];
type Counters = [Option<u64>; KEYS.len()];

#[derive(Default)]
pub(super) struct Readings {
    current: Counters,
    delivered: bool,
    prior: Option<Counters>,
}

impl Readings {
    fn accumulate(&mut self, round: Counters) {
        let totals = self.prior.get_or_insert([Some(0); KEYS.len()]);
        for (sum, value) in totals.iter_mut().zip(round) {
            *sum = sum.and_then(|n| n.checked_add(value?));
        }
    }

    pub(super) fn add_round(&mut self, raw: &Value) {
        self.accumulate(KEYS.map(|key| raw[key].as_u64()));
    }

    pub(super) fn continue_round(&mut self) {
        let round = std::mem::take(&mut self.current);
        self.accumulate(round);
    }

    pub(super) fn begin(&mut self, raw: &Value) {
        self.current = KEYS.map(|key| raw[key].as_u64());
    }

    pub(super) fn confirm(&mut self, raw: &Value) {
        for (value, key) in self.current.iter_mut().zip(KEYS) {
            if *value != raw[key].as_u64() {
                *value = None;
            }
        }
    }

    fn observed(&self) -> bool {
        self.current.iter().any(Option::is_some)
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
        self.readings.continue_round();
        let [input, output, cache_read, cache_write, total] = self.readings.prior?.map(|n| {
            n.filter(|value| *value <= crate::domain::display::MAX)
                .map(|tokens| Count {
                    tokens,
                    source: Measurement::Native,
                })
        });
        if [input, output, cache_read, cache_write, total]
            .iter()
            .all(Option::is_none)
        {
            return None;
        }
        Some(Usage {
            input,
            output,
            cache_read,
            cache_write,
            total,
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

#[test]
fn verify_cache_and_total_independently_across_rounds() {
    use serde_json::json;
    let mut rpc = Rpi::new(std::num::NonZeroU64::MIN, "p", "m").unwrap();
    rpc.phase = Phase::Ready;
    rpc.readings
        .add_round(&json!({"cacheRead":5,"cacheWrite":0,"totalTokens":9}));
    rpc.readings
        .begin(&json!({"cacheRead":7,"cacheWrite":0,"totalTokens":12}));
    rpc.readings
        .confirm(&json!({"cacheRead":8,"cacheWrite":0,"totalTokens":12}));
    let usage = rpc.take_usage().unwrap();
    assert!(usage.cache_read.is_none());
    assert_eq!(usage.cache_write.unwrap().tokens, 0);
    assert_eq!(usage.total.unwrap().tokens, 21);
}
