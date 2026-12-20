//! Private binding observations, never platform queue entries or command receipts.
use super::{Phase, Pi, PiError, Result, Value};
use crate::domain::display::{Content, Item, Measurement, Scope, context::ContextUpdate};
use yiwocode_protocol::capabilities::Offer;

#[derive(Default)]
pub(super) struct Readings {
    pub(super) counts: Option<[usize; 2]>,
    compression: Option<&'static str>,
    changed: bool,
}

impl Readings {
    pub(super) fn queue(&mut self, frame: &Value) -> Result<()> {
        let count = |key: &str| {
            frame[key]
                .as_array()
                .filter(|rows| rows.iter().all(Value::is_string))
                .map(Vec::len)
                .ok_or(PiError::Protocol)
        };
        self.counts = Some([count("steering")?, count("followUp")?]);
        Ok(())
    }

    pub(super) fn busy(&self) -> bool {
        self.compression.is_some()
    }
}

// An end can describe a result, cancellation or failure. None of its
// native content, usage or error text belongs in the context display.
fn ended(frame: &Value) -> bool {
    if frame["willRetry"] != false {
        return false;
    }
    match (
        frame["aborted"].as_bool(),
        frame.get("result"),
        frame.get("errorMessage"),
    ) {
        (Some(false), Some(result), None) => {
            result["summary"].is_string()
                && result["firstKeptEntryId"].is_string()
                && result["tokensBefore"].is_u64()
        }
        (Some(true), None, None) => true,
        (Some(false), None, Some(error)) => error.is_string(),
        _ => false,
    }
}

impl Pi {
    /// One source for the five-way intersection. Queue counts cannot
    /// establish native follow-up ownership or authorize another submission.
    pub fn capabilities(&self) -> Offer {
        if self.aborting || matches!(self.phase, Phase::Fresh | Phase::Closed) {
            return Offer::support(&[], &[]);
        }
        let mut available = Vec::new();
        if self.phase != Phase::Detached && !self.readings.busy() {
            available.extend(["stream", "interrupt"]);
            if self.phase != Phase::Settle {
                available.push("input");
            }
            if self.steer_target().is_ok() {
                available.push("steer");
            }
        }
        if self.readings.counts.is_some() || self.readings.busy() || self.extensions().is_some() {
            available.push("display");
        }
        Offer::support(
            &available,
            &[
                "followUp",
                "approval",
                "history",
                "resume",
                "nativeCommands",
            ],
        )
    }

    /// Last native queue snapshot for the host. Check binding, generation
    /// and viewer permissions before delivery. No message text is retained.
    pub fn queue_metrics(&self) -> Option<[Item; 2]> {
        if self.aborting {
            return None;
        }
        let [steering, follow_up] = self.readings.counts?;
        Some(
            [("steering", steering), ("follow_up", follow_up)].map(|(name, count)| Item {
                key: format!("ext.pi.queue.{name}"),
                content: Content::Metric {
                    value: count as f64,
                    unit: "messages".into(),
                    scope: Scope::Binding,
                    source: Measurement::Native,
                    window_ms: None,
                    label: None,
                },
            }),
        )
    }

    pub(super) fn compression(&mut self, kind: &str, frame: &Value) -> Result<()> {
        if self.pending.is_some()
            || self.aborting
            || self.settled
            || !matches!(self.phase, Phase::Preflight | Phase::Settle)
        {
            return Err(PiError::Protocol);
        }
        let reason = ["manual", "threshold", "overflow"]
            .into_iter()
            .find(|name| frame["reason"] == *name)
            .ok_or(PiError::Protocol)?;
        match kind {
            "compaction_start" if !self.readings.busy() => self.readings.compression = Some(reason),
            "compaction_end" if self.readings.compression == Some(reason) && ended(frame) => {
                self.readings.compression = None;
            }
            _ => return Err(PiError::Protocol),
        }
        self.readings.changed = true;
        Ok(())
    }

    /// Consume the latest invalidation per successful batch. Apply to all
    /// affected views with a fresh source serial. On close discard every
    /// reading. Neither summaries nor pre-compaction counts are current data.
    pub fn take_context_update(&mut self) -> Option<ContextUpdate<'static>> {
        if self.aborting || !std::mem::take(&mut self.readings.changed) {
            return None;
        }
        Some(if self.readings.busy() {
            ContextUpdate::Compressing
        } else {
            ContextUpdate::Unavailable
        })
    }
}
