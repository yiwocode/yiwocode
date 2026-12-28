//! Server policy. A missing override uses the product default.
use super::budgets::MockLimits;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Number(u16),
    Choice(&'static str),
}

#[derive(Clone, Copy)]
pub(crate) enum Limit {
    Range(u16, u16),
    Choices(&'static [&'static str]),
    Fixed,
}

pub(crate) struct Field {
    pub name: &'static str,
    pub default: Value,
    pub limit: Limit,
    pub activation: &'static str,
}

impl Field {
    pub fn number(&self, n: u64) -> Option<Value> {
        let n = u16::try_from(n).ok()?;
        match self.limit {
            Limit::Range(min, max) if (min..=max).contains(&n) => Some(Value::Number(n)),
            _ => None,
        }
    }

    pub fn choice(&self, text: &str) -> Option<Value> {
        match self.limit {
            Limit::Choices(options) => options
                .iter()
                .find(|s| **s == text)
                .map(|s| Value::Choice(s)),
            _ => None,
        }
    }
}

pub(crate) fn fields() -> [Field; 9] {
    use Limit::*;
    use Value::*;
    let defaults = MockLimits::default();
    let field = |name, default, limit, activation| Field {
        name,
        default,
        limit,
        activation,
    };
    [
        field(
            "activeTurns",
            Number(defaults.turns().into()),
            Range(1, MockLimits::MAX_TURNS.into()),
            "nextAdmission",
        ),
        field(
            "residentAgents",
            Number(defaults.residents().into()),
            Range(1, MockLimits::MAX_RESIDENTS.into()),
            "nextAdmission",
        ),
        field("idleMinutes", Number(15), Range(1, 1440), "nextIdleCheck"),
        field(
            "disconnect",
            Choice("continue"),
            Choices(&["continue", "interrupt"]),
            "lastDisconnect",
        ),
        field(
            "disconnectGraceSeconds",
            Number(30),
            Range(1, 3600),
            "lastDisconnect",
        ),
        field(
            "approval",
            Choice("wait"),
            Choices(&["wait", "deny"]),
            "nextApproval",
        ),
        field(
            "approvalTimeoutMinutes",
            Number(60),
            Range(1, 10080),
            "nextApproval",
        ),
        field(
            "restart",
            Choice("resumeRecoverable"),
            Choices(&["resumeRecoverable", "historyOnly"]),
            "nextRestart",
        ),
        field("history", Choice("longTerm"), Fixed, "fixed"),
    ]
}

pub(crate) type Changes = BTreeMap<&'static str, Option<Value>>;

pub(crate) struct Settings {
    revision: i64,
    overrides: BTreeMap<&'static str, Value>,
}

impl Settings {
    pub fn initial() -> Self {
        Self {
            revision: 1,
            overrides: BTreeMap::new(),
        }
    }

    pub fn restore(revision: i64, overrides: BTreeMap<&'static str, Value>) -> Option<Self> {
        if !(2..=9_007_199_254_740_991).contains(&revision)
            || !overrides
                .iter()
                .all(|(name, value)| valid(name, Some(*value)))
        {
            return None;
        }
        Some(Self {
            revision,
            overrides,
        })
    }

    fn configured(&self, name: &str) -> Option<Value> {
        fields()
            .into_iter()
            .find(|f| f.name == name)
            .map(|f| self.overrides.get(name).copied().unwrap_or(f.default))
    }

    pub fn disconnect_grace(&self) -> Option<std::time::Duration> {
        match (
            self.configured("disconnect"),
            self.configured("disconnectGraceSeconds"),
        ) {
            (Some(Value::Choice("interrupt")), Some(Value::Number(n))) => {
                Some(std::time::Duration::from_secs(n.into()))
            }
            _ => None,
        }
    }

    pub fn reclaim_idle(&self, since: i64, now: i64) -> bool {
        matches!(self.configured("idleMinutes"), Some(Value::Number(n)) if now.saturating_sub(since)>=i64::from(n)*60)
    }

    pub(crate) fn optional_reads(&self) -> bool {
        matches!(self.configured("approval"), Some(Value::Choice("wait")))
    }

    pub fn approval_deadline(&self, now: i64) -> Option<i64> {
        match (
            self.configured("approval"),
            self.configured("approvalTimeoutMinutes"),
        ) {
            (Some(Value::Choice("deny")), Some(Value::Number(n))) => {
                Some(now.saturating_add(i64::from(n) * 60))
            }
            _ => None,
        }
    }

    pub fn revision(&self) -> i64 {
        self.revision
    }

    pub fn overrides(&self) -> &BTreeMap<&'static str, Value> {
        &self.overrides
    }

    pub fn update(&mut self, changes: Changes) -> Option<()> {
        if changes.is_empty()
            || self.revision >= 9_007_199_254_740_991
            || !changes.iter().all(|(name, value)| valid(name, *value))
        {
            return None;
        }
        for (name, value) in changes {
            if let Some(value) = value {
                self.overrides.insert(name, value);
            } else {
                self.overrides.remove(name);
            }
        }
        self.revision += 1;
        Some(())
    }
}

fn valid(name: &str, value: Option<Value>) -> bool {
    let Some(field) = fields().into_iter().find(|f| f.name == name) else {
        return false;
    };
    match value {
        Some(Value::Number(n)) => field.number(n.into()).is_some(),
        Some(Value::Choice(text)) => field.choice(text).is_some(),
        None => !matches!(field.limit, Limit::Fixed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_changes_fail_before_any_mutation() {
        let mut settings = Settings::initial();
        for (name, value) in [
            ("activeTurns", Some(Value::Number(0))),
            ("approval", Some(Value::Choice("approve"))),
            ("restart", Some(Value::Number(1))),
            ("history", None),
            ("unknown", None),
        ] {
            let changes = [("idleMinutes", Some(Value::Number(7))), (name, value)].into();
            assert!(settings.update(changes).is_none());
            assert_eq!(settings.revision, 1);
            assert!(settings.overrides.is_empty());
        }
    }

    #[test]
    fn defaults_and_both_edges_are_consistent() {
        for field in fields() {
            match (field.limit, field.default) {
                (Limit::Range(low, high), Value::Number(n)) => {
                    for value in [low, high, n] {
                        assert_eq!(field.number(value.into()), Some(Value::Number(value)));
                    }
                    assert_eq!(field.number(u64::from(low) - 1), None);
                    assert_eq!(field.number(u64::from(high) + 1), None);
                    assert_eq!(field.choice("1"), None);
                }
                (Limit::Choices(choices), Value::Choice(value)) => {
                    assert!(choices.contains(&value));
                    assert_eq!(field.choice(value), Some(field.default));
                    assert_eq!(field.choice("approve"), None);
                    assert_eq!(field.number(1), None);
                }
                (Limit::Fixed, _) => assert_eq!(field.choice("short"), None),
                _ => unreachable!(),
            }
        }
    }
}
