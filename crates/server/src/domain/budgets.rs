//! Host limits are independent. A running resident occupies both budgets.
//! Lowering either limit only affects subsequent admissions.

/// Bounds for the in-process Mock coordinator.
#[derive(Clone, Copy)]
pub struct MockLimits {
    turns: u8,
    residents: u8,
}

impl MockLimits {
    pub(crate) const MAX_TURNS: u8 = 8;
    pub(crate) const MAX_RESIDENTS: u8 = 32;
    /// Allow 1 to 8 running turns and 1 to 32 resident instances.
    pub fn new(turns: u8, residents: u8) -> Option<Self> {
        ((1..=Self::MAX_TURNS).contains(&turns) && (1..=Self::MAX_RESIDENTS).contains(&residents))
            .then_some(Self { turns, residents })
    }

    pub(crate) fn turns(self) -> u8 {
        self.turns
    }

    pub(crate) fn residents(self) -> u8 {
        self.residents
    }

    pub(crate) fn capacity(self) -> u8 {
        self.turns.min(self.residents)
    }
}

impl Default for MockLimits {
    fn default() -> Self {
        Self {
            turns: 4,
            residents: 8,
        }
    }
}
