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

#[derive(Clone, Copy)]
pub(crate) enum LiveAction {
    Steer,
    FollowUp,
}

impl LiveAction {
    pub(crate) fn operation(self) -> &'static str {
        match self {
            Self::Steer => "turn.steer",
            Self::FollowUp => "turn.follow_up",
        }
    }
}

pub(crate) enum Observation {
    Applied(Key),
    Accepted(Key),
    Finished(Key, bool),
}

/// The coordinator submits only after the durable attempt commits. Polling
/// is limited to observations already in this in-memory receiver.
pub(crate) trait NativeQueue {
    fn supports_steer(&self) -> bool {
        false
    }
    fn steer(&mut self, _input: Submission) -> bool {
        false
    }
    fn submit(&mut self, input: Submission) -> bool;
    fn observe(&mut self) -> Option<Observation>;
}
