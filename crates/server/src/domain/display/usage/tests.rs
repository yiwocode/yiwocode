use super::super::project;
use super::*;

fn count(tokens: u64) -> Option<Count> {
    Some(Count {
        tokens,
        source: Measurement::Native,
    })
}
fn totals(tokens: u64) -> Usage {
    Usage {
        input: count(101),
        output: count(tokens),
        reasoning: count(7),
        cache_read: count(9),
        cache_write: count(2),
        total: None,
        cost: Some(Cost {
            value: 0.125,
            currency: "USD".into(),
            scope: Scope::Turn("turn_1".into()),
            source: Measurement::Native,
        }),
    }
}
fn metric(
    items: &[Item],
    key: &str,
    value: f64,
    unit: &str,
    window_ms: Option<u64>,
    source: Measurement,
) {
    let item = items.iter().find(|i| i.key == key).unwrap();
    assert!(
        item.content
            == Content::Metric {
                value,
                unit: unit.into(),
                window_ms,
                label: None,
                source,
                scope: Scope::Turn("turn_1".into())
            },
        "{key}"
    );
}

#[test]
fn active_windows_exclude_queue_tool_and_approval_pauses() {
    use Measurement::{Calculated, Native};
    // Enqueued at 0, dispatched at 1000, then a 500 ms wait for generation.
    let mut m = TurnMeter::dispatch("turn_1", 1000).unwrap();
    m.visible(1750).unwrap();
    m.visible(1800).unwrap();
    let first = Window {
        start_ms: 1500,
        end_ms: 2000,
        before: 0,
    };
    assert!(m.report(1, totals(21), Some(first)).unwrap());
    assert!(!m.report(1, totals(21), Some(first)).unwrap());
    // Tool wait 2000..2700, approval wait 2700..3000.
    let last = Window {
        start_ms: 3000,
        end_ms: 4500,
        before: 21,
    };
    assert!(m.report(2, totals(84), Some(last)).unwrap());
    assert!(!m.report(2, totals(84), Some(last)).unwrap());
    assert!(!m.report(1, totals(21), Some(first)).unwrap());
    let live = m.items();
    assert!(!live.iter().any(|i| i.key == "turn.duration"));
    m.finish(4800).unwrap();
    let items = m.items();
    assert!(project(items.iter()).unwrap() == items);
    assert_eq!(items.len(), 10);
    metric(
        &items,
        "rate.output",
        42.,
        "tokens/s",
        Some(1500),
        Calculated,
    );
    metric(
        &items,
        "rate.average",
        42.,
        "tokens/s",
        Some(2000),
        Calculated,
    );
    metric(&items, "latency.ttft", 750., "ms", None, Calculated);
    metric(&items, "turn.duration", 3800., "ms", None, Calculated);
    metric(&items, "usage.cost", 0.125, "USD", None, Native);
    for (key, value) in [
        ("usage.output", 84.),
        ("usage.input", 101.),
        ("usage.cache_read", 9.),
        ("usage.cache_write", 2.),
        ("usage.reasoning", 7.),
    ] {
        metric(&items, key, value, "tokens", None, Native);
    }
    assert!(m.report(3, totals(100), None).is_err());
    assert!(m.finish(4900).is_err());
    assert!(m.visible(4900).is_err());
    assert!(m.items() == items);
}

#[test]
fn full_window_and_weighted_average() {
    let mut m = TurnMeter::dispatch("turn_1", 0).unwrap();
    m.report(
        1,
        totals(84),
        Some(Window {
            start_ms: 0,
            end_ms: 2000,
            before: 0,
        }),
    )
    .unwrap();
    metric(
        &m.items(),
        "rate.output",
        42.,
        "tokens/s",
        Some(2000),
        Measurement::Calculated,
    );
    m.report(
        2,
        totals(90),
        Some(Window {
            start_ms: 9000,
            end_ms: 10000,
            before: 84,
        }),
    )
    .unwrap();
    metric(
        &m.items(),
        "rate.output",
        6.,
        "tokens/s",
        Some(1000),
        Measurement::Calculated,
    );
    metric(
        &m.items(),
        "rate.average",
        30.,
        "tokens/s",
        Some(3000),
        Measurement::Calculated,
    );
}

#[test]
fn cumulative_only_does_not_imply_speed_cost_or_visible_output() {
    let mut m = TurnMeter::dispatch("turn_1", 500).unwrap();
    for seq in 1..=3 {
        m.report(
            seq,
            Usage {
                total: count(185),
                ..Usage::default()
            },
            None,
        )
        .unwrap();
    }
    let items = m.items();
    assert_eq!(items.len(), 1);
    metric(
        &items,
        "usage.total",
        185.,
        "tokens",
        None,
        Measurement::Native,
    );
    let mut t = totals(84);
    t.cost = None;
    m.report(4, t, None).unwrap();
    m.finish(2500).unwrap();
    assert_eq!(m.items().len(), 6);
    assert!(
        !m.items().iter().any(|i| i.key.starts_with("rate.")
            || i.key == "usage.cost"
            || i.key == "latency.ttft")
    );
}

#[test]
fn explicit_zero_estimates_and_cost_scope_survive_replacements() {
    let mut m = TurnMeter::dispatch("turn_1", 0).unwrap();
    m.visible(0).unwrap();
    for (serial, scope, currency) in [(1, Scope::Binding, "USD"), (2, Scope::Session, "EUR")] {
        let usage = Usage {
            output: Some(Count {
                tokens: 0,
                source: Measurement::Estimated,
            }),
            cost: Some(Cost {
                value: 0.,
                currency: currency.into(),
                source: Measurement::Estimated,
                scope: scope.clone(),
            }),
            ..Usage::default()
        };
        m.report(serial, usage, None).unwrap();
        let items = m.items();
        assert_eq!(items.len(), 3);
        metric(
            &items,
            "latency.ttft",
            0.,
            "ms",
            None,
            Measurement::Calculated,
        );
        metric(
            &items,
            "usage.output",
            0.,
            "tokens",
            None,
            Measurement::Estimated,
        );
        assert!(items.iter().any(|i| i.key == "usage.cost"
            && i.content
                == Content::Metric {
                    scope: scope.clone(),
                    unit: currency.into(),
                    value: 0.,
                    source: Measurement::Estimated,
                    label: None,
                    window_ms: None
                }));
    }
    m.report(3, Usage::default(), None).unwrap();
    assert_eq!(m.items().len(), 1);
}

#[test]
fn incomplete_coverage_omits_the_mean_and_new_totals_clear_speed() {
    let mut m = TurnMeter::dispatch("turn_1", 0).unwrap();
    m.report(1, totals(10), None).unwrap();
    m.report(
        2,
        totals(27),
        Some(Window {
            start_ms: 500,
            end_ms: 1000,
            before: 12,
        }),
    )
    .unwrap();
    metric(
        &m.items(),
        "rate.output",
        30.,
        "tokens/s",
        Some(500),
        Measurement::Calculated,
    );
    assert!(!m.items().iter().any(|i| i.key == "rate.average"));
    m.report(3, totals(28), None).unwrap();
    assert!(!m.items().iter().any(|i| i.key.starts_with("rate.")));
}

#[test]
fn errors_are_atomic_and_time_never_runs_backwards() {
    assert!(TurnMeter::dispatch(&format!("{}.{}", "f".repeat(32), "a".repeat(64)), 0).is_err());
    let mut m = TurnMeter::dispatch("turn_1", 100).unwrap();
    assert!(m.visible(99).is_err());
    m.report(
        1,
        totals(12),
        Some(Window {
            start_ms: 100,
            end_ms: 400,
            before: 0,
        }),
    )
    .unwrap();
    let prior = m.items();
    for (start_ms, end_ms, before) in [
        (399, 500, 12),
        (500, 500, 12),
        (600, 500, 12),
        (400, 500, 11),
        (400, 500, 25),
        (400, u64::MAX, 12),
    ] {
        assert!(
            m.report(
                2,
                totals(24),
                Some(Window {
                    start_ms,
                    end_ms,
                    before
                })
            )
            .is_err()
        );
    }
    for (value, currency, scope) in [
        (f64::INFINITY, "EUR", "turn_1"),
        (-1., "USD", "turn_1"),
        (f64::NAN, "USD", "turn_1"),
        (0., "US\t", "turn_1"),
        (1., "USD", "turn_2"),
    ] {
        let mut t = totals(24);
        t.cost = Some(Cost {
            value,
            currency: currency.into(),
            scope: Scope::Turn(scope.into()),
            source: Measurement::Native,
        });
        assert!(m.report(2, t, None).is_err());
    }
    assert!(m.report(2, totals(MAX + 1), None).is_err());
    assert!(m.report(2, totals(10), None).is_err());
    let mut t = totals(24);
    t.output.as_mut().unwrap().source = Measurement::Estimated;
    assert!(
        m.report(
            2,
            t,
            Some(Window {
                start_ms: 400,
                end_ms: 500,
                before: 12
            })
        )
        .is_err()
    );
    assert!(m.finish(399).is_err());
    assert!(m.items() == prior);
    m.report(2, totals(24), None).unwrap();
    m.visible(501).unwrap();
    m.visible(800).unwrap();
    assert!(m.finish(700).is_err());
    m.finish(800).unwrap();
}
