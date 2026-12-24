//! Bounded display data and identity rules, independent of wire encodings.
pub(crate) mod context;
pub(crate) mod thinking;
pub(crate) mod usage;
use super::handoff::eligible;
use std::collections::HashSet;

pub(crate) const MAX: u64 = 9_007_199_254_740_991;

/// A display type allowed by the device, adapter and current policy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Metric,
    Status,
    Badge,
    Widget,
    Panel,
    Progress,
    Notification,
    Thinking,
}
impl Kind {
    /// All v1 types. Use only when the negotiated intersection is complete.
    pub const ALL: &'static [Self] = &[
        Self::Metric,
        Self::Status,
        Self::Badge,
        Self::Widget,
        Self::Panel,
        Self::Progress,
        Self::Notification,
        Self::Thinking,
    ];
}

/// A turn identifier participates in identity only for per-turn metrics.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Turn(String),
    Binding,
    Session,
}

/// Measurement provenance. An adapter estimate is still estimated.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Measurement {
    Native,
    Calculated,
    Estimated,
}

/// Untrusted display content. These values never grant an action.
#[derive(Clone, PartialEq)]
pub enum Content {
    Text {
        kind: Kind,
        text: String,
    },
    Metric {
        value: f64,
        unit: String,
        scope: Scope,
        source: Measurement,
        window_ms: Option<u64>,
        label: Option<String>,
    },
}

/// Complete item before projection. Text items have implicit binding scope.
#[derive(Clone, PartialEq)]
pub struct Item {
    pub key: String,
    pub content: Content,
}

fn valid_text(s: &str, max: usize) -> bool {
    s.len() <= max * 4 && s.chars().count() <= max && eligible(s)
}
fn valid_turn(id: &str) -> bool {
    id.len() <= 128
        && eligible(id)
        && id
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
}
impl Item {
    pub(crate) fn kind(&self) -> Kind {
        match &self.content {
            Content::Metric { .. } => Kind::Metric,
            Content::Text { kind, .. } => *kind,
        }
    }
    fn scope(&self) -> &Scope {
        match &self.content {
            Content::Metric { scope, .. } => scope,
            Content::Text { .. } => &Scope::Binding,
        }
    }
    pub(crate) fn checked_size(&self) -> Option<usize> {
        let key = &self.key;
        if key.len() > 128
            || !key.as_bytes().first()?.is_ascii_lowercase()
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
            || !eligible(key)
        {
            return None;
        }
        let ext = key
            .strip_prefix("ext.")
            .and_then(|s| s.split_once('.'))
            .is_some_and(|(ns, name)| !ns.is_empty() && !name.is_empty());
        let size = match &self.content {
            Content::Text {
                kind: Kind::Status,
                text,
            } if key == "context.state" && text == "compressing" => text.len(),
            Content::Text { kind, text }
                if !matches!(kind, Kind::Metric | Kind::Thinking)
                    && ext
                    && valid_text(text, 4096) =>
            {
                text.len()
            }
            Content::Metric {
                value,
                unit,
                scope,
                window_ms,
                label,
                ..
            } if (ext
                || ["usage.", "context.", "rate.", "latency.", "turn."]
                    .iter()
                    .any(|p| key.starts_with(p)))
                && value.is_finite()
                && valid_text(unit, 32)
                && window_ms.is_none_or(|v| (1..=MAX).contains(&v))
                && label.as_deref().is_none_or(|s| valid_text(s, 4096)) =>
            {
                let turn = match scope {
                    Scope::Turn(id) if valid_turn(id) => id.len(),
                    Scope::Turn(_) => return None,
                    _ => 0,
                };
                unit.len() + turn + label.as_ref().map_or(0, String::len)
            }
            _ => return None,
        };
        Some(size + key.len())
    }
}

/// A full replacement. Apply all limits and collisions to visible items only.
pub(crate) fn project<'a>(items: impl Iterator<Item = &'a Item>) -> Option<Vec<Item>> {
    let mut seen = HashSet::new();
    let mut bytes = 0;
    let mut visible = Vec::new();
    for item in items {
        bytes += item.checked_size()?;
        if bytes > 64 * 1024 || visible.len() >= 128 || !seen.insert((&item.key, item.scope())) {
            return None;
        }
        visible.push(item.clone());
    }
    Some(visible)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status(n: usize, text: &str) -> Item {
        Item {
            key: format!("ext.fixture.{n}"),
            content: Content::Text {
                kind: Kind::Status,
                text: text.into(),
            },
        }
    }
    #[test]
    fn display_limits_preserve_the_whole_view() {
        let v: Vec<_> = (0..129).map(|n| status(n, "ready")).collect();
        assert_eq!(project(v[..128].iter()).unwrap().len(), 128);
        assert!(project(v.iter()).is_none());
        let v: Vec<_> = (0..16).map(|n| status(n, &"x".repeat(4096))).collect();
        assert!(project(v.iter()).is_none());
        for text in [
            "password: marker",
            "\u{1b}",
            "\u{202e}",
            "",
            &"x".repeat(4097),
        ] {
            assert!(project([status(1, text)].iter()).is_none());
        }
        let mut item = status(0, "valid");
        item.key = "usage.cost".into();
        assert!(project([item].iter()).is_none());
    }
}
