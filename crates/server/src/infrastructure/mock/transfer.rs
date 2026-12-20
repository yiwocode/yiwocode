//! Closed Mock capture adapter. No launch, tools, history lookup or logging.
use crate::application::login::delivery::{Capture, Outcome};

pub(crate) fn accept(bytes: &[u8]) -> Outcome {
    Outcome::Accepted(Capture::of(bytes))
}
pub(crate) fn reject(_: &[u8]) -> Outcome {
    Outcome::Rejected
}
pub(crate) fn lose_reply(bytes: &[u8]) -> Outcome {
    Outcome::Unknown(Capture::of(bytes))
}
