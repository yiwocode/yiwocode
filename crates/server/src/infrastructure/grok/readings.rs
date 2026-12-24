//! Grok Build 1.0.116 single-process totals. No model breakdown or deltas.
use super::{GrokError, GrokOutcome, GrokResume, Result, Value};
use crate::{
    StreamEvent,
    domain::display::{
        Measurement,
        usage::{Count, Usage},
    },
};
use yiwocode_protocol::capabilities::Offer;

#[derive(Default)]
pub(super) struct Counters([Option<u64>; 6]);

impl Counters {
    /// Notices can corroborate an end field but cannot fill in missing data.
    pub(super) fn observe(&mut self, usage: &Value, terminal: bool) -> Result<()> {
        if !usage.is_null() && !usage.is_object() {
            return Err(GrokError::Protocol);
        }
        let names = [
            "input_tokens",
            "output_tokens",
            "reasoning_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "total_tokens",
        ];
        for (previous, name) in self.0.iter_mut().zip(names) {
            if usage[name].is_null() {
                if terminal {
                    *previous = None;
                }
                continue;
            }
            let value = usage[name].as_u64().ok_or(GrokError::Protocol)?;
            if previous.is_some_and(|old| old != value) {
                return Err(GrokError::Protocol);
            }
            *previous = Some(value);
        }
        Ok(())
    }

    fn observed(&self) -> bool {
        self.0.iter().any(Option::is_some)
    }

    pub(super) fn usage(self) -> Option<Usage> {
        if !self.observed() {
            return None;
        }
        let [input, output, reasoning, cache_read, cache_write, total] = self.0.map(|n| {
            n.map(|tokens| Count {
                tokens,
                source: Measurement::Native,
            })
        });
        Some(Usage {
            input,
            output,
            reasoning,
            cache_read,
            cache_write,
            total,
            cost: None,
        })
    }
}

/// Only created after the terminal record, stdout EOF and a clean exit.
pub struct GrokReport {
    pub(super) outcome: GrokOutcome,
    pub(super) counters: Counters,
}

impl GrokReport {
    /// Distinguish a refused write from an ordinary native cancellation.
    pub fn outcome(&self) -> &GrokOutcome {
        &self.outcome
    }

    /// Buffered text does not imply support for live streaming.
    pub fn capabilities(&self) -> Offer {
        let mut available = Vec::new();
        if matches!(self.outcome, GrokOutcome::Completed { .. }) {
            available.push("resume");
            if self.counters.observed() {
                available.extend(["usage", "display"]);
            }
        }
        Offer::support(
            &available,
            &[
                "stream",
                "approval",
                "input",
                "interrupt",
                "history",
                "nativeCommands",
                "subagents",
                "steer",
                "followUp",
            ],
        )
    }

    /// Publish once to the original authorized turn. Keep the continuation
    /// private to the host. Interrupted runs supply neither text nor usage.
    pub fn into_events(self) -> (Vec<StreamEvent>, Option<Usage>, Option<GrokResume>) {
        use StreamEvent::*;
        match self.outcome {
            GrokOutcome::Completed { text, resume } => (
                vec![
                    TurnStarted,
                    MessageStarted,
                    Text(text),
                    MessageCompleted,
                    TurnCompleted,
                ],
                self.counters.usage(),
                Some(resume),
            ),
            GrokOutcome::Denied | GrokOutcome::Cancelled => {
                (vec![TurnStarted, TurnInterrupted], None, None)
            }
        }
    }
}
