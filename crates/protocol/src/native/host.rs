//! Restricted observations from an explicit host check. These never convey
//! native account identifiers, invocation strings, credentials or grants.
use serde::{Deserialize, Serialize};

/// Counts reported by one configured host integration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    /// All configured entries.
    pub total: u16,
    /// Entries marked enabled by the provider, independent of permissions.
    pub enabled: u16,
}

/// One native quota window. Remaining units are basis points.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    /// Public model group label.
    pub group: String,
    /// Provider's rolling window name.
    pub window: String,
    /// Remaining fraction from zero through ten thousand.
    pub remaining: u16,
}

/// A host-reported local AGY role. Revisions identify choices, never grants.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgyAgent {
    /// Exact single argument reported by the host.
    pub name: String,
    /// Stable profile identifier within the safe JSON integer range.
    pub revision: i64,
}

impl AgyAgent {
    /// Exclude paths, flags, control characters and unbounded labels.
    pub fn valid_name(name: &str) -> bool {
        name.len() <= 64
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }
    /// Keep named roles disjoint from the original default profile.
    pub fn valid_revision(revision: i64) -> bool {
        (1_i64 << 52..1_i64 << 53).contains(&revision)
    }
    /// Reject ambiguous or duplicate host rows.
    pub fn valid_list(agents: &[Self]) -> bool {
        agents.len() <= 64
            && agents.iter().enumerate().all(|(i, a)| {
                Self::valid_name(&a.name)
                    && Self::valid_revision(a.revision)
                    && !agents[..i]
                        .iter()
                        .any(|b| b.name == a.name || b.revision == a.revision)
            })
    }
}

/// A missing observation is unknown. Never infer zero usage or disabled state.
#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgyHost {
    /// Local remote-control daemon, independent of remote session availability.
    pub daemon_active: Option<bool>,
    /// Exact binding in the first 100 rows returned by the host. Absence
    /// from this page does not mean the conversation has been deleted.
    pub conversation_listed: Option<bool>,
    /// Native plugin totals.
    pub plugins: Option<Inventory>,
    /// Configured MCP servers. No server is started.
    pub mcp: Option<Inventory>,
    /// Whether the host lists any agent choices.
    pub has_agents: Option<bool>,
    /// Named agent verified against the original binding on this inspection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_agent: Option<String>,
    /// Quota is an account reading, never a per-turn measurement.
    pub quota: Option<Vec<Bucket>>,
}

impl AgyHost {
    /// Enforce display bounds and reject contradictory observations.
    pub fn valid(&self) -> bool {
        self.selected_agent
            .as_deref()
            .is_none_or(|name| self.has_agents == Some(true) && AgyAgent::valid_name(name))
            && [self.plugins, self.mcp]
                .into_iter()
                .flatten()
                .all(|i| i.enabled <= i.total)
            && self.quota.as_ref().is_none_or(|b| {
                !b.is_empty()
                    && b.len() <= 32
                    && b.iter().enumerate().all(|(i, v)| {
                        v.remaining <= 10000
                            && !v.group.trim().is_empty()
                            && v.group.len() <= 64
                            && v.group
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b" -+.".contains(&c))
                            && (1..=16).contains(&v.window.len())
                            && v.window.bytes().all(|c| c.is_ascii_alphanumeric())
                            && !b[..i]
                                .iter()
                                .any(|p| p.group == v.group && p.window == v.window)
                    })
            })
    }
}

/// Outcome for the bound named role. An empty catalog and a failed read
/// require different recovery, and neither selects the default role.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum AgyRole {
    /// A unique matching revision was present.
    Selected {
        /// Host-provided display name, validated as one argument.
        name: String,
    },
    /// A valid list excluded the selected revision.
    Missing,
    /// No reliable list was available.
    Unavailable,
}
