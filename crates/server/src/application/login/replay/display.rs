//! Project only the display facts authorized by this recovery
//! transaction. No raw provider frames, account IDs or dispatch details are copied.
use super::{Data, Recovery};
use crate::domain::display::{
    Content, Item, Kind, MAX,
    Measurement::{Calculated, Estimated, Native},
    Scope,
    context::{Category, ContextAccess, ContextReading, ContextUpdate, ContextView, Coverage},
    project,
    usage::{Cost, Count, TurnMeter, Usage},
};

/// A completed Mock turn reports a fixed count and zero cost. Binding
/// totals remain unknown when earlier completed turns lack a reading.
pub(crate) const MOCK_OUTPUT: u64 = 84;
pub(crate) enum Totals {
    Native(Vec<Item>),
    Mock(MockTotals),
}

impl Totals {
    pub fn metrics(&self) -> Option<Vec<Item>> {
        match self {
            Self::Native(items) => project(items.iter()),
            Self::Mock(mock) => mock.metrics(),
        }
    }
}

pub(crate) struct MockTotals {
    pub turn: String,
    pub output: u64,
    pub cumulative: Option<u64>,
}

impl MockTotals {
    fn metrics(&self) -> Option<Vec<Item>> {
        if self.output != MOCK_OUTPUT || self.cumulative.is_some_and(|n| n < self.output || n > MAX)
        {
            return None;
        }
        let mut meter = TurnMeter::dispatch(&self.turn, 0).ok()?;
        meter
            .report(
                1,
                Usage {
                    output: Some(Count {
                        tokens: self.output,
                        source: Native,
                    }),
                    cost: Some(Cost {
                        value: 0.,
                        currency: "USD".into(),
                        scope: Scope::Turn(self.turn.clone()),
                        source: Native,
                    }),
                    ..Usage::default()
                },
                None,
            )
            .ok()?;
        let mut items = meter.items();
        if let Some(n) = self.cumulative {
            items.push(Item {
                key: "usage.output".into(),
                content: Content::Metric {
                    value: n as f64,
                    scope: Scope::Binding,
                    source: Calculated,
                    unit: "tokens".into(),
                    label: None,
                    window_ms: None,
                },
            });
        }
        project(items.iter())
    }
}

pub(crate) enum Reading {
    Extensions(Vec<Item>),
    Window(Option<u64>, Vec<Item>),
    Step(Option<Item>),
    Context(ContextUpdate<'static>, Vec<Item>),
}

pub(crate) struct Frame {
    pub thinking: Option<crate::domain::display::thinking::Reading>,
    progress_command: Option<String>,
    reading_command: Option<String>,
    kinds: Vec<Kind>,
    pub serial: u64,
    pub binding: String,
    pub coverage: Option<Coverage>,
    pub items: Vec<Item>,
}

impl Frame {
    /// Only a negotiated request from the authorized initiator may inspect
    /// this live command. A resumed process cannot reuse an old command.
    pub fn attach_reading(
        &mut self,
        lookup: impl FnOnce(&str) -> Option<(u16, Reading)>,
    ) -> Option<()> {
        if let Some(command) = self.reading_command.take()
            && let Some((revision, reading)) = lookup(&command)
        {
            self.serial = self
                .serial
                .checked_add(u64::from(revision))
                .filter(|s| *s <= MAX)?;
            if let Reading::Extensions(items) = reading {
                self.items.extend(
                    items
                        .into_iter()
                        .filter(|item| self.kinds.contains(&item.kind())),
                );
                self.items = project(self.items.iter())?;
            } else if let Reading::Context(update, extensions) = reading {
                self.items.extend(
                    extensions
                        .into_iter()
                        .filter(|item| self.kinds.contains(&item.kind())),
                );
                let mut view = ContextView::default();
                view.apply(
                    1,
                    update,
                    ContextAccess {
                        used: self.kinds.contains(&Kind::Metric),
                        limit: self.kinds.contains(&Kind::Metric),
                        derived: self.kinds.contains(&Kind::Metric),
                        state: self.kinds.contains(&Kind::Status),
                        ..ContextAccess::default()
                    },
                )
                .ok()?;
                self.items.extend_from_slice(view.items());
                self.items = project(self.items.iter())?;
            } else if let Reading::Step(Some(step)) = reading {
                self.items.push(step);
                self.items = project(self.items.iter())?;
            } else if let Reading::Window(tokens, usage) = reading {
                if !self.kinds.contains(&Kind::Metric) {
                    return Some(());
                }
                self.items.extend(usage);
                let Some(tokens) = tokens else {
                    self.items = project(self.items.iter())?;
                    return Some(());
                };
                let mut view = ContextView::default();
                view.apply(
                    1,
                    ContextUpdate::Reading(ContextReading {
                        used: None,
                        limit: Some(Count {
                            tokens,
                            source: Native,
                        }),
                        aligned: false,
                        complete_partition: false,
                        parts: &[],
                    }),
                    ContextAccess {
                        limit: true,
                        ..ContextAccess::default()
                    },
                )
                .ok()?;
                self.items.extend_from_slice(view.items());
                self.items = project(self.items.iter())?;
            }
        }
        Some(())
    }

    /// Join only to the exact authorized live command. A historical binding
    /// or another process cannot supply a sample for this turn.
    pub fn progress(&mut self, samples: &super::super::playback::Samples) -> Option<()> {
        if let Some(command) = self.progress_command.take()
            && let Some(sample) = samples.current(&command)
        {
            self.serial = self
                .serial
                .checked_add(u64::from(sample))
                .filter(|s| *s <= MAX)?;
            self.items.push(Item {
                key: "ext.mock.progress".into(),
                content: Content::Text {
                    kind: Kind::Progress,
                    text: format!("Mock sample {sample}"),
                },
            });
            self.items = project(self.items.iter())?;
        }
        Some(())
    }
}

impl Recovery {
    pub fn display_serial(&self) -> Option<u64> {
        let serial = self.high.checked_add(self.revision)?.checked_mul(1025)?;
        u64::try_from(serial).ok().filter(|n| (1..=MAX).contains(n))
    }

    /// All observers may see Mock activity. Only the owner sees measurements.
    /// A private widget additionally requires an authenticated active operation.
    pub fn display_frame(
        &self,
        totals: Option<Totals>,
        initiator: Option<String>,
    ) -> Option<Frame> {
        let Data::Snapshot {
            binding,
            archived,
            active,
            shared,
            ..
        } = &self.data
        else {
            return None;
        };
        if !matches!(
            binding.provider,
            "mock" | "rpi" | "claude" | "pi" | "grok" | "agy" | "acp" | "codex"
        ) {
            return None;
        }
        let mut items = Vec::new();
        let mut coverage = None;
        let mut progress_command = None;
        let mut reading_command = None;
        let allowed = |k| self.kinds.contains(&k);
        if !archived
            && !shared
            && allowed(Kind::Metric)
            && !(active.is_some() && matches!(binding.provider, "codex" | "rpi" | "pi"))
            && let Some(totals) = totals
        {
            items.extend(totals.metrics()?);
        }
        if matches!(binding.provider, "codex" | "agy" | "pi" | "rpi" | "acp")
            && !archived
            && !shared
            && (allowed(Kind::Metric)
                || (matches!(binding.provider, "pi" | "rpi")
                    && [Kind::Status, Kind::Badge, Kind::Widget, Kind::Notification]
                        .into_iter()
                        .any(allowed)))
            && active.as_ref().is_some_and(|a| {
                matches!(a.state.as_str(), "running" | "waiting_approval")
                    || (matches!(binding.provider, "pi" | "rpi") && a.state == "waiting_input")
            })
        {
            reading_command = initiator.clone();
        }
        if binding.provider == "mock"
            && !archived
            && active.as_ref().is_some_and(|a| {
                matches!(
                    a.state.as_str(),
                    "running" | "waiting_input" | "waiting_approval"
                )
            })
        {
            if allowed(Kind::Status) {
                items.push(Item {
                    key: "ext.mock.phase".into(),
                    content: Content::Text {
                        kind: Kind::Status,
                        text: "Active".into(),
                    },
                });
            }
            if !shared && let Some(command) = initiator {
                if allowed(Kind::Progress) {
                    progress_command = Some(command)
                }
                if allowed(Kind::Widget) {
                    items.push(Item {
                        key: "ext.mock.note".into(),
                        content: Content::Text {
                            kind: Kind::Widget,
                            text: "Mock workspace\nPrivate turn note".into(),
                        },
                    });
                }
                if allowed(Kind::Metric) {
                    let mut context = ContextView::default();
                    context
                        .apply(
                            1,
                            ContextUpdate::Reading(ContextReading {
                                used: Some(Count {
                                    tokens: 60000,
                                    source: Estimated,
                                }),
                                limit: Some(Count {
                                    tokens: 200000,
                                    source: Native,
                                }),
                                aligned: true,
                                complete_partition: false,
                                parts: &[(
                                    Category::Tools,
                                    Count {
                                        tokens: 8000,
                                        source: Estimated,
                                    },
                                )],
                            }),
                            ContextAccess {
                                used: true,
                                limit: true,
                                derived: true,
                                parts: &[Category::Tools],
                                ..ContextAccess::default()
                            },
                        )
                        .ok()?;
                    coverage = context.coverage();
                    items.extend_from_slice(context.items());
                }
            }
        }
        Some(Frame {
            thinking: None,
            progress_command,
            reading_command,
            kinds: self.kinds.clone(),
            serial: self.display_serial()?,
            binding: binding.binding.clone(),
            coverage,
            items: project(items.iter())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_extension_items_require_the_initiator_and_requested_kind() {
        for (command, kinds, count) in [
            (Some("current"), vec![Kind::Widget], 1),
            (Some("current"), vec![Kind::Metric], 0),
            (None, vec![Kind::Widget], 0),
        ] {
            let mut frame = Frame {
                thinking: None,
                progress_command: None,
                reading_command: command.map(str::to_owned),
                kinds,
                serial: 1025,
                binding: "b".into(),
                coverage: None,
                items: vec![],
            };
            frame
                .attach_reading(|id| {
                    assert_eq!(id, "current");
                    let item = Item {
                        key: "ext.pi.widget.0".into(),
                        content: Content::Text {
                            kind: Kind::Widget,
                            text: "Check".into(),
                        },
                    };
                    Some((3, Reading::Context(ContextUpdate::Unavailable, vec![item])))
                })
                .unwrap();
            assert_eq!(frame.items.len(), count);
            assert_eq!(frame.serial, if command.is_some() { 1028 } else { 1025 });
        }
    }
}
