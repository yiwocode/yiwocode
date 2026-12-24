//! Discovery never confers permission to read content, import or resume.
use super::authorization::ProjectId;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Available,
    External,
    Unsupported,
    Unverified,
}

pub(crate) struct Preview {
    pub(crate) root: String,
    pub(crate) note: String,
    pub(crate) title: String,
    pub(crate) updated: i64,
    pub(crate) model: String,
    pub(crate) session: Option<String>,
}

pub(crate) struct Metadata {
    pub(crate) id: String,
    pub(crate) source: &'static str,
    pub(crate) state: State,
    pub(crate) preview: Option<Preview>,
}

/// The host assigns the alias and the exact list of visible native IDs.
/// Provider output cannot select the namespace or grant visibility.
pub(crate) struct Namespace {
    pub(crate) alias: &'static str,
    pub(crate) granted: &'static [&'static str],
}

impl Namespace {
    pub(crate) fn metadata(
        &self,
        project: ProjectId,
        native: &str,
        known_format: bool,
        occupied: Option<bool>,
    ) -> Option<Metadata> {
        if !self.granted.contains(&native) {
            return None;
        }
        let state = match (known_format, occupied) {
            (false, _) => State::Unsupported,
            (true, Some(true)) => State::External,
            (true, None) => State::Unverified,
            (true, Some(false)) => State::Available,
        };
        // Stable selector for this offline collection, never a bearer credential.
        let mut key = Sha256::new();
        key.update(b"yiwo/history/rpi-fixture/1");
        key.update(project.encode());
        key.update(self.alias);
        key.update([0]);
        key.update(native);
        use std::fmt::Write;
        let mut id = String::with_capacity(64);
        for byte in key.finalize() {
            write!(&mut id, "{byte:02x}").ok()?;
        }
        Some(Metadata {
            id,
            source: self.alias,
            preview: None,
            state,
        })
    }
}
