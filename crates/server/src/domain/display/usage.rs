//! Per-turn cumulative reports and explicitly sampled active generation.
//! Only the trusted coordinator assigns turns, serials and time boundaries.
use super::{Content, Item, MAX, Measurement, Scope, valid_turn};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MeterError {
    #[error("invalid usage report")]
    Report,
    #[error("invalid turn timing")]
    Timing,
    #[error("turn meter closed")]
    Closed,
}

type Result<T> = std::result::Result<T, MeterError>;

/// One token count with provenance. The enclosing report defines its scope.
#[derive(Clone, Copy)]
pub struct Count {
    pub tokens: u64,
    pub source: Measurement,
}

/// A reported amount for display, never a charge or currency conversion.
pub struct Cost {
    pub value: f64,
    pub currency: String,
    pub scope: Scope,
    pub source: Measurement,
}

/// Complete normalized replacement. An absent field means unknown. Adapters
/// must deduplicate deltas and normalize native scopes before calling report.
#[derive(Default)]
pub struct Usage {
    pub input: Option<Count>,
    pub output: Option<Count>,
    pub reasoning: Option<Count>,
    pub cache_read: Option<Count>,
    pub cache_write: Option<Count>,
    pub total: Option<Count>,
    pub cost: Option<Cost>,
}

impl Usage {
    fn categories(&self) -> [(&'static str, Option<Count>); 6] {
        [
            ("usage.input", self.input),
            ("usage.output", self.output),
            ("usage.reasoning", self.reasoning),
            ("usage.cache_read", self.cache_read),
            ("usage.cache_write", self.cache_write),
            ("usage.total", self.total),
        ]
    }

    fn valid(&self, turn: &Scope) -> bool {
        self.categories()
            .iter()
            .all(|(_, n)| n.is_none_or(|v| v.tokens <= MAX))
            && self.cost.as_ref().is_none_or(|c| {
                c.currency.len() == 3
                    && c.currency.bytes().all(|b| b.is_ascii_uppercase())
                    && (0.0..=MAX as f64).contains(&c.value)
                    && (!matches!(c.scope, Scope::Turn(_)) || c.scope == *turn)
            })
    }
}

/// One continuous active interval. The output counter at start is before,
/// the counter at end is Usage.output. Split at every known pause. Omit
/// this evidence when only totals or message chunks are available.
#[derive(Clone, Copy)]
pub struct Window {
    pub start_ms: u64,
    pub end_ms: u64,
    pub before: u64,
}

#[derive(Clone, Copy)]
struct Sample {
    tokens: u64,
    ms: u64,
}

/// Bounded to one turn and one trusted binding/process/visibility context.
/// Discard on a change of context. Use one monotonic millisecond clock.
pub struct TurnMeter {
    turn: Scope,
    dispatch: u64,
    first: Option<u64>,
    finished: Option<u64>,
    serial: u64,
    usage: Usage,
    last_at: u64,
    last_end: u64,
    output: u64,
    sample: Option<Sample>,
    active_ms: Option<u64>,
}

impl TurnMeter {
    /// Start at actual dispatch, excluding pre-dispatch queue time.
    pub fn dispatch(turn: &str, at_ms: u64) -> Result<Self> {
        if !valid_turn(turn) {
            return Err(MeterError::Report);
        }
        Ok(Self {
            turn: Scope::Turn(turn.into()),
            dispatch: at_ms,
            first: None,
            finished: None,
            serial: 0,
            usage: Usage::default(),
            last_at: at_ms,
            last_end: at_ms,
            output: 0,
            sample: None,
            active_ms: Some(0),
        })
    }
    fn check(&self, at: u64) -> Result<()> {
        if self.finished.is_some() {
            return Err(MeterError::Closed);
        }
        if at < self.last_at || at - self.dispatch > MAX {
            return Err(MeterError::Timing);
        }
        Ok(())
    }

    /// Call in order for visible output only. Tool activity and counters
    /// cannot establish time to first visible output.
    pub fn visible(&mut self, at_ms: u64) -> Result<()> {
        self.check(at_ms)?;
        self.first.get_or_insert(at_ms);
        self.last_at = at_ms;
        Ok(())
    }

    /// Apply one complete snapshot. Preserve the original serial on retry.
    /// A stale or duplicate serial returns false without changing any state.
    /// A total without timing replaces current speed with unknown. Only a
    /// continuous chain of sampled output counts can establish the mean.
    pub fn report(&mut self, serial: u64, usage: Usage, window: Option<Window>) -> Result<bool> {
        if self.finished.is_some() {
            return Err(MeterError::Closed);
        }
        if !(1..=MAX).contains(&serial) {
            return Err(MeterError::Report);
        }
        if serial <= self.serial {
            return Ok(false);
        }
        if !usage.valid(&self.turn) {
            return Err(MeterError::Report);
        }
        let output = usage
            .output
            .filter(|v| v.source != Measurement::Estimated)
            .map(|v| v.tokens);
        if let Some(w) = window {
            self.check(w.end_ms)?;
            let after = output.ok_or(MeterError::Report)?;
            if w.start_ms < self.last_end
                || w.end_ms <= w.start_ms
                || w.before < self.output
                || after < w.before
            {
                return Err(MeterError::Timing);
            }
            let ms = w.end_ms - w.start_ms;
            // Disjoint intervals fit inside the validated elapsed time.
            self.active_ms = self
                .active_ms
                .filter(|_| w.before == self.output)
                .map(|sum| sum + ms);
            self.last_end = w.end_ms;
            self.last_at = w.end_ms;
            self.output = after;
            self.sample = Some(Sample {
                tokens: after - w.before,
                ms,
            });
        } else {
            if let Some(after) = output {
                if after < self.output {
                    return Err(MeterError::Report);
                }
                if after != self.output {
                    self.active_ms = None;
                }
                self.output = after;
            }
            self.sample = None;
        }
        self.usage = usage;
        self.serial = serial;
        Ok(true)
    }

    /// Freeze the final readings. Includes pauses after dispatch.
    pub fn finish(&mut self, at_ms: u64) -> Result<()> {
        self.check(at_ms)?;
        self.finished = Some(at_ms);
        Ok(())
    }

    /// Current complete source items. Apply field authorization and the
    /// normal viewer projection before returning anything to a client.
    pub fn items(&self) -> Vec<Item> {
        let mut items = Vec::with_capacity(11);
        let mut push = |key: &str, value, unit: &str, source, scope: &Scope, window_ms| {
            items.push(Item {
                key: key.into(),
                content: Content::Metric {
                    value,
                    unit: unit.into(),
                    source,
                    scope: scope.clone(),
                    window_ms,
                    label: None,
                },
            });
        };
        for (key, count) in self.usage.categories() {
            if let Some(c) = count {
                push(key, c.tokens as f64, "tokens", c.source, &self.turn, None);
            }
        }
        if let Some(c) = &self.usage.cost {
            push("usage.cost", c.value, &c.currency, c.source, &c.scope, None);
        }
        for (key, time) in [
            ("latency.ttft", self.first),
            ("turn.duration", self.finished),
        ] {
            if let Some(at) = time {
                push(
                    key,
                    (at - self.dispatch) as f64,
                    "ms",
                    Measurement::Calculated,
                    &self.turn,
                    None,
                );
            }
        }
        if let Some(sample) = self.sample {
            let mean = self.active_ms.map(|ms| Sample {
                tokens: self.output,
                ms,
            });
            for (key, s) in [("rate.output", Some(sample)), ("rate.average", mean)] {
                if let Some(s) = s {
                    push(
                        key,
                        s.tokens as f64 * 1000.0 / s.ms as f64,
                        "tokens/s",
                        Measurement::Calculated,
                        &self.turn,
                        Some(s.ms),
                    );
                }
            }
        }
        items
    }
}
