//! Typed operations for a single authorized catalog generation.
//! This module never executes commands or grants access to resources.

/// Grok effort spellings. Native model discovery further restricts the set.
pub fn grok_effort(value: &str) -> bool {
    matches!(
        value,
        "default" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}

/// Opaque native model identifier, never a command-line option.
pub fn model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/:@+".contains(&b))
}

/// ACP peers can report an unqualified model ID. Preserve the complete
/// negotiated string, including any namespace that the peer supplied.
pub fn acp_model(id: &str) -> bool {
    if id.contains('/') {
        provider_model(id).is_some()
    } else {
        model_id(id)
    }
}

#[test]
fn acp_models_do_not_require_a_provider_namespace() {
    for id in ["one", "custom@2", "peer/model", "peer/org/test:1"] {
        assert!(acp_model(id));
    }
    for id in ["", "bad id", "a//b", "/missing", "-option", "a/-flag", "a/"] {
        assert!(!acp_model(id));
    }
}

/// The provider occupies the first segment. The remaining opaque model ID
/// may include a namespace (for example an upstream model repository).
pub fn provider_model(target: &str) -> Option<(&str, &str)> {
    let (provider, id) = target.split_once('/')?;
    (target.len() <= 128
        && !provider.is_empty()
        && !provider.starts_with('-')
        && provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && id.split('/').all(model_id))
    .then_some((provider, id))
}

#[test]
fn native_model_ids_are_not_a_catalog() {
    assert_eq!(
        provider_model("local/org/id:1"),
        Some(("local", "org/id:1"))
    );
    for target in ["a//id", "missing", "-a/id", "a/-id", "a/"] {
        assert!(provider_model(target).is_none());
    }
    for id in ["family:2026", "next/vendor/model+variant@1", "glm-5.4"] {
        assert!(model_id(id));
    }
    for id in ["", "--help", "a\nb", "name with spaces", &"a".repeat(129)] {
        assert!(!model_id(id));
    }
}

pub mod cycle;
pub mod defaults;
pub mod export;
pub mod host;
pub mod inspection;
pub mod listing;
/// Explicit built-in command selections.
pub mod local;
pub mod output;
pub mod resource;
pub mod shortcuts;
pub mod slash;
pub mod tree;
pub mod turn;

mod family;
pub use family::family;

use crate::{
    Id, Text,
    capabilities::{Decision, Origin, Sources},
    command::{Command, Operation},
    error::ErrorCode,
};
use serde::{Deserialize, Serialize};

/// Administrator-only counts. A configured tool is not an execution grant.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrokHost {
    pub project_trusted: bool,
    pub instructions: u16,
    pub agents: u16,
    pub plugins: u16,
    pub mcp: u16,
    pub hooks: u16,
    pub skills: u16,
}

/// Contract selected by the registry, never by an arbitrary client string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Parameter-free native action.
    Activate,
    /// Explicitly advertised slash handler.
    Command,
    /// A current typed option, resolved on the server.
    Configure,
    /// Child task with its own identity.
    Delegate,
    /// Managed on the host. Observe and recheck only.
    Host,
    /// Read-only lookup.
    Inspect,
    /// Pending question or decision. Never a standalone invocation.
    Interaction,
    /// Existing v1 operation or evidence.
    Legacy,
    /// Observation only.
    Observe,
    /// Text argument for a specific operation.
    Prompt,
    /// Prepared operation against a specific authorized object.
    Resource,
    /// Discovered skill invocation.
    Skill,
    /// Immutable tool proposal.
    Tool,
}

/// Closed input grammar. IDs reference server objects. They are never executable names.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Input {
    /// Read the scoped object.
    Inspect {},
    /// Run the selected parameter-free operation.
    Activate {},
    /// Apply a named candidate.
    Configure { option_id: Id },
    /// Supply authored text to a text handler.
    Prompt { text: Text<4096> },
    /// Invoke the selected command with the original suffix.
    Command { arguments: String },
    /// Invoke the selected skill with the original suffix.
    Skill { arguments: String },
    /// Submit a task to the selected child agent.
    Delegate { task: Text<4096> },
    /// Reference a prepared resource change, including its validated parameters.
    Resource { resource_id: Id, proposal_id: Id },
    /// Reference a tool proposal. Required approval is separate.
    Tool { proposal_id: Id },
    /// Respond to an open decision with one advertised option.
    Decide { interaction_id: Id, option_id: Id },
    /// Answer a pending text question. Secrets remain on the host.
    Answer {
        interaction_id: Id,
        text: Text<4096>,
    },
    /// Request cancellation. Confirmation comes from an observation.
    Cancel {},
}

/// Payload for native.action. The original request ID identifies a new invocation.
/// Later operations use new request IDs and refer to that invocation.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    /// Selected binding.
    pub binding_id: Id,
    /// Catalog generation.
    pub generation: Id,
    /// Opaque entry, never a native command name.
    pub operation_id: Id,
    /// Stable invocation identifier.
    pub invocation_id: Id,
    /// One operation or interaction.
    pub input: Input,
}

/// Already validated parameters from the current authorized catalog.
/// Any change to the target, choices, effect or prompt invalidates the generation.
pub enum Parameters<'a> {
    /// No arguments.
    None,
    /// Resolve to exactly one server-owned value.
    Options(&'a [&'a str]),
    /// A bounded argument, with the separator for slash commands.
    Text { required: bool, max_bytes: usize },
    /// A server-validated resource and immutable proposal.
    Resource {
        resource: &'a str,
        proposal: &'a str,
    },
    /// A tool proposal whose parameters and rights must still be checked.
    Tool(&'a str),
}

/// Required success proof selected by the trusted handler. Dynamic command
/// instances in the same family may require different proof.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// An authorized result.
    Data,
    /// A read-back of the selected option.
    Applied,
    /// A receipt for the specific effect.
    Effect,
    /// Observed process exit and receipt.
    Exit,
}

impl Proof {
    fn allowed(self, feature: &str) -> bool {
        match family(feature) {
            Some(Family::Inspect) => self == Self::Data,
            Some(Family::Configure) => self == Self::Applied,
            Some(Family::Command | Family::Skill) => self != Self::Applied,
            Some(Family::Tool) => match feature {
                "tools.test"
                | "tools.shell"
                | "tools.shell.background"
                | "tools.process"
                | "command.exec"
                | "process.spawn"
                | "session.shellCommand" => self == Self::Exit,
                "tools.read"
                | "tools.listDirectory"
                | "tools.find"
                | "tools.search"
                | "tools.glob"
                | "tools.diff"
                | "tools.webSearch"
                | "tools.webFetch" => self == Self::Data,
                "tools.custom" | "mcp.call" | "mcpServer.tool.call" | "item.tool.call" => {
                    self != Self::Applied
                }
                _ => self == Self::Effect,
            },
            Some(Family::Prompt)
                if matches!(
                    feature,
                    "session.search"
                        | "session.search.stream"
                        | "history.search"
                        | "plugin.search"
                        | "web.search"
                        | "fuzzyFileSearch"
                        | "fuzzyFileSearch.sessionUpdate"
                ) =>
            {
                self == Self::Data
            }
            Some(Family::Activate | Family::Prompt | Family::Delegate | Family::Resource) => {
                self == Self::Effect
            }
            _ => false,
        }
    }
}

/// Trusted descriptor selected by the server from the current session.
/// Bind it to the authorized user, workspace and execution state externally.
pub struct Definition<'a> {
    /// Authorized session.
    pub session: &'a str,
    /// Selected binding.
    pub binding: &'a str,
    /// Exact generation.
    pub generation: &'a str,
    /// Effective opaque entry.
    pub operation: &'a str,
    /// Reviewed semantic identifier.
    pub feature: &'a str,
    /// Expected result for this entry.
    pub proof: Proof,
    /// Input constraints established at the same generation.
    pub parameters: Parameters<'a>,
}

fn unique(options: &[&str], selected: &str) -> bool {
    options.iter().filter(|&&v| v == selected).count() == 1
}

fn text_ok(raw: &str, required: bool, max: usize) -> bool {
    raw.len() <= max.min(4096)
        && (!required || !raw.trim_matches(slash::space).is_empty())
        && !raw.contains('\0')
}

impl Definition<'_> {
    fn accepts(&self, input: &Input) -> bool {
        use Parameters as P;
        match (family(self.feature), &self.parameters, input) {
            (Some(Family::Inspect), P::None, Input::Inspect {})
            | (Some(Family::Activate), P::None, Input::Activate {}) => true,
            (Some(Family::Configure), P::Options(options), Input::Configure { option_id }) => {
                unique(options, option_id.as_str())
            }
            (
                Some(Family::Resource),
                P::Resource { resource, proposal },
                Input::Resource {
                    resource_id,
                    proposal_id,
                },
            ) => *resource == resource_id.as_str() && *proposal == proposal_id.as_str(),
            (Some(Family::Tool), P::Tool(proposal), Input::Tool { proposal_id }) => {
                *proposal == proposal_id.as_str()
            }
            (Some(Family::Prompt), P::Text { max_bytes, .. }, Input::Prompt { text })
            | (Some(Family::Delegate), P::Text { max_bytes, .. }, Input::Delegate { task: text }) => {
                text_ok(text.as_str(), true, *max_bytes)
            }
            (
                Some(Family::Command),
                P::Text {
                    required,
                    max_bytes,
                },
                Input::Command { arguments },
            )
            | (
                Some(Family::Skill),
                P::Text {
                    required,
                    max_bytes,
                },
                Input::Skill { arguments },
            ) => {
                (arguments.is_empty() || arguments.starts_with(slash::space))
                    && text_ok(arguments, *required, *max_bytes)
            }
            _ => false,
        }
    }

    /// Check fresh scope and support, before either admission or dispatch.
    /// The service must enforce resource grants, idempotency and required approvals
    /// separately. This call does not reserve a request or consume an interaction.
    fn checked<'a, A>(
        &self,
        command: &'a Command<A>,
        sources: &Sources,
        origin: Origin<'_>,
    ) -> Result<&'a Action, ErrorCode> {
        let Operation::Native(action) = command.operation() else {
            return Err(ErrorCode::InvalidArgument);
        };
        if command.session_id().as_str() != self.session
            || action.binding_id.as_str() != self.binding
            || action.generation.as_str() != self.generation
            || action.operation_id.as_str() != self.operation
        {
            return Err(ErrorCode::BindingChanged);
        }
        if sources.capability(origin, self.feature).effective != Decision::Available {
            return Err(ErrorCode::UnsupportedCapability);
        }
        Ok(action)
    }
}

mod invocation;
pub use invocation::{Invocation, Outcome, Signal};

/// Limit untrusted display text. An absent label never changes agent eligibility.
pub fn version_label(value: &str) -> bool {
    value.len() <= 64
        && value
            .strip_prefix('v')
            .unwrap_or(value)
            .starts_with(|c: char| c.is_ascii_digit())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+-_".contains(&c))
}

/// AGY accepts these explicit effort values. A model's current catalog
/// constrains the selected level further. Default omits the override.
pub fn agy_effort(level: &str) -> bool {
    matches!(
        level,
        "default" | "none" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}
