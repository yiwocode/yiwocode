//! Allowlisted usage facts. Elapsed rates are transient and never serialized with completion totals.
use crate::domain::display::{
    Content, Item, MAX,
    Measurement::Native,
    Scope, project,
    usage::{TurnMeter, Usage},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum NativeTotals {
    Agy {
        input: Option<u64>,
        output: Option<u64>,
        reasoning: Option<u64>,
        cache_read: Option<u64>,
        total: Option<u64>,
    },
    Claude {
        input: Option<u64>,
        output: Option<u64>,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
    },
    Grok {
        input: Option<u64>,
        output: Option<u64>,
        reasoning: Option<u64>,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
        total: Option<u64>,
    },
    Pi {
        input: u64,
        output: u64,
    },
    Rpi {
        #[serde(skip_serializing_if = "Option::is_none")]
        window: Option<[u64; 2]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_read: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_write: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total: Option<u64>,
        input: Option<u64>,
        output: Option<u64>,
    },
    Codex {
        input: u64,
        output: u64,
        reasoning: u64,
        cache_read: u64,
        cache_write: Option<u64>,
        total: u64,
    },
}

impl NativeTotals {
    pub(crate) fn grok(report: Usage) -> Self {
        Self::Grok {
            input: report.input.map(|c| c.tokens),
            output: report.output.map(|c| c.tokens),
            reasoning: report.reasoning.map(|c| c.tokens),
            cache_read: report.cache_read.map(|c| c.tokens),
            cache_write: report.cache_write.map(|c| c.tokens),
            total: report.total.map(|c| c.tokens),
        }
    }
    pub(crate) fn claude(report: Usage) -> Self {
        Self::Claude {
            input: report.input.map(|c| c.tokens),
            output: report.output.map(|c| c.tokens),
            cache_read: report.cache_read.map(|c| c.tokens),
            cache_write: report.cache_write.map(|c| c.tokens),
        }
    }

    pub(crate) fn rpi(report: Usage) -> Option<Self> {
        let input = report.input.map(|c| c.tokens);
        let output = report.output.map(|c| c.tokens);
        let cache_read = report.cache_read.map(|c| c.tokens);
        let cache_write = report.cache_write.map(|c| c.tokens);
        let total = report.total.map(|c| c.tokens);
        [input, output, cache_read, cache_write, total]
            .iter()
            .any(Option::is_some)
            .then_some(Self::Rpi {
                window: None,
                input,
                output,
                cache_read,
                cache_write,
                total,
            })
    }

    /// Copy the adapter's verified thread snapshot before it closes.
    pub(crate) fn codex(items: &[Item]) -> Option<Self> {
        let counter = |key: &str| {
            let Content::Metric {
                value,
                scope: Scope::Binding,
                source: Native,
                ..
            } = items.iter().find(|i| i.key == key)?.content
            else {
                return None;
            };
            ((0.0..=MAX as f64).contains(&value) && value.fract() == 0.).then_some(value as u64)
        };
        Some(Self::Codex {
            input: counter("usage.input")?,
            output: counter("usage.output")?,
            reasoning: counter("usage.reasoning")?,
            cache_read: counter("usage.cache_read")?,
            cache_write: counter("usage.cache_write"),
            total: counter("usage.total")?,
        })
    }

    /// Only for an idle snapshot of the latest matching completed turn.
    /// Historical usage never includes these transient window measurements.
    pub(crate) fn window(&self, provider: &str) -> Vec<Item> {
        use crate::domain::display::context::{
            ContextAccess, ContextReading, ContextUpdate, ContextView,
        };
        let (
            "rpi",
            Self::Rpi {
                window: Some([used, limit]),
                ..
            },
        ) = (provider, self)
        else {
            return vec![];
        };
        let count = |tokens| {
            Some(crate::domain::display::usage::Count {
                tokens,
                source: Native,
            })
        };
        let mut view = ContextView::default();
        if view
            .apply(
                1,
                ContextUpdate::Reading(ContextReading {
                    used: count(*used),
                    limit: count(*limit),
                    aligned: true,
                    complete_partition: false,
                    parts: &[],
                }),
                ContextAccess {
                    used: true,
                    limit: true,
                    derived: true,
                    ..ContextAccess::default()
                },
            )
            .is_err()
        {
            return vec![];
        }
        view.items().to_vec()
    }

    pub(crate) fn metrics(self, provider: &str, turn: &str) -> Option<Vec<Item>> {
        let items = match (provider, self) {
            (
                "grok",
                Self::Grok {
                    input,
                    output,
                    cache_read,
                    cache_write,
                    reasoning,
                    total,
                },
            ) => {
                let mut meter = TurnMeter::dispatch(turn, 0).ok()?;
                let count = |tokens| crate::domain::display::usage::Count {
                    tokens,
                    source: Native,
                };
                meter
                    .report(
                        1,
                        Usage {
                            cost: None,
                            input: input.map(count),
                            output: output.map(count),
                            cache_read: cache_read.map(count),
                            cache_write: cache_write.map(count),
                            reasoning: reasoning.map(count),
                            total: total.map(count),
                        },
                        None,
                    )
                    .ok()?;
                meter.items()
            }
            (
                "claude",
                Self::Claude {
                    input,
                    output,
                    cache_read,
                    cache_write,
                },
            ) => {
                let mut meter = TurnMeter::dispatch(turn, 0).ok()?;
                let count = |tokens| crate::domain::display::usage::Count {
                    tokens,
                    source: Native,
                };
                meter
                    .report(
                        1,
                        Usage {
                            input: input.map(count),
                            output: output.map(count),
                            cache_read: cache_read.map(count),
                            cache_write: cache_write.map(count),
                            ..Usage::default()
                        },
                        None,
                    )
                    .ok()?;
                meter.items()
            }
            ("pi", Self::Pi { input, output }) => {
                let mut meter = TurnMeter::dispatch(turn, 0).ok()?;
                let count = |tokens| {
                    Some(crate::domain::display::usage::Count {
                        tokens,
                        source: Native,
                    })
                };
                meter
                    .report(
                        1,
                        Usage {
                            input: count(input),
                            output: count(output),
                            ..Usage::default()
                        },
                        None,
                    )
                    .ok()?;
                meter.items()
            }
            (
                "rpi",
                Self::Rpi {
                    window: _,
                    input,
                    output,
                    cache_read,
                    cache_write,
                    total,
                },
            ) => {
                let mut meter = TurnMeter::dispatch(turn, 0).ok()?;
                let count = |tokens| crate::domain::display::usage::Count {
                    tokens,
                    source: Native,
                };
                meter
                    .report(
                        1,
                        Usage {
                            input: input.map(count),
                            output: output.map(count),
                            cache_read: cache_read.map(count),
                            cache_write: cache_write.map(count),
                            total: total.map(count),
                            ..Usage::default()
                        },
                        None,
                    )
                    .ok()?;
                meter.items()
            }
            (
                "codex",
                Self::Codex {
                    input,
                    output,
                    reasoning,
                    cache_read,
                    cache_write,
                    total,
                },
            ) => binding_items([
                Some(input),
                Some(output),
                Some(reasoning),
                Some(cache_read),
                cache_write,
                Some(total),
            ])?,
            (
                "agy",
                Self::Agy {
                    input,
                    output,
                    reasoning,
                    cache_read,
                    total,
                },
            ) => binding_items([input, output, reasoning, cache_read, None, total])?,
            _ => return None,
        };
        if items.is_empty() {
            return None;
        }
        project(items.iter())
    }
}

fn binding_items(counts: [Option<u64>; 6]) -> Option<Vec<Item>> {
    let mut items = Vec::new();
    for (key, tokens) in [
        "usage.input",
        "usage.output",
        "usage.reasoning",
        "usage.cache_read",
        "usage.cache_write",
        "usage.total",
    ]
    .into_iter()
    .zip(counts)
    {
        let Some(value) = tokens else { continue };
        if value > MAX {
            return None;
        }
        items.push(Item {
            key: key.into(),
            content: Content::Metric {
                value: value as f64,
                unit: "tokens".into(),
                source: Native,
                scope: Scope::Binding,
                window_ms: None,
                label: None,
            },
        });
    }
    Some(items)
}

/// A sampled output rate including waits, never a generation-only speed.
/// A binding needs its own first observation, never an assumed zero.
#[derive(Default)]
pub(crate) struct ElapsedRate {
    previous: Option<(std::time::Instant, u64)>,
    sample: Option<(f64, u64)>,
}

impl ElapsedRate {
    pub(crate) fn observe(&mut self, output: Option<u64>, now: std::time::Instant) {
        let previous = self.previous;
        self.previous = output.filter(|n| *n <= MAX).map(|n| (now, n));
        self.sample = previous.and_then(|(start, before)| {
            let delta = self.previous?.1.checked_sub(before)?;
            let ms = u64::try_from(now.checked_duration_since(start)?.as_millis()).ok()?;
            (1..=MAX)
                .contains(&ms)
                .then(|| (delta as f64 * 1000. / ms as f64, ms))
        });
    }

    pub(crate) fn append(&self, items: &mut Vec<Item>, scope: Scope) {
        if let Some((value, ms)) = self.sample {
            items.push(Item {
                key: "rate.elapsed".into(),
                content: Content::Metric {
                    value,
                    unit: "tokens/s".into(),
                    scope,
                    source: crate::domain::display::Measurement::Calculated,
                    window_ms: Some(ms),
                    label: None,
                },
            });
        }
    }
}

#[test]
fn elapsed_rate_requires_aligned_samples_and_resets_on_missing_data() {
    let start = std::time::Instant::now();
    let later = start + std::time::Duration::from_millis(500);
    let mut rate = ElapsedRate::default();
    rate.observe(Some(200), start);
    assert_eq!(rate.sample, None);
    rate.observe(Some(210), later);
    assert_eq!(rate.sample, Some((20., 500)));
    rate.observe(None, later);
    rate.observe(Some(300), later);
    assert_eq!(rate.sample, None);
    rate.observe(Some(310), later);
    assert_eq!(rate.sample, None);
}
