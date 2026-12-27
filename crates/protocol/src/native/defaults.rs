//! Next-turn host settings. These observations never authorize a write to
//! shared configuration or change a running turn.
use serde::{Deserialize, Serialize};

/// Consumption of pending native inputs of one kind.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryMode {
    /// Consume one message per step.
    OneAtATime,
    /// Consume all available messages together.
    All,
}

/// Settings selected by the host for an ordinary Pi turn.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TurnDefaults {
    /// Allow retry of eligible requests before visible output.
    pub retry: bool,
    /// Allow automatic compaction after the turn is correlated.
    pub auto_compact: bool,
    /// How Pi drains steering messages.
    pub steer: DeliveryMode,
    /// How Pi drains follow-up messages.
    pub follow_up: DeliveryMode,
    /// Explicit host selections only. Registration is checked during the turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_tools: Vec<String>,
}

impl TurnDefaults {
    /// Limit this view to public tool identifiers.
    pub fn valid(&self) -> bool {
        self.host_tools.len() <= 64
            && self.host_tools.iter().enumerate().all(|(i, n)| {
                (1..=128).contains(&n.len())
                    && n.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    && !self.host_tools[..i].contains(n)
            })
    }
}
