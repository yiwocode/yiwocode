//! Each active turn occupies a resident slot. An explicit host limit
//! constrains administrator policy. A product default is only a fallback.
use super::settings::{Settings, Value};

/// Bounds for the in-process Mock coordinator.
#[derive(Clone, Copy, Default)]
pub struct MockLimits {
    turns: Option<u8>,
    residents: Option<u8>,
}

impl MockLimits {
    pub(crate) const MAX_TURNS: u8 = 8;
    pub(crate) const MAX_RESIDENTS: u8 = 32;

    /// Allow 1 to 8 running turns and 1 to 32 resident instances.
    pub fn new(turns: u8, residents: u8) -> Option<Self> {
        Self::host(Some(turns), Some(residents))
    }

    pub(crate) fn host(turns: Option<u8>, residents: Option<u8>) -> Option<Self> {
        (turns.is_none_or(|n| (1..=Self::MAX_TURNS).contains(&n))
            && residents.is_none_or(|n| (1..=Self::MAX_RESIDENTS).contains(&n)))
        .then_some(Self { turns, residents })
    }

    pub(crate) fn turns(self) -> u8 {
        self.turns.unwrap_or(4)
    }

    pub(crate) fn residents(self) -> u8 {
        self.residents.unwrap_or(8)
    }

    pub(crate) fn capacity(self) -> u8 {
        self.turns().min(self.residents())
    }

    pub(crate) fn ceiling(self, name: &str) -> Option<u8> {
        match name {
            "activeTurns" => self.turns,
            "residentAgents" => self.residents,
            _ => None,
        }
    }

    pub(crate) fn resolve(self, policy: &Settings) -> Self {
        let limit = |name| {
            let ceiling = self.ceiling(name);
            match policy.overrides().get(name) {
                Some(Value::Number(n)) => {
                    // The domain has already checked each field against its u8 bound.
                    let requested = u8::try_from(*n).ok()?;
                    Some(ceiling.map_or(requested, |n| n.min(requested)))
                }
                _ => ceiling,
            }
        };
        Self {
            turns: limit("activeTurns"),
            residents: limit("residentAgents"),
        }
    }
}
