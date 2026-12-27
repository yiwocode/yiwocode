//! Bounded native observations. Never use an observation to grant an action.
use serde::{Deserialize, Serialize};

/// Session defaults and context from a read-only Claude Code control connection.
/// Agent names are descriptive. They are not executable identifiers.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeSession {
    /// Extra information only when the user selected a lookup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listing: Option<super::listing::Listing>,
    /// Whether the process loaded the bound conversation.
    pub resumed: bool,
    /// The host has configured a read-only probe. This does not confirm SDK access.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history_probe: bool,
    /// This private branch loads the pinned source until its first send.
    pub fork_pending: bool,
    /// Exact public page enrolled by the host for this workspace.
    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        deserialize_with = "super::listing::present"
    )]
    pub fetch_page: Option<String>,
    /// The selected model explicitly advertises turning thinking off.
    #[serde(default)]
    pub thinking_off: bool,
    /// Current process exposes the unique built-in init command.
    #[serde(default)]
    pub project_guide: bool,
    /// Unambiguous built-in skills verified by this command-enabled probe.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub builtin_skills: Vec<String>,
    /// Supported built-in handlers observed on a command-enabled connection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_actions: Vec<String>,
    /// Active output style from the native initializer.
    pub style: String,
    /// Built-in styles observed on this connection.
    pub styles: Vec<String>,
    /// Effective Claude Code setting for the selected session default.
    pub applied_effort: String,
    /// Discovered agent names, without descriptions or prompts.
    pub agents: Vec<String>,
    /// Number of servers returned by mcp_status, including disconnected ones.
    pub mcp_servers: u32,
    /// Commands loaded by this connection, irrespective of authorization.
    pub commands: u32,
    /// Names of sources only, without settings values.
    pub settings: Vec<String>,
    /// Only included for explicit token count requests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
}

/// Context requested from the native tokenizer.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Context {
    /// Count from get_context_usage, separate from cumulative usage.
    pub used: u32,
    /// Native context window size.
    pub limit: u32,
    /// Native automatic compaction setting.
    pub auto_compact: bool,
}

impl ClaudeSession {
    /// Check all externally supplied fields before display.
    pub fn valid(&self) -> bool {
        matches!(
            self.applied_effort.as_str(),
            "low" | "medium" | "high" | "xhigh" | "max"
        ) && !(self.resumed && self.fork_pending)
            && self.fetch_page.as_deref().is_none_or(super::turn::fetch_page)
            && (!self.history_probe || self.resumed)
            && (self.history_probe || !matches!(self.listing, Some(super::listing::Listing::History{..} | super::listing::Listing::HistoryUnavailable {} | super::listing::Listing::Records {..} | super::listing::Listing::RecordsUnavailable {})))
            && self.session_actions.iter().enumerate().all(|(i, n)| {
                self.resumed
                    && matches!(
                        n.as_str(),
                        "rename" | "color" | "goal" | "recap" | "code-review" | "list-agents" | "clear"
                    )
                    && !self.session_actions[..i].contains(n)
            })
            && self.builtin_skills.iter().enumerate().all(|(i, s)| {
                super::turn::SKILLS.contains(&s.as_str()) && !self.builtin_skills[..i].contains(s)
            })
            && self.mcp_servers <= 256
            && self
                .listing
                .as_ref()
                .is_none_or(|v| self.context.is_none() && v.valid() && !matches!(v, super::listing::Listing::Config{groups,..} if groups.len()!=self.settings.len()+1))
            && self.commands <= 2048
            && self.context.as_ref().is_none_or(|c| c.limit > 0)
            && self.styles.contains(&self.style)
            && self.styles.len() <= 5
            && self.styles.iter().enumerate().all(|(i, s)| {
                super::turn::STYLES.contains(&s.as_str()) && !self.styles[..i].contains(s)
            })
            && self.agents.len() <= 64
            && self.settings.len() <= 5
            && self.agents.iter().enumerate().all(|(i, name)| {
                !self.agents[..i].contains(name)
                    && name.len() <= 64
                    && name
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
            && self.settings.iter().enumerate().all(|(i, source)| {
                !self.settings[..i].contains(source)
                    && matches!(
                        source.as_str(),
                        "userSettings"
                            | "localSettings"
                            | "projectSettings"
                            | "policySettings"
                            | "flagSettings"
                    )
            })
    }
}
