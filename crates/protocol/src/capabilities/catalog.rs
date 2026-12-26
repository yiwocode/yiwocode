//! The union is a protocol vocabulary. Per-binding evidence is evaluated
//! independently for every member, even when only one agent exposes it.

use super::{Decision, Offer, Sources, UNKNOWN};
use serde::Serialize;
use std::collections::BTreeMap;

/// Stable v1 identifiers. This sorted list is mirrored in the protocol docs.
/// Names never become commands, arguments or grants.
pub const FEATURES: &[&str] = &include!("capability-union-v1.json");

/// The additional evidence must come from the selected native implementation
/// or the current ACP handshake. Neither can substitute for the other.
#[derive(Clone, Copy)]
pub enum Origin<'a> {
    /// Verified implementation-specific evidence, independent of our adapter.
    Native(&'a Offer),
    /// Only the agreed features that the ACP adapter has mapped to v1.
    Acp(&'a Offer),
}

/// How the remote evidence was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Native protocol or SDK.
    Native,
    /// Negotiated ACP subset.
    Acp,
}

/// Independent observations. A missing adapter mapping never rewrites a
/// positive report from the selected agent as native lack of support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Capability {
    /// The selected native agent or negotiated ACP peer.
    pub reported: Decision,
    /// Local server and adapter support.
    pub integration: Decision,
    /// Result after checking all sources for the same current scope.
    pub effective: Decision,
}

/// An optional projection for an already authorized scope. This carries no
/// provider strings, paths, account identifiers, permissions or raw options.
#[derive(Serialize)]
pub struct Catalog {
    /// Source of the reported evidence.
    pub mode: Mode,
    /// Stable identifiers, ordered for deterministic comparisons.
    pub features: BTreeMap<&'static str, Capability>,
}

impl Offer {
    fn get(&self, name: &str) -> Decision {
        self.0.get(name).copied().unwrap_or(UNKNOWN)
    }
}

pub(super) fn intersect<const N: usize>(name: &str, offers: [&Offer; N]) -> Decision {
    let mut result = Decision::Available;
    for offer in offers {
        match offer.get(name) {
            value @ Decision::Unavailable { .. } => return value,
            value @ Decision::Unknown { .. } if result == Decision::Available => result = value,
            _ => (),
        }
    }
    result
}

impl Sources {
    /// Compare the reported feature with the current implementation and
    /// effective scope. Unknown names never pass, even on a native connection.
    pub fn capability(&self, origin: Origin<'_>, name: &str) -> Capability {
        let (Origin::Native(source) | Origin::Acp(source)) = origin;
        Capability {
            reported: source.get(name),
            integration: intersect(name, [&self.server, &self.adapter]),
            effective: intersect(
                name,
                [
                    &self.policy,
                    source,
                    &self.server,
                    &self.adapter,
                    &self.model,
                    &self.client,
                ],
            ),
        }
    }

    /// Preserve native-only capabilities. ACP lists only mapped, positively
    /// negotiated features. A subsequent policy denial remains visible.
    pub fn catalog(&self, origin: Origin<'_>) -> Catalog {
        let mode = match origin {
            Origin::Native(_) => Mode::Native,
            Origin::Acp(_) => Mode::Acp,
        };
        let features = FEATURES
            .iter()
            .filter_map(|&name| {
                let row = self.capability(origin, name);
                (mode == Mode::Native || row.reported == Decision::Available).then_some((name, row))
            })
            .collect();
        Catalog { mode, features }
    }
}
