//! RPi 0.1.11 text mode. Only matching counters in all three final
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
}

impl Readings {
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
