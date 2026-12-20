//! Host-only queue contract. A peer must return the same attempt key at
//! acceptance and completion. Plain queue notifications are insufficient.

#[derive(PartialEq, Eq, Clone)]
pub(crate) struct Key {
    pub generation: i64,
    pub attempt: String,
    pub turn: String,
}

pub(crate) struct Submission {
    pub key: Key,
    pub text: zeroize::Zeroizing<String>,
}

pub(crate) enum Observation {
    Accepted(Key),
    Finished(Key, bool),
}

/// The coordinator submits only after the durable attempt commits. Polling
/// is limited to observations already in this in-memory receiver.
pub(crate) trait NativeQueue {
    fn submit(&mut self, input: Submission) -> bool;
    fn observe(&mut self) -> Option<Observation>;
}
