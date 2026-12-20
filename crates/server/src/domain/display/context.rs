//! Context occupancy is independent of cumulative token consumption.
//! No input for content, labels, paths, plugin identifiers or raw prompts.
use super::{Content, Item, Kind, MAX, Measurement, Scope, usage::Count};

#[cfg(test)]
mod tests;

/// Only explicitly mapped aggregate categories can reach the view.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Category {
    System,
    Tools,
    Skills,
    User,
    Assistant,
    Results,
    Attachments,
}
impl Category {
    fn key(self) -> &'static str {
        match self {
            Self::System => "context.part.system",
            Self::Tools => "context.part.tools",
            Self::Skills => "context.part.skills",
            Self::User => "context.part.user",
            Self::Assistant => "context.part.assistant",
            Self::Results => "context.part.results",
            Self::Attachments => "context.part.attachments",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Partial,
    Complete,
}

/// Allowed fields for this viewer, supplied by the trusted coordinator.
/// A visible aggregate must have its own authorization independent of parts.
#[derive(Default)]
pub struct ContextAccess<'a> {
    pub used: bool,
    pub limit: bool,
    pub derived: bool,
    pub state: bool,
    pub parts: &'a [Category],
}

/// Complete current snapshot. Use aligned only for the same measurement
/// basis and snapshot. Complete partition requires independent evidence of
/// disjoint and exhaustive categories, even if their counts happen to add up.
pub struct ContextReading<'a> {
    pub used: Option<Count>,
    pub limit: Option<Count>,
    pub aligned: bool,
    pub complete_partition: bool,
    pub parts: &'a [(Category, Count)],
}

pub enum ContextUpdate<'a> {
    Compressing,
    Unavailable,
    Reading(ContextReading<'a>),
}

#[derive(Debug, thiserror::Error)]
#[error("invalid context reading")]
pub struct ContextError;

/// One viewer in one binding, process and authorization generation.
/// Drop on any change of context or authority. Authorize again before send.
#[derive(Default)]
pub struct ContextView {
    serial: u64,
    items: Vec<Item>,
    coverage: Option<Coverage>,
}

impl ContextView {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Only valid with the entire corresponding set of authorized metrics.
    pub fn coverage(&self) -> Option<Coverage> {
        self.coverage
    }

    /// The trusted host assigns increasing serials at source capture.
    /// Old callbacks return false. A malformed new reading clears the view.
    pub fn apply(
        &mut self,
        serial: u64,
        update: ContextUpdate<'_>,
        access: ContextAccess<'_>,
    ) -> Result<bool, ContextError> {
        if !(1..=MAX).contains(&serial) {
            return Err(ContextError);
        }
        if serial <= self.serial {
            return Ok(false);
        }
        self.serial = serial;
        self.items.clear();
        self.coverage = None;
        match update {
            ContextUpdate::Compressing if access.state => self.items.push(Item {
                key: "context.state".into(),
                content: Content::Text {
                    kind: Kind::Status,
                    text: "compressing".into(),
                },
            }),
            ContextUpdate::Compressing | ContextUpdate::Unavailable => (),
            ContextUpdate::Reading(r) => self.read(r, access)?,
        }
        Ok(true)
    }

    fn read(
        &mut self,
        r: ContextReading<'_>,
        access: ContextAccess<'_>,
    ) -> Result<(), ContextError> {
        if r.parts.len() > 128 || access.parts.len() > 128 {
            return Err(ContextError);
        }
        let used = r.used.filter(|_| access.used);
        let limit = r.limit.filter(|_| access.limit);
        let mut visible = Vec::new();
        let mut sum = 0;
        for &(category, count) in r.parts {
            if !access.parts.contains(&category) {
                continue;
            }
            if count.tokens > MAX || visible.iter().any(|(k, _)| *k == category) {
                return Err(ContextError);
            }
            // 128 safe integers fit in u64.
            sum += count.tokens;
            visible.push((category, count));
        }
        if [used, limit].into_iter().flatten().any(|c| c.tokens > MAX) {
            return Err(ContextError);
        }
        if !visible.is_empty() {
            self.coverage = Some(
                if r.aligned
                    && r.complete_partition
                    && visible.len() == r.parts.len()
                    && used.is_some_and(|c| c.tokens == sum)
                {
                    Coverage::Complete
                } else {
                    Coverage::Partial
                },
            );
        }
        for (key, count) in [("context.used", used), ("context.limit", limit)] {
            if let Some(c) = count {
                self.metric(key, c.tokens as f64, "tokens", c.source)
            }
        }
        if let (Some(u), Some(l)) = (used, limit)
            && access.derived
            && r.aligned
            && l.tokens > 0
            && u.tokens <= l.tokens
        {
            let source = if [u.source, l.source].contains(&Measurement::Estimated) {
                Measurement::Estimated
            } else {
                Measurement::Calculated
            };
            self.metric(
                "context.remaining",
                (l.tokens - u.tokens) as f64,
                "tokens",
                source,
            );
            self.metric(
                "context.percent",
                u.tokens as f64 / l.tokens as f64 * 100.0,
                "%",
                source,
            );
        }
        for (category, count) in visible {
            self.metric(category.key(), count.tokens as f64, "tokens", count.source);
        }
        Ok(())
    }

    fn metric(&mut self, key: &str, value: f64, unit: &str, source: Measurement) {
        self.items.push(Item {
            key: key.into(),
            content: Content::Metric {
                value,
                unit: unit.into(),
                source,
                scope: Scope::Binding,
                window_ms: None,
                label: None,
            },
        });
    }
}
