//! Explicit Claude Code lookups. Endpoint requests accept no free-form selector.
use serde::{Deserialize, Serialize};

/// Only the requested native control runs on the additional connection.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Lookup {
    /// Start a host-enrolled service only on explicit inspection.
    Mcp,
    /// Background discovery without token counting or extension refresh.
    #[default]
    Basic,
    /// Project public field names from each native settings scope.
    Config,
    /// Request the token count.
    Context,
    /// Read hook events and configured counts.
    Hooks,
    /// Refresh the restricted plugin inventory in the inspection process.
    Plugins,
    /// Refresh the restricted skill list in the inspection process.
    Skills,
    /// Read aggregated native permission rules.
    Permissions,
    /// Request numeric native usage, keeping account metadata private.
    Usage,
    /// Refresh output styles in the inspection process.
    Styles,
    /// Inspect model aliases and resolved public IDs.
    Models,
    /// Read built-in command names on a command-enabled peer.
    Commands,
    /// Summary of the currently resumed native history.
    History,
    /// Check a memory-only import of the selected transcript and its delegates.
    Records,
    /// Session estimate via the dedicated native control.
    Cost,
    /// Check local CLI operations on fixed, disposable inputs.
    Cli,
    /// Compare isolated SDK handshake and zero-turn startup lists.
    Builtins,
    /// Run the explicitly enabled offline SDK checks.
    Sdk,
    /// Verify the login source and restricted native startup.
    Host,
    /// Check the binary via its native control response.
    Version,
}

impl Lookup {
    /// Parse the entire query so duplicates and extra values cannot pass.
    pub fn decode(query: Option<&str>) -> Option<Self> {
        Some(match query {
            None => Self::Basic,
            Some("context=1") => Self::Context,
            Some("inspect=config") => Self::Config,
            Some("inspect=hooks") => Self::Hooks,
            Some("inspect=plugins") => Self::Plugins,
            Some("inspect=skills") => Self::Skills,
            Some("inspect=permissions") => Self::Permissions,
            Some("inspect=usage") => Self::Usage,
            Some("inspect=styles") => Self::Styles,
            Some("inspect=mcp") => Self::Mcp,
            Some("inspect=models") => Self::Models,
            Some("inspect=commands") => Self::Commands,
            Some("inspect=history") => Self::History,
            Some("inspect=records") => Self::Records,
            Some("inspect=cost") => Self::Cost,
            Some("inspect=cli") => Self::Cli,
            Some("inspect=builtins") => Self::Builtins,
            Some("inspect=sdk") => Self::Sdk,
            Some("inspect=host") => Self::Host,
            Some("inspect=version") => Self::Version,
            _ => return None,
        })
    }
    /// Link a typed slash shortcut to one lookup.
    pub fn shortcut(name: &str) -> Self {
        super::shortcuts::inspections()
            .iter()
            .find(|item| item.name == name)
            .and_then(|item| Self::decode(item.query.strip_prefix('?')))
            .unwrap_or_default()
    }
    /// Canonical v1 query suffix.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Basic => "",
            Self::Context => "?context=1",
            Self::Config => "?inspect=config",
            Self::Hooks => "?inspect=hooks",
            Self::Plugins => "?inspect=plugins",
            Self::Skills => "?inspect=skills",
            Self::Permissions => "?inspect=permissions",
            Self::Usage => "?inspect=usage",
            Self::Styles => "?inspect=styles",
            Self::Mcp => "?inspect=mcp",
            Self::Models => "?inspect=models",
            Self::Commands => "?inspect=commands",
            Self::History => "?inspect=history",
            Self::Records => "?inspect=records",
            Self::Cost => "?inspect=cost",
            Self::Cli => "?inspect=cli",
            Self::Builtins => "?inspect=builtins",
            Self::Sdk => "?inspect=sdk",
            Self::Host => "?inspect=host",
            Self::Version => "?inspect=version",
        }
    }
}

/// A projection of a single inspection. No paths, executable definitions,
/// account fields, free-form rule text or command strings.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Listing {
    /// First the effective view, then one group per reported source in order.
    Config {
        /// Public field presence without values or user-defined keys.
        groups: Vec<SettingsGroup>,
        /// Optional, separately scoped SDK file inspection.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_layers"
        )]
        layers: Option<Box<FileLayers>>,
    },
    /// Aggregate SDK records. Counts include native tool messages.
    History {
        /// User records in the active conversation.
        users: u32,
        /// Assistant records in the active conversation.
        assistants: u32,
        /// Unique subagent histories.
        agents: u32,
        /// Present only when the host enables metadata edits. Never includes the tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(deserialize_with = "crate::value::present")]
        tagged: Option<bool>,
        /// Archive state reported by the SDK.
        archived: bool,
    },
    /// The binding is intact but the optional SDK could not confirm its history.
    HistoryUnavailable {},
    /// Counts verified against an isolated, temporary SDK import.
    Records {
        /// Parent conversation records.
        messages: u32,
        /// Verified child transcripts.
        agents: u32,
        /// Total child conversation records.
        children: u32,
        /// Child assistant records with a public text block.
        replies: u32,
        /// Independent in-memory full and first-message branch checks.
        #[serde(
            rename = "branchPreview",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        #[serde(deserialize_with = "crate::value::present")]
        branch_preview: Option<BranchPreview>,
    },
    /// A failed import check cannot return partial data.
    RecordsUnavailable {},
    /// Native estimate with the pricing warning kept separate.
    Cost {
        /// The native peer lacks pricing for at least one model.
        uncertain: bool,
        /// Native session estimate as displayed by this peer, in USD.
        usd: String,
    },
    /// Fixed offline operations within a disposable CLI installation.
    Cli {
        /// Results apply to the isolated profile only.
        state: SdkState,
    },
    /// Exact offline inventory snapshot. Does not authorize any action.
    Builtins {
        /// Verified only for the observed SDK, CLI and isolated startup profile.
        state: SdkState,
    },
    /// Separate, isolated SDK checks on disposable inputs.
    Sdk {
        /// No setting values, account or process output.
        state: SdkState,
        /// Present only when a separate restricted CLI control sequence also passed.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        controls: Option<bool>,
        /// Both disposable SDK launch paths were also verified.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        launch: Option<bool>,
    },
    /// Restricted server process. No inference request or account identifier.
    Host {
        /// Optional CLI display label, independent of login and help.
        version: Option<String>,
        /// Public credential source category, never a value.
        login: String,
        /// Restricted startup required.
        restricted: bool,
        /// Optional host guide verification for this version.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        help: Option<HostHelp>,
    },
    /// Validated binary version only.
    Version {
        /// Public version label from the running CLI.
        version: String,
    },
    /// A separate inspection never grants invocation rights.
    Commands {
        /// Built-ins available to the restricted command process.
        names: Vec<String>,
        /// Non-public and non-built-in entries omitted.
        hidden: u32,
    },
    /// Disabled in native host settings. Only the operator can enable it.
    McpDisabled,
    /// Connected host-enrolled tools. No host invocation data.
    Mcp {
        /// The selections are valid only on this binding and server generation.
        tools: Vec<McpTool>,
    },
    /// Registered alias and resolved ID pairs, distinct from the active binding.
    Models {
        /// Public alias:resolved ID strings.
        names: Vec<String>,
    },
    /// Public output style names.
    Styles {
        /// Names after an isolated reload.
        names: Vec<String>,
    },
    /// Numeric session fields returned by the current control connection.
    Usage {
        /// Native estimate in USD with bounded decimal precision.
        usd: String,
        /// API duration reported by this process.
        #[serde(rename = "apiMs")]
        api_ms: u32,
        /// Added lines.
        added: u32,
        /// Removed lines.
        removed: u32,
        /// Rate limit availability only, without account information.
        limits: bool,
    },
    /// Hook event catalog and number of configured hooks.
    Hooks {
        /// Public event names.
        events: Vec<String>,
        /// Active entries reported by the peer.
        configured: u32,
        /// Native all-disabled flag.
        disabled: bool,
    },
    /// Restricted inspection result. A held reload did not apply.
    Plugins {
        /// Public names only.
        names: Vec<String>,
        /// Whether Claude Code declined to refresh due to cache impact.
        held: bool,
        /// Errors reported without private diagnostics.
        errors: u32,
        /// Explicit workspace manifest checks independent of the running CLI.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        manifests: Option<Manifests>,
    },
    /// Names reported by the isolated skill reload.
    Skills {
        /// Public names only.
        names: Vec<String>,
    },
    /// Rule counts alone never authorize execution.
    Permissions {
        /// Ask rules.
        ask: u32,
        /// Allow rules.
        allow: u32,
        /// Deny rules.
        deny: u32,
        /// Managed-only policy.
        managed: bool,
    },
}

impl Listing {
    /// Check projected names and collection sizes before display.
    pub fn valid(&self) -> bool {
        let names = match self {
            Self::Config { groups, layers } => {
                return (1..=6).contains(&groups.len())
                    && groups.iter().all(SettingsGroup::valid)
                    && layers.as_ref().is_none_or(|v| v.valid());
            }
            Self::Hooks { events, .. } => events,
            Self::Plugins { names, .. } | Self::Skills { names } => names,
            Self::McpDisabled => return true,
            Self::Mcp { tools } => {
                return tools.len() <= 32
                    && tools.iter().enumerate().all(|(i, item)| {
                        item.valid() && !tools[..i].iter().any(|t| t.name == item.name)
                    });
            }
            Self::Cli { .. } | Self::Builtins { .. } => return true,
            Self::Sdk {
                state,
                controls,
                launch,
            } => {
                if launch.is_some_and(|ok| !ok || *controls != Some(true)) {
                    return false;
                }
                return controls.is_none_or(|ok| ok && *state == SdkState::Verified);
            }
            Self::Host {
                version,
                login,
                restricted,
                ..
            } => {
                return *restricted
                    && matches!(login.as_str(), "environmentKey" | "token")
                    && version.as_deref().is_none_or(super::version_label);
            }
            Self::HistoryUnavailable {} => return true,
            Self::RecordsUnavailable {} => return true,
            Self::Records {
                messages,
                agents,
                children,
                replies,
                ..
            } => {
                return (1..=4096).contains(messages)
                    && *agents <= 32
                    && *children <= 4096
                    && agents <= children
                    && (*agents == 0) == (*children == 0)
                    && replies <= children;
            }
            Self::History {
                users,
                assistants,
                agents,
                ..
            } => {
                return users
                    .checked_add(*assistants)
                    .is_some_and(|n| (1..=4096).contains(&n))
                    && *agents <= 256;
            }
            Self::Version { version } => return super::version_label(version),
            Self::Commands { names, hidden } => {
                if *hidden > 2048 {
                    return false;
                }
                names
            }
            Self::Models { names } => {
                return names.len() <= 256
                    && names.iter().enumerate().all(|(i, name)| {
                        name.split_once(" → ")
                            .or_else(|| name.split_once(':'))
                            .is_some_and(|(alias, id)| {
                                super::model_id(alias) && super::model_id(id)
                            })
                            && !names[..i].contains(name)
                    });
            }
            Self::Styles { names } => names,
            Self::Cost { usd, .. } | Self::Usage { usd, .. } => {
                let (whole, frac) = usd.split_once('.').unwrap_or((usd, "0"));
                return (1..=12).contains(&whole.len())
                    && (whole == "0" || !whole.starts_with('0'))
                    && (1..=12).contains(&frac.len())
                    && whole
                        .bytes()
                        .chain(frac.bytes())
                        .all(|b| b.is_ascii_digit());
            }
            Self::Permissions { .. } => return true,
        };
        names.len() <= 256
            && names.iter().enumerate().all(|(i, n)| {
                (1..=96).contains(&n.len())
                    && n.as_bytes()[0].is_ascii_alphanumeric()
                    && n.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c))
                    && !names[..i].contains(n)
            })
    }
}

/// An observed MCP name and opaque version. This never grants tool access.
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct McpTool {
    /// Fully qualified Claude tool identifier.
    pub name: String,
    /// Bound to the workspace, session, host configuration and executable.
    pub generation: String,
    /// Public resource declared by this tool and explicitly listed on the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
}
impl McpTool {
    /// Validate a fully qualified tool name without interpreting it as a path.
    pub fn parts(name: &str) -> Option<(&str, &str)> {
        let (host, tool) = name.strip_prefix("mcp__")?.split_once("__")?;
        let id = |s: &str, len: usize, special: &[u8]| {
            s.len() <= len
                && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || special.contains(&c))
        };
        (id(host, 32, b"-") && id(tool, 64, b"_-")).then_some((host, tool))
    }
    /// Reject malformed identifiers before any server lookup.
    pub fn valid(&self) -> bool {
        Self::parts(&self.name).is_some_and(|(host, _)| {
            self.resource.as_ref().is_none_or(|uri| {
                uri.len() <= 192
                    && uri
                        .strip_prefix(&format!("ui://{host}/"))
                        .is_some_and(|path| {
                            path.split('/').all(|s| {
                                !s.is_empty()
                                    && s.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
                                    })
                            })
                        })
            })
        }) && self.generation.len() == 64
            && self
                .generation
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }
}

/// An inspection of disposable branches never authorizes real session deletion.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", try_from = "String")]
pub enum BranchPreview {
    /// Both branches were read back, removed and confirmed absent.
    Verified,
    /// At least one check failed.
    Unavailable,
}
impl TryFrom<String> for BranchPreview {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "verified" => Ok(Self::Verified),
            "unavailable" => Ok(Self::Unavailable),
            _ => Err("invalid branch preview"),
        }
    }
}

/// Public inventory for the verified isolated startup only.
/// Columns are source, membership and spelling. Agent appears as Task.
pub const BUILTINS: &str = include_str!("builtins.txt");

/// An offline SDK test says nothing about current model authorization.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", try_from = "String")]
pub enum SdkState {
    /// The host has not enabled this test in this workspace.
    Disabled,
    /// The complete, ordered result matched the pinned scenario.
    Verified,
    /// The result is unknown. No partial success is inferred.
    Unavailable,
}
impl TryFrom<String> for SdkState {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "disabled" => Ok(Self::Disabled),
            "verified" => Ok(Self::Verified),
            "unavailable" => Ok(Self::Unavailable),
            _ => Err("invalid SDK check status"),
        }
    }
}

/// Match the pinned help only after verifying the actual CLI under isolation.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", try_from = "String")]
pub enum HostHelp {
    /// All public topics matched.
    Verified,
    /// Incomplete check. No flags should be presented.
    Unavailable,
}
impl TryFrom<String> for HostHelp {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "verified" => Ok(Self::Verified),
            "unavailable" => Ok(Self::Unavailable),
            _ => Err("invalid host help status"),
        }
    }
}
impl HostHelp {
    /// Static public names. Never populated from process output.
    pub const GUIDE: &'static str = include_str!("guide.txt");
}

/// Result of a strict manifest-only check. No content or diagnostics.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", try_from = "String")]
pub enum Manifest {
    /// File absent at both reads.
    Absent,
    /// Native schema accepted with no warnings.
    Passed,
    /// Native validation errors or warnings.
    Refused,
    /// Unable to check a stable snapshot.
    Unavailable,
}
impl TryFrom<String> for Manifest {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "passed" => Ok(Self::Passed),
            "absent" => Ok(Self::Absent),
            "unavailable" => Ok(Self::Unavailable),
            "refused" => Ok(Self::Refused),
            _ => Err("invalid manifest status"),
        }
    }
}
/// Outcomes do not verify linked resources or enable a plugin.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifests {
    /// Workspace plugin manifest.
    pub plugin: Manifest,
    /// Workspace catalog manifest.
    pub marketplace: Manifest,
}

pub(super) fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A file-only SDK snapshot. Never substitute it for active process policy.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum FileLayers {
    /// Failed, changed or unsupported source. No partial disclosure.
    Unavailable {},
    /// Sources read by one isolated SDK process.
    Read {
        /// User, project, project-local and managed files in order. None means absent.
        groups: [Option<SettingsGroup>; 4],
        /// Known keys in each supplied file that the SDK did not return under that name.
        #[serde(
            rename = "notReturned",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        #[serde(deserialize_with = "crate::value::present")]
        not_returned: Option<Box<[Vec<String>; 4]>>,
        /// SDK merge after filtering escalating project defaults.
        effective: SettingsGroup,
        /// Whether the filter changed the proposed default permission mode.
        filtered: bool,
        /// A positive model name match only. A negative never grants permission.
        denied: bool,
        /// Count only. Native warnings can include sensitive pattern values.
        warnings: u16,
    },
}

fn present_layers<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<FileLayers>>, D::Error> {
    Box::<FileLayers>::deserialize(d).map(Some)
}

impl FileLayers {
    /// Require the same field allowlist as the active settings check.
    pub fn valid(&self) -> bool {
        match self {
            Self::Unavailable {} => true,
            Self::Read {
                groups,
                effective,
                warnings,
                not_returned,
                ..
            } => {
                *warnings <= 1024
                    && effective.valid()
                    && groups.iter().flatten().all(SettingsGroup::valid)
                    && not_returned.as_ref().is_none_or(|rows| {
                        rows.iter().zip(groups).all(|(fields, group)| {
                            SettingsGroup::valid_names(fields)
                                && fields.iter().all(|field| {
                                    group
                                        .as_ref()
                                        .is_some_and(|g| g.fields.binary_search(field).is_err())
                                })
                        })
                    })
            }
        }
    }
}

/// One native settings projection. Unknown field names may contain private data.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SettingsGroup {
    /// Sorted names in the pinned public schema.
    pub fields: Vec<String>,
    /// Number of omitted fields.
    pub hidden: u32,
}
impl SettingsGroup {
    /// Public field vocabulary shared with the isolated host reader.
    pub const FIELDS: &'static str = include_str!("settings.txt");

    /// Known top-level Claude Code 2.1.353 settings only.
    pub fn public(field: &str) -> bool {
        Self::FIELDS.lines().any(|name| name == field)
    }
    fn valid(&self) -> bool {
        Self::valid_names(&self.fields)
    }
    fn valid_names(fields: &[String]) -> bool {
        fields.len() <= 189
            && fields.windows(2).all(|w| w[0] < w[1])
            && fields.iter().all(|field| Self::public(field))
    }
}

#[test]
fn claude_history_only_accepts_a_bound_lookup_and_bounded_counts() {
    assert_eq!(Lookup::shortcut("records").suffix(), "?inspect=records");
    assert!(Lookup::decode(Some("inspect=records&id=other")).is_none());
    assert!(Lookup::decode(Some("inspect=records")).is_some());
    let lookup = Lookup::decode(Some("inspect=history")).expect("history inspection");
    assert_eq!(lookup.suffix(), "?inspect=history");
    assert_eq!(Lookup::shortcut("history").suffix(), lookup.suffix());
    assert!(Lookup::decode(Some("inspect=history&id=other")).is_none());
    let valid = |text| serde_json::from_str::<Listing>(text).is_ok_and(|v| v.valid());
    assert!(valid(r#"{"kind":"historyUnavailable"}"#));
    assert!(!valid(
        r#"{"kind":"historyUnavailable","message":"private"}"#
    ));
    assert!(valid(
        r#"{"kind":"history","users":1,"assistants":2,"agents":0,"archived":false}"#
    ));
    assert!(valid(
        r#"{"kind":"history","users":1,"assistants":2,"agents":0,"archived":false,"tagged":false}"#
    ));
    assert!(!valid(
        r#"{"kind":"history","users":1,"assistants":2,"agents":0,"archived":false,"tagged":null}"#
    ));
    assert!(!valid(
        r#"{"kind":"history","users":1,"assistants":4096,"agents":0,"archived":false}"#
    ));
    assert!(!valid(
        r#"{"kind":"history","users":1,"assistants":1,"agents":0,"archived":false,"summary":"private"}"#
    ));
}

#[test]
fn claude_settings_layers_bind_exact_scopes_and_public_names() {
    assert!(SettingsGroup::public("$schema"));
    assert!(!SettingsGroup::public("$unknown"));
    assert_eq!(SettingsGroup::FIELDS.lines().count(), 189);
    use serde_json::{Value, json};
    let group = json!({"fields":["env"],"hidden":0});
    let valid = json!({"state":"read","groups":[group,null,group,group],"effective":group,"filtered":true,"denied":false,"warnings":0});
    let accepts = |layers: Value| {
        serde_json::from_value::<Listing>(json!({"kind":"config","groups":[group],"layers":layers}))
            .is_ok_and(|r| r.valid())
    };
    assert!(accepts(valid.clone()));
    assert!(accepts(json!({"state":"unavailable"})));
    let mut sample = valid.clone();
    sample["notReturned"] = json!([["deniedModels"], [], [], []]);
    assert!(accepts(sample.clone()));
    for invalid in [
        Value::Null,
        json!([[]]),
        json!([["env"], [], [], []]),
        json!([[], ["model"], [], []]),
        json!([["private"], [], [], []]),
        json!([["model", "model"], [], [], []]),
        json!([["model", "agent"], [], [], []]),
    ] {
        sample["notReturned"] = invalid;
        assert!(!accepts(sample.clone()));
    }
    assert!(!accepts(Value::Null));
    for (key, value) in [
        ("value", json!("private")),
        ("effective", json!({"fields":["private"],"hidden":0})),
        ("groups", json!([group])),
        ("warnings", json!(1025)),
        ("denied", json!(1)),
        ("state", json!("unavailable")),
    ] {
        let mut bad = valid.clone();
        bad[key] = value;
        assert!(!accepts(bad));
    }
}

#[test]
fn claude_host_reports_only_verified_scopes_and_outcomes() {
    use serde_json::{Value, json};
    let accepts = |data: Value| serde_json::from_value::<Listing>(data).is_ok_and(|v| v.valid());
    for state in ["verified", "disabled", "unavailable"] {
        assert!(accepts(json!({"kind":"sdk","state":state})));
        assert!(!accepts(
            json!({"kind":"sdk","state":state,"account":"private"})
        ));
        assert!(!accepts(json!({"kind":"sdk","state":{(state):null}})));
    }
    assert!(accepts(
        json!({"kind":"sdk","state":"verified","controls":true})
    ));
    for value in [Value::Null, json!(false), json!(1), json!("true")] {
        assert!(!accepts(
            json!({"kind":"sdk","state":"verified","controls":value})
        ));
    }
    for (kind, state) in [
        ("sdk", "unavailable"),
        ("sdk", "disabled"),
        ("builtins", "verified"),
    ] {
        assert!(!accepts(json!({"kind":kind,"state":state,"controls":true})));
    }
    assert!(accepts(
        json!({"kind":"sdk","state":"verified","controls":true,"launch":true})
    ));
    for value in [Value::Null, json!(false), json!(1), json!("true")] {
        assert!(!accepts(
            json!({"kind":"sdk","state":"verified","controls":true,"launch":value})
        ));
    }
    for state in ["verified", "unavailable", "disabled"] {
        assert!(!accepts(json!({"kind":"sdk","state":state,"launch":true})));
    }
    assert!(!accepts(json!({"kind":"sdk","state":"other"})));
    assert_eq!(Lookup::shortcut("cli").suffix(), "?inspect=cli");
    for state in ["verified", "disabled", "unavailable"] {
        assert!(accepts(json!({"kind":"cli","state":state})));
        assert!(!accepts(json!({"kind":"cli","state":state,"plugins":[]})));
    }
    assert_eq!(Lookup::shortcut("builtins").suffix(), "?inspect=builtins");
    for state in ["verified", "disabled", "unavailable"] {
        assert!(accepts(json!({"kind":"builtins","state":state})));
        assert!(!accepts(
            json!({"kind":"builtins","state":state,"tools":[]})
        ));
    }
    assert_eq!(Lookup::shortcut("sdk").suffix(), "?inspect=sdk");
    let mut host = json!({"kind":"host","restricted":true,"login":"environmentKey","version":"1.0.0-dev","help":"verified"});
    assert!(accepts(
        json!({"kind":"host","restricted":true,"login":"token","version":null,"help":"verified"})
    ));
    assert!(accepts(host.clone()));
    for bad in [
        json!("other"),
        json!({"verified":null}),
        Value::Null,
        json!(true),
    ] {
        host["help"] = bad;
        assert!(!accepts(host.clone()))
    }
    let mut plugins = json!({"kind":"plugins","names":[],"held":false,"errors":0,"manifests":{"plugin":"refused","marketplace":"passed"}});
    assert!(accepts(plugins.clone()));
    for bad in [
        json!({"plugin":{"passed":null},"marketplace":"refused"}),
        json!({"plugin":"passed"}),
        Value::Null,
        json!({"plugin":"ok","marketplace":"passed"}),
        json!({"plugin":"absent","marketplace":"unavailable","raw":"private"}),
    ] {
        plugins["manifests"] = bad;
        assert!(!accepts(plugins.clone()))
    }
}

#[test]
fn claude_records_preview_cannot_claim_saved_branches() {
    let check = |state: serde_json::Value| {
        let value = serde_json::json!({"kind":"records","messages":1,"agents":0,"children":0,"replies":0,"branchPreview":state});
        serde_json::from_value::<Listing>(value).is_ok_and(|v| v.valid())
    };
    assert!(check("verified".into()) && check("unavailable".into()));
    assert!(!check("saved".into()) && !check(serde_json::Value::Null));
}
