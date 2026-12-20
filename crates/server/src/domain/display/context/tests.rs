use super::super::project;
use super::*;
use Category::{Attachments, System, Tools};
use Measurement::{Calculated, Estimated, Native};

fn count(tokens: u64, source: Measurement) -> Count {
    Count { tokens, source }
}
fn access() -> ContextAccess<'static> {
    ContextAccess {
        used: true,
        limit: true,
        derived: true,
        state: true,
        parts: &[System, Tools, Attachments],
    }
}
fn reading(parts: &[(Category, Count)]) -> ContextReading<'_> {
    ContextReading {
        used: Some(count(60000, Estimated)),
        limit: Some(count(200000, Native)),
        aligned: true,
        complete_partition: false,
        parts,
    }
}

fn verify(view: &ContextView, key: &str, value: f64, unit: &str, source: Measurement) {
    let item = view.items().iter().find(|i| i.key == key).unwrap();
    assert!(
        item.content
            == Content::Metric {
                value,
                unit: unit.into(),
                source,
                scope: Scope::Binding,
                window_ms: None,
                label: None
            },
        "{key}"
    );
}

#[test]
fn partial_context_compression_clear_and_recovery() {
    let mut v = ContextView::default();
    let parts = [(Tools, count(8000, Estimated))];
    let sample = || ContextUpdate::Reading(reading(&parts));
    assert!(v.apply(1, sample(), access()).unwrap());
    assert_eq!(v.coverage(), Some(Coverage::Partial));
    assert_eq!(v.items().len(), 5);
    verify(&v, "context.used", 60000., "tokens", Estimated);
    verify(&v, "context.limit", 200000., "tokens", Native);
    verify(&v, "context.percent", 30., "%", Estimated);
    verify(&v, "context.remaining", 140000., "tokens", Estimated);
    verify(&v, "context.part.tools", 8000., "tokens", Estimated);
    assert!(project(v.items().iter()).unwrap() == v.items());
    v.apply(2, ContextUpdate::Compressing, access()).unwrap();
    assert_eq!(v.coverage(), None);
    assert!(
        v.items()
            == [Item {
                key: "context.state".into(),
                content: Content::Text {
                    kind: Kind::Status,
                    text: "compressing".into()
                }
            }]
    );
    assert!(project(v.items().iter()).unwrap() == v.items());
    v.apply(3, ContextUpdate::Unavailable, access()).unwrap();
    assert!(!v.apply(1, sample(), access()).unwrap());
    assert!(v.items().is_empty() && v.coverage().is_none());
    v.apply(4, sample(), access()).unwrap();
    verify(&v, "context.remaining", 140000., "tokens", Estimated);
}

#[test]
fn complete_requires_visible_partition_and_agreement() {
    let mut v = ContextView::default();
    let parts = [
        (Tools, count(8000, Estimated)),
        (System, count(50000, Estimated)),
        (Attachments, count(2000, Native)),
    ];
    let make = || ContextReading {
        complete_partition: true,
        ..reading(&parts)
    };
    v.apply(1, ContextUpdate::Reading(make()), access())
        .unwrap();
    assert_eq!(v.coverage(), Some(Coverage::Complete));
    let partial = ContextAccess {
        parts: &[Tools],
        used: false,
        ..access()
    };
    v.apply(2, ContextUpdate::Reading(make()), partial).unwrap();
    assert_eq!(v.coverage(), Some(Coverage::Partial));
    assert_eq!(v.items().len(), 2);
    verify(&v, "context.part.tools", 8000., "tokens", Estimated);
    verify(&v, "context.limit", 200000., "tokens", Native);
    let filtered = ContextAccess {
        parts: &[Tools],
        ..access()
    };
    v.apply(3, ContextUpdate::Reading(make()), filtered)
        .unwrap();
    assert_eq!(v.coverage(), Some(Coverage::Partial));
    assert!(
        !v.items()
            .iter()
            .any(|i| i.key.ends_with("system") || i.key.ends_with("attachments"))
    );
    let mismatch = ContextReading {
        used: Some(count(59999, Estimated)),
        ..make()
    };
    v.apply(4, ContextUpdate::Reading(mismatch), access())
        .unwrap();
    assert_eq!(v.coverage(), Some(Coverage::Partial));
    v.apply(5, ContextUpdate::Reading(reading(&parts)), access())
        .unwrap();
    assert_eq!(v.coverage(), Some(Coverage::Partial));
}

#[test]
fn zero_unknown_and_incompatible_are_distinct() {
    let mut v = ContextView::default();
    let zero = || ContextReading {
        used: Some(count(0, Native)),
        ..reading(&[])
    };
    v.apply(1, ContextUpdate::Reading(zero()), access())
        .unwrap();
    verify(&v, "context.percent", 0., "%", Calculated);
    verify(&v, "context.remaining", 200000., "tokens", Calculated);
    assert_eq!(v.coverage(), None);
    let nil = ContextReading {
        limit: Some(count(0, Native)),
        ..zero()
    };
    v.apply(2, ContextUpdate::Reading(nil), access()).unwrap();
    assert_eq!(v.items().len(), 2);
    verify(&v, "context.limit", 0., "tokens", Native);
    let unknown = ContextReading {
        used: None,
        ..zero()
    };
    v.apply(3, ContextUpdate::Reading(unknown), access())
        .unwrap();
    assert_eq!(v.items().len(), 1);
    let unpaired = ContextReading {
        aligned: false,
        ..zero()
    };
    v.apply(4, ContextUpdate::Reading(unpaired), access())
        .unwrap();
    assert_eq!(v.items().len(), 2);
    let too_big = ContextReading {
        used: Some(count(200001, Native)),
        ..zero()
    };
    v.apply(5, ContextUpdate::Reading(too_big), access())
        .unwrap();
    assert_eq!(v.items().len(), 2);
    v.apply(
        6,
        ContextUpdate::Reading(zero()),
        ContextAccess {
            derived: false,
            ..access()
        },
    )
    .unwrap();
    assert_eq!(v.items().len(), 2);
}

#[test]
fn filter_before_validation_and_clear_on_bad_authorized_data() {
    let mut v = ContextView::default();
    let parts = [
        (System, count(MAX + 1, Native)),
        (System, count(10, Native)),
        (Tools, count(0, Estimated)),
    ];
    let restricted = ContextAccess {
        parts: &[Tools],
        ..ContextAccess::default()
    };
    let sample = || ContextUpdate::Reading(reading(&parts));
    v.apply(1, sample(), restricted).unwrap();
    assert_eq!(v.items().len(), 1);
    verify(&v, "context.part.tools", 0., "tokens", Estimated);
    let duplicate = [(Tools, count(1, Native)); 2];
    assert!(
        v.apply(2, ContextUpdate::Reading(reading(&duplicate)), access())
            .is_err()
    );
    assert!(v.items().is_empty() && v.coverage().is_none());
    assert!(!v.apply(1, sample(), access()).unwrap());
    assert!(v.apply(3, sample(), access()).is_err());
    v.apply(4, ContextUpdate::Compressing, ContextAccess::default())
        .unwrap();
    assert!(v.items().is_empty());
    let fake = Item {
        key: "context.state".into(),
        content: Content::Text {
            kind: Kind::Status,
            text: "hidden prompt marker".into(),
        },
    };
    assert!(project([fake].iter()).is_none());
}

#[test]
fn context_replacement_never_replaces_turn_totals() {
    use crate::display::{TurnMeter, Usage};
    let mut meter = TurnMeter::dispatch("turn_1", 0).unwrap();
    meter
        .report(
            1,
            Usage {
                total: Some(count(500000, Native)),
                ..Usage::default()
            },
            None,
        )
        .unwrap();
    let totals = meter.items();
    let mut v = ContextView::default();
    v.apply(1, ContextUpdate::Reading(reading(&[])), access())
        .unwrap();
    let frame = project(totals.iter().chain(v.items())).unwrap();
    assert_eq!(frame.len(), 5);
    verify(&v, "context.used", 60000., "tokens", Estimated);
    v.apply(2, ContextUpdate::Unavailable, access()).unwrap();
    assert!(project(totals.iter().chain(v.items())).unwrap() == totals);
    let mut next = reading(&[]);
    next.used = Some(count(0, Native));
    v.apply(3, ContextUpdate::Reading(next), access()).unwrap();
    verify(&v, "context.used", 0., "tokens", Native);
    assert!(meter.items() == totals);
}
