//! Ordered, non-persistent selection for a single native recipient.
use serde::{Deserialize, Serialize};

/// A model and its native reasoning cycle.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// Model ID in the negotiated catalog.
    pub id: String,
    /// Levels in forward order, each exactly once.
    pub efforts: Vec<String>,
}

/// The first row is the session target. Endpoints are checked by the host.
pub fn valid(rows: &[Choice], current: &str) -> bool {
    let source = super::provider_model(current).map(|(service, _)| service);
    rows.len() <= 512
        && rows.first().is_some_and(|r| r.id == current)
        && rows.iter().enumerate().all(|(i, row)| {
            (match source {
                Some(service) => super::provider_model(&row.id).is_some_and(|(s, _)| s == service),
                None => !current.contains('/') && super::model_id(&row.id) && !row.id.contains('/'),
            }) && !rows[..i].iter().any(|r| r.id == row.id)
                && (1..=64).contains(&row.efforts.len())
                && row.efforts.iter().enumerate().all(|(j, e)| {
                    (1..=32).contains(&e.len())
                        && !e.starts_with('-')
                        && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && !row.efforts[..j].contains(e)
                })
        })
}

#[test]
fn a_native_cycle_starts_at_the_binding_and_visits_each_choice_once() {
    let row = |id: &str| Choice {
        id: id.into(),
        efforts: vec!["low".into(), "high".into()],
    };
    let current = "local/first";
    assert!(valid(&[row(current), row("local/second")], current));
    assert!(valid(&[row("first"), row("second")], "first"));
    for id in ["local/first", "other/second", "local/-bad"] {
        assert!(!valid(&[row(current), row(id)], current));
    }
    assert!(!valid(&[row("local/second"), row(current)], current));
    let mut duplicate = row(current);
    duplicate.efforts.push("low".into());
    assert!(!valid(&[duplicate], current));
}
