//! Optional v1 projections for one authorized display snapshot. These types
//! are deliberately separate from durable message and replay events.
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// Negotiated independently of metrics, generic status and model settings.
pub const THINKING: &str = "thinking";
/// Maximum UTF-8 bytes of visible thinking for one turn.
pub const THINKING_BYTES: usize = 65536;

/// The observed activity source is independent of the available text.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingStatus {
    /// A receiver explicitly opened a thinking block.
    Active,
    /// The receiver closed its last active thinking block.
    Ended,
    /// Only visible deltas indicate activity. No boundary was reported.
    Receiving,
    /// No current activity, including a turn that stopped without an end.
    Idle,
}

/// Complete replacement within the enclosing session, binding and epoch.
/// Never log, forward, interpret or append this projection to messages.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Thinking {
    /// The latest authorized turn.
    pub turn_id: String,
    /// Per-turn projection revision, unrelated to the event cursor.
    pub revision: u64,
    /// Native status, inferred activity or inactivity.
    pub status: ThinkingStatus,
    /// Visible plain text only. Empty is valid, including for status-only sources.
    pub text: String,
    /// Part of the output was withheld or exceeded the display budget.
    pub limited: bool,
}

impl Drop for Thinking {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

impl Thinking {
    /// Validate wire bounds before rendering. The caller checks authorization,
    /// the enclosing frame and the local policy for untrusted text separately.
    pub fn valid(&self) -> bool {
        self.turn_id.len() == 32
            && self
                .turn_id
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            && (1..=crate::value::MAX_SAFE_INTEGER).contains(&self.revision)
            && self.text.len() <= THINKING_BYTES
    }

    /// Both sources can show activity, but only Active reports a native start.
    pub fn active(&self) -> bool {
        matches!(
            self.status,
            ThinkingStatus::Active | ThinkingStatus::Receiving
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn optional_thinking_keeps_native_and_inferred_activity_distinct() {
        for status in ["active", "ended", "receiving", "idle"] {
            for text in ["", "Example"] {
                let wire = json!({"turnId":"a".repeat(32),"revision":1,"status":status,"limited":false,"text":text});
                let view: Thinking = from_value(wire.clone()).unwrap();
                assert!(view.valid());
                assert_eq!(view.active(), matches!(status, "active" | "receiving"));
                assert_eq!(to_value(view).unwrap(), wire);
                for (field, invalid) in [
                    ("turnId", json!("")),
                    ("revision", json!(0)),
                    ("revision", json!(crate::value::MAX_SAFE_INTEGER + 1)),
                    ("limited", json!("yes")),
                    ("status", json!("running")),
                    ("text", json!("界".repeat(22000))),
                    ("raw", json!("hidden")),
                ] {
                    let mut bad = wire.clone();
                    bad[field] = invalid;
                    assert!(!from_value::<Thinking>(bad).is_ok_and(|v| v.valid()));
                }
            }
        }
    }
}
