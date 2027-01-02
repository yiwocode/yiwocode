//! Host observations for the verified native thread, never a billing delta.
use super::{Codex, CodexError, Phase, Result, Value};
use crate::domain::display::{Content, Item, Measurement, Scope};
use yiwocode_protocol::capabilities::Offer;

const COUNTERS: [(&str, &str); 6] = [
    ("inputTokens", "usage.input"),
    ("outputTokens", "usage.output"),
    ("reasoningOutputTokens", "usage.reasoning"),
    ("cachedInputTokens", "usage.cache_read"),
    ("totalTokens", "usage.total"),
    ("cacheWriteInputTokens", "usage.cache_write"),
];

impl Codex {
    /// The only supported approval decision is decline. Intersect with
    /// current authorizations and each request's options before dispatch.
    pub fn capabilities(&self) -> Offer {
        if !matches!(self.phase, Phase::Ready | Phase::Starting | Phase::Active) {
            return Offer::support(&[], &[]);
        }
        let mut available = vec!["resume", "stream"];
        if self.can_decline() {
            available.push("approval");
        }
        if !self.usage.is_empty() {
            available.extend(["usage", "display"]);
        }
        Offer::support(&available, &["interrupt", "history", "nativeCommands"])
    }

    /// A replacement, scoped to the binding owning this exact thread.
    /// Authorize before projecting. Closing the handle discards all readings.
    pub fn thread_usage(&self) -> &[Item] {
        &self.usage
    }

    pub(super) fn update_usage(&mut self, usage: &Value) -> Result<()> {
        // The latest model request is not necessarily the whole turn.
        // Never add last to total or sum overlapping token categories.
        let mut replacement = Vec::with_capacity(COUNTERS.len());
        for (name, key) in COUNTERS {
            for group in ["last", "total"] {
                let Some(raw) = usage[group].get(name) else {
                    if name == "cacheWriteInputTokens" {
                        continue;
                    }
                    return Err(CodexError::Protocol);
                };
                let value = raw
                    .as_u64()
                    .filter(|&n| n <= crate::domain::display::MAX)
                    .ok_or(CodexError::Protocol)? as f64;
                if group == "total" {
                    if self.usage.iter().any(|old| old.key == key &&
                        matches!(old.content, Content::Metric {value: before,..} if before > value)) {
                        return Err(CodexError::Protocol);
                    }
                    replacement.push(Item {
                        key: key.into(),
                        content: Content::Metric {
                            value,
                            unit: "tokens".into(),
                            scope: Scope::Binding,
                            source: Measurement::Native,
                            window_ms: None,
                            label: None,
                        },
                    });
                }
            }
        }
        self.usage = replacement;
        Ok(())
    }
}
