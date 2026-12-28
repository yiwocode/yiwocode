//! Explicit choices for a single turn. Discovery and authorization remain
//! mandatory even for a recognized built-in option.
use super::{
    inspection::ClaudeSession,
    output::{self, Fields},
};
use serde::{Deserialize, Serialize};

/// Public page spelling. The host must separately enroll a trusted, public
/// destination for this workspace. Syntax cannot establish network trust.
pub fn fetch_page(page: &str) -> bool {
    let Some((host, path)) = page
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    let Some((domain, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    page.len() <= 200
        && (2..=63).contains(&suffix.len())
        && suffix.bytes().all(|b| b.is_ascii_lowercase())
        && domain.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && (path.is_empty()
            || path
                .strip_suffix('/')
                .unwrap_or(path)
                .split(['/', '.'])
                .all(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                }))
}

/// Known built-in output styles. Do not enumerate installed custom files.
pub const STYLES: &[&str] = &["default", "Concise", "Proactive", "Explanatory", "Learning"];
/// Built-in roles selectable without loading a user-supplied definition.
pub const AGENTS: &[&str] = &["claude", "Explore", "Plan", "general-purpose"];

/// Versioned public skills that support single-turn text instructions.
pub const SKILLS: &[&str] = &[
    "batch",
    "claude-api",
    "dataviz",
    "deep-research",
    "doctor",
    "fewer-permission-prompts",
    "loop",
    "plugin-authoring",
    "run",
    "run-skill-generator",
    "simplify",
    "update-config",
    "verify",
    "workflow-authoring",
];

/// Explicit selections only. Never add these names to the default coding set.
pub const EXTRA_TOOLS: &[&str] = &[
    "Glob",
    "Grep",
    "ListAgents",
    "ReportFindings",
    "ToolSearch",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskUpdate",
];

/// Available together only in a fresh, disposable timer process.
pub const CRON_TOOLS: [&str; 3] = ["CronCreate", "CronDelete", "CronList"];

/// Exactly one validated change to a standard text turn.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    /// Carried only by a native_command part, never by an override.
    #[serde(skip)]
    Local(super::local::Local),
    /// Restore the last complete verified Read for the next edit turn.
    ReadState(String),
    /// Register a strict descendant of the approved project for this turn.
    RepoRoot(String),
    /// Invoke init with read access by request and reviewed CLAUDE.md changes.
    ProjectGuide(bool),
    /// Select a verified native built-in without enabling tools.
    Skill(String),
    /// Enable native file backups and confirm the originating user message.
    FileCheckpoint(bool),
    /// Preview the last bound file checkpoint before a separate decision.
    RewindFiles(String),
    /// USD millionths · estimate checked after response, may exceed · no tools.
    BudgetMicros(u32),
    /// Use the CLI's minimal startup policy for a single tool-free turn.
    Bare(bool),
    /// Exclude dynamic prompt sections on a single tool-free turn.
    ExcludeDynamic(bool),
    /// Replace instructions with outline preset · no tools.
    SystemPreset(String),
    /// Add outline instructions · no tools.
    AppendPreset(String),
    /// Keep tool approvals with the host.
    PermissionPrompts(String),
    /// Offer one reviewed background subagent.
    Delegate(String),
    /// Native reply language for this launch only.
    Language(String),
    /// Require an exact native stdin echo before showing the answer.
    ReplayUser(bool),
    /// Explicitly apply the authorized host model for one request.
    UseModel(String),
    /// Request the native read-only planning mode.
    PermissionMode(String),
    /// Zero asks the CLI to omit extended thinking for this turn.
    ThinkingBudget(u32),
    /// Offer one explicitly approved native background command.
    BackgroundShell(bool),
    /// Review one native Monitor command with a time limit.
    MonitorShell(bool),
    /// Request the one exact host-enrolled public page for this turn.
    WebFetch(String),
    /// Observe session lifecycle callbacks for one explicitly selected turn.
    HookEvents(bool),
    /// Restrict the tools on this turn, with no change to approval requirements.
    ToolSet(Vec<String>),
    /// Apply an explicit native tool exclusion list.
    DenyTools(Vec<String>),
    /// Let the native peer propose a follow-up after a successful answer.
    PromptSuggestions(bool),
    /// Reconnect the selected service and verify the tool again.
    McpReconnect(super::listing::McpTool),
    /// Read a host-listed UI resource as inert text.
    McpRead(super::listing::McpTool),
    /// Call an enrolled tool directly with the approved text part as JSON.
    McpCall(super::listing::McpTool),
    /// Select one host-enrolled tool, without granting a call.
    McpTool(super::listing::McpTool),
    /// Use the selected agent as the main role for this turn.
    Agent(String),
    /// Apply one native response style.
    OutputStyle(String),
    /// Configure the native automatic compaction window.
    AutoCompactTokens(u32),
    /// Require a structured result.
    OutputFields(Fields),
}

impl Choice {
    pub fn cron(&self) -> bool {
        matches!(self,Self::ToolSet(names) if names.as_slice()==CRON_TOOLS)
    }

    /// Keep command admission and dispatch on the same set of keys.
    pub fn field(key: &str) -> bool {
        matches!(
            key,
            "readState"
                | "repoRoot"
                | "projectGuide"
                | "skill"
                | "fileCheckpoint"
                | "rewindFiles"
                | "budgetMicros"
                | "bare"
                | "excludeDynamic"
                | "systemPreset"
                | "appendPreset"
                | "permissionPrompts"
                | "delegate"
                | "language"
                | "replayUser"
                | "outputFields"
                | "agent"
                | "outputStyle"
                | "autoCompactTokens"
                | "denyTools"
                | "promptSuggestions"
                | "toolSet"
                | "mcpReconnect"
                | "mcpRead"
                | "mcpCall"
                | "mcpTool"
                | "hookEvents"
                | "webFetch"
                | "monitorShell"
                | "backgroundShell"
                | "useModel"
                | "permissionMode"
                | "thinkingBudget"
        )
    }
    /// Catalog feature required for this choice.
    pub fn feature(&self) -> &'static str {
        match self {
            Self::Local(op) => op.feature(),
            Self::ReadState(_) => "session.readState.update",
            Self::RepoRoot(_) => "workspace.addRoot",
            Self::ProjectGuide(_) => "nativeCommands.invoke",
            Self::Skill(_) => "skills.invoke",
            Self::FileCheckpoint(_) => "session.checkpoint",
            Self::RewindFiles(_) => "session.rewind",
            Self::BudgetMicros(_) => "cost.budget",
            Self::Bare(_) => "option.bare",
            Self::ExcludeDynamic(_) => "option.excludeDynamicSystemPromptSections",
            Self::SystemPreset(_) => "prompt.system",
            Self::AppendPreset(_) => "prompt.append",
            Self::PermissionPrompts(_) => "option.permissionPrompts",
            Self::Delegate(_) => "agent.delegate",
            Self::Language(_) => "config.session",
            Self::ReplayUser(_) => "option.replayUserMessages",
            Self::UseModel(_) => "model.set",
            Self::PermissionMode(_) => "permission.mode",
            Self::ThinkingBudget(_) => "thinking.level.set",
            Self::WebFetch(_) => "tools.webFetch",
            Self::MonitorShell(_) => "tools.process",
            Self::BackgroundShell(_) => "tools.shell.background",
            Self::HookEvents(_) => "hooks.events",
            Self::McpRead(_) => "mcpServer.resource.read",
            Self::McpReconnect(_) => "mcp.status",
            Self::McpCall(_) | Self::McpTool(_) => "mcp.call",
            Self::DenyTools(_) => "tools.deny",
            Self::PromptSuggestions(_) => "option.promptSuggestions",
            Self::ToolSet(_) => "tools.select",
            Self::Agent(_) => "agent.select",
            Self::OutputStyle(_) => "config.session",
            Self::AutoCompactTokens(_) => "option.autocompact",
            Self::OutputFields(_) => "output.structured",
        }
    }
    /// A single explicitly selected Grok operation. Never pass arbitrary names
    /// to the native tool filter. Unknown names may leave other tools enabled.
    pub fn grok_tool(&self) -> Option<&'static str> {
        let Self::ToolSet(names) = self else {
            return None;
        };
        let [name] = names.as_slice() else {
            return None;
        };
        grok_tool(name)
    }

    /// Check syntax and public limits without granting any capability.
    pub fn valid(&self) -> bool {
        match self {
            Self::Local(op) => op.valid(),
            Self::ReadState(arg) => arg == "latest",
            Self::RepoRoot(path) => {
                path.len() <= 240
                    && path.split(['/', '.']).all(|s| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                    })
            }
            Self::ProjectGuide(b) => *b,
            Self::Skill(name) => SKILLS.contains(&name.as_str()),
            Self::FileCheckpoint(enabled) => *enabled,
            Self::RewindFiles(which) => which == "latest",
            Self::BudgetMicros(n) => (1..=1_000_000).contains(n),
            Self::Bare(b) | Self::ExcludeDynamic(b) => *b,
            Self::SystemPreset(s) | Self::AppendPreset(s) => s == "outline",
            Self::PermissionPrompts(s) => s == "host",
            Self::Delegate(s) => s == "general-purpose",
            Self::Language(s) => matches!(s.as_str(), "English" | "Chinese"),
            Self::ReplayUser(s) => *s,
            Self::UseModel(s) => s == "current",
            Self::PermissionMode(mode) => mode == "plan",
            Self::ThinkingBudget(n) => *n == 0,
            Self::WebFetch(page) => fetch_page(page),
            Self::MonitorShell(enabled)
            | Self::BackgroundShell(enabled)
            | Self::HookEvents(enabled) => *enabled,
            Self::McpRead(item) => item.valid() && item.resource.is_some(),
            Self::McpReconnect(item) | Self::McpCall(item) | Self::McpTool(item) => item.valid(),
            Self::PromptSuggestions(_) => true,
            _ if self.grok_tool().is_some() => true,
            _ if self.cron() => true,
            Self::ToolSet(names) if names.iter().any(|s| s == "NotebookEdit") => {
                names.len() == 2 && names.iter().any(|s| s == "Read")
            }
            Self::ToolSet(names)
                if names.as_slice() == ["ScheduleWakeup"]
                    || names.as_slice() == ["WebSearch"]
                    || names.as_slice() == ["Workflow"] =>
            {
                true
            }
            Self::ToolSet(names)
                if names
                    .iter()
                    .any(|n| n == "EnterPlanMode" || n == "ExitPlanMode") =>
            {
                names.len() == 2
                    && names.iter().any(|n| n == "EnterPlanMode")
                    && names.iter().any(|n| n == "ExitPlanMode")
            }
            Self::DenyTools(names) | Self::ToolSet(names) => {
                let select = matches!(self, Self::ToolSet(_));
                (select || !names.is_empty())
                    && names.len() <= 5 + EXTRA_TOOLS.len()
                    && names.iter().enumerate().all(|(i, name)| {
                        let allowed = matches!(
                            name.as_str(),
                            "Read" | "Edit" | "Write" | "Bash" | "AskUserQuestion"
                        ) || select && EXTRA_TOOLS.contains(&name.as_str());
                        allowed && !names[..i].contains(name)
                    })
                    && (!names.iter().any(|s| s == "ToolSearch")
                        || names.iter().any(|s| s.starts_with("Task")))
            }
            Self::Agent(name) => AGENTS.contains(&name.as_str()),
            Self::OutputStyle(name) => STYLES.contains(&name.as_str()),
            Self::AutoCompactTokens(tokens) => (100_000..=1_000_000).contains(tokens),
            Self::OutputFields(fields) => fields.valid(),
        }
    }
    /// Check current observations before accepting the command.
    pub fn available(&self, info: &ClaudeSession) -> bool {
        self.valid()
            && match self {
                _ if self.grok_tool().is_some() => false,
                _ if self.cron() => info.resumed,
                Self::Local(op) if !op.claude_local() => false,
                Self::Local(op) if op.history_edit() => {
                    info.resumed
                        && info.history_probe
                        && info.listing.as_ref().is_some_and(|v| op.applicable(v))
                }
                Self::Local(op) => {
                    info.resumed && info.session_actions.iter().any(|name| name == op.name())
                }
                Self::Delegate(name) | Self::Agent(name) => info.agents.contains(name),
                Self::OutputStyle(name) => info.styles.contains(name),
                Self::AutoCompactTokens(n) => info
                    .context
                    .as_ref()
                    .is_none_or(|c| *n <= c.limit && c.auto_compact),
                Self::WebFetch(page) => info.fetch_page.as_ref() == Some(page),
                Self::ThinkingBudget(_) => info.thinking_off,
                Self::ProjectGuide(_) => info.project_guide,
                Self::Skill(name) => info.builtin_skills.contains(name),
                Self::ReadState(_) | Self::RewindFiles(_) => info.resumed,
                Self::RepoRoot(_)
                | Self::FileCheckpoint(_)
                | Self::BudgetMicros(_)
                | Self::Bare(_)
                | Self::ExcludeDynamic(_)
                | Self::SystemPreset(_)
                | Self::AppendPreset(_)
                | Self::PermissionPrompts(_)
                | Self::Language(_)
                | Self::ReplayUser(_)
                | Self::UseModel(_)
                | Self::PermissionMode(_)
                | Self::MonitorShell(_)
                | Self::BackgroundShell(_)
                | Self::HookEvents(_) => true,
                Self::McpRead(_) | Self::McpReconnect(_) | Self::McpCall(_) if !info.resumed => {
                    false
                }
                Self::McpRead(item)
                | Self::McpReconnect(item)
                | Self::McpCall(item)
                | Self::McpTool(item) => {
                    matches!(&info.listing,Some(super::listing::Listing::Mcp{tools}) if tools.contains(item))
                }
                Self::PromptSuggestions(on) => !*on || info.resumed,
                Self::DenyTools(_) | Self::ToolSet(_) | Self::OutputFields(_) => true,
            }
    }
    /// Only named built-ins can consume a text task as command arguments.
    pub fn prompt_command(&self) -> Option<&str> {
        match self {
            Self::ProjectGuide(true) => Some("init"),
            Self::Skill(name) => Some(name),
            _ => None,
        }
    }
    /// The current discovery selection, including its opaque registration.
    pub fn mcp(&self) -> Option<&super::listing::McpTool> {
        match self {
            Self::McpRead(item)
            | Self::McpReconnect(item)
            | Self::McpCall(item)
            | Self::McpTool(item) => Some(item),
            _ => None,
        }
    }
    /// A control call requires a single bounded JSON object, never a model prompt.
    pub fn arguments(text: &str) -> Option<serde_json::Value> {
        if text.len() > 4096 {
            return None;
        }
        crate::checked_json(text.as_bytes())
            .ok()
            .filter(serde_json::Value::is_object)
    }
    /// A local script runs as a single supervised task, never mixed with other tools.
    pub fn workflow(&self) -> bool {
        matches!(self,Self::ToolSet(names) if names.as_slice()==["Workflow"])
    }
    /// The server must separately authorize command execution for an explicit request.
    pub fn requires_shell(&self) -> bool {
        matches!(self, Self::BackgroundShell(true) | Self::MonitorShell(true))
            || self.workflow()
            || matches!(self,Self::ToolSet(names) if names.iter().any(|n|n=="Bash"))
    }
    /// Roles that exclude edits and shell access for the turn.
    pub fn read_only(&self) -> bool {
        matches!(
            self,
            Self::WebFetch(_)
                | Self::RepoRoot(_)
                | Self::Skill(_)
                | Self::PermissionMode(_)
                | Self::RewindFiles(_)
        ) || matches!(self,Self::Agent(name) if matches!(name.as_str(),"Explore"|"Plan"))
    }
}

/// Claude trims outer whitespace in the native command receipt. Reject
/// ambiguous input before submission while retaining all internal spacing.
pub fn skill_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 16384
        && text.trim() == text
        && !text.contains(['\r', '\0', '@'])
        && !text.starts_with('/')
        && !text.contains("<command-")
        && !text.contains("</command-")
}

/// Consume one command and one argument. Keep the remainder as task text.
pub fn parse(text: &str) -> Option<(Choice, &str)> {
    let (command, rest) = text.trim_start().split_once(' ')?;
    if command == "/cron" && !rest.trim().is_empty() {
        return Some((Choice::ToolSet(CRON_TOOLS.map(String::from).to_vec()), rest));
    }
    if command == "/wake" && !rest.trim().is_empty() {
        return Some((Choice::ToolSet(vec!["ScheduleWakeup".into()]), rest));
    }
    if command == "/report" && !rest.trim().is_empty() {
        return Some((
            Choice::ToolSet(vec!["Read".into(), "ReportFindings".into()]),
            rest,
        ));
    }
    if command == "/rewind" && rest == "latest" {
        return Some((Choice::RewindFiles(rest.into()), rest));
    }
    let (arg, prompt) = rest.split_once(char::is_whitespace)?;
    if prompt.trim().is_empty() {
        return None;
    }
    if let Some(action) = super::shortcuts::action(command.strip_prefix('/')?)
        && !action.presets.is_empty()
    {
        let preset = action.presets.iter().find(|p| p.argument == arg)?;
        return (preset.choice.valid() && preset.choice.feature() == action.feature)
            .then(|| (preset.choice.clone(), prompt));
    }
    let choice = match command {
        "/deny-tools" => Choice::DenyTools(arg.split(',').map(str::to_owned).collect()),
        "/suggest" if matches!(arg, "on" | "off") => Choice::PromptSuggestions(arg == "on"),
        "/tools" => Choice::ToolSet(if arg == "none" {
            Vec::new()
        } else {
            arg.split(',').map(str::to_owned).collect()
        }),
        "/read-state" => Choice::ReadState(arg.into()),
        "/root" => Choice::RepoRoot(arg.into()),
        "/init" if arg == "project" && skill_text(prompt) => Choice::ProjectGuide(true),
        "/skill" if skill_text(prompt) => Choice::Skill(arg.into()),
        "/budget" if !arg.starts_with('0') && arg.bytes().all(|b| b.is_ascii_digit()) => {
            Choice::BudgetMicros(arg.parse().ok()?)
        }
        "/delegate" => Choice::Delegate(arg.into()),
        "/thinking" if arg == "off" => Choice::ThinkingBudget(0),
        "/fetch" if fetch_page(arg) => return Some((Choice::WebFetch(arg.into()), rest)),
        "/monitor" if arg == "shell" => Choice::MonitorShell(true),
        "/job" if arg == "shell" => Choice::BackgroundShell(true),
        "/agent" => Choice::Agent(arg.into()),
        "/style" => Choice::OutputStyle(arg.into()),
        "/autocompact" if arg.bytes().all(|v| v.is_ascii_digit()) && !arg.starts_with('0') => {
            Choice::AutoCompactTokens(arg.parse().ok()?)
        }
        "/json" => Choice::OutputFields(output::parse(text)?.0),
        _ => return None,
    };
    choice.valid().then_some((choice, prompt))
}

#[test]
fn turn_settings_require_explicit_values_and_one_task() {
    let (choice, text) = parse("/fetch https://example.com/ test").unwrap();
    assert_eq!(text, "https://example.com/ test");
    assert_eq!(choice.feature(), "tools.webFetch");
    let value = serde_json::json!({"webFetch":"https://example.com/"});
    assert!(choice == serde_json::from_value(value).unwrap());
    for example in [
        "/delegate general-purpose test",
        "/language Chinese test",
        "/language English test",
        "/read-state latest test",
        "/root libs.v1/src test",
        "/init project test",
        "/skill update-config test",
        "/skill doctor test",
        "/skill run test",
        "/skill loop test",
        "/skill dataviz test",
        "/checkpoint on test",
        "/budget 1 test",
        "/bare on test",
        "/dynamic off test",
        "/system outline test",
        "/append outline test",
        "/prompts host test",
        "/receipt on test",
        "/mode plan test",
        "/use-model current test",
        "/thinking off test",
        "/monitor shell test",
        "/job shell test",
        "/watch hooks test",
        "/suggest on test",
        "/suggest off test",
        "/deny-tools Edit,Write test",
        "/tools none test",
        "/wake test",
        "/cron test",
        "/report test",
        "/tools ScheduleWakeup test",
        "/tools Read,NotebookEdit test",
        "/tools Read,ReportFindings test",
        "/tools EnterPlanMode,ExitPlanMode test",
        "/tools Glob,Grep,ListAgents,ToolSearch,TaskList test",
        "/tools Read,AskUserQuestion test",
        "/agent Explore test",
        "/style Concise test",
        "/autocompact 120000 test",
    ] {
        let (choice, text) = parse(example).unwrap();
        assert_eq!(text, "test");
        assert!(
            serde_json::from_value::<Choice>(serde_json::to_value(&choice).unwrap()).unwrap()
                == choice
        );
    }
    for example in [
        "/delegate custom task",
        "/language Other task",
        "/rewind any",
        "/rewind latest more",
        "/read-state src test",
        "/root /src test",
        "/root ../src test",
        "/root a//b test",
        "/root .git test",
        "/tools ReportFindings,ReportFindings test",
        "/deny-tools ReportFindings test",
        "/tools ScheduleWakeup,Bash test",
        "/tools CronCreate test",
        "/tools CronList,CronDelete,CronCreate test",
        "/tools ScheduleWakeup,ScheduleWakeup test",
        "/tools EnterPlanMode test",
        "/tools ExitPlanMode test",
        "/tools EnterPlanMode,ExitPlanMode,Write test",
        "/tools NotebookEdit test",
        "/tools NotebookEdit,Read,Write test",
        "/deny-tools NotebookEdit test",
        "/tools ToolSearch test",
        "/tools ToolSearch,Read test",
        "/init user test",
        "/init project inspect @example.txt",
        "/skill doctor inspect @example.txt",
        "/init project /task",
        "/skill debug test",
        "/skill code-review test",
        "/skill custom test",
        "/skill dataviz  test",
        "/skill dataviz /goal",
        "/checkpoint off test",
        "/budget +1 test",
        "/budget 0 test",
        "/budget 1000001 test",
        "/bare off task",
        "/dynamic on task",
        "/system any task",
        "/append bad task",
        "/prompts none task",
        "/receipt off task",
        "/tools Read,Read task",
        "/mode acceptEdits task",
        "/use-model unknown task",
        "/thinking on task",
        "/fetch https://example.com task",
        "/fetch http://example.com/ task",
        "/fetch https://localhost/ task",
        "/fetch https://127.0.0.1/ task",
        "/fetch https://a.test:888/ task",
        "/fetch https://john@site.com/ task",
        "/fetch https://site.com/?key=X task",
        "/fetch https://site.com/#x task",
        "/fetch https://site.com/../x task",
        "/fetch https://site.com/%2e task",
        "/fetch https://site.com.evil/./ task",
        "/fetch https://-site.com/ task",
        "/fetch https://site-.com/ task",
        "/fetch https://site.com//a task",
        "/fetch https://site.com/a/../b task",
        "/monitor ws task",
        "/monitor shell",
        "/job auto task",
        "/watch command task",
        "/suggest once task",
        "/deny-tools Read,Read task",
        "/tools Other task",
        "/tools Read, task",
        "/agent Unknown task",
        "/style Concise  ",
        "/autocompact +100000 task",
        "/autocompact 90000 task",
        "/agent Plan",
    ] {
        assert!(parse(example).is_none());
    }
}

#[test]
fn web_search_uses_the_shared_explicit_selection_without_other_tools() {
    let (script, _) = parse("/tools Workflow sample").unwrap();
    assert!(script.workflow() && script.requires_shell());
    assert!(!Choice::ToolSet(vec!["Workflow".into(), "Bash".into()]).valid());
    assert!(!Choice::DenyTools(vec!["Workflow".into()]).valid());
    let (choice, text) = parse("/tools WebSearch public question").unwrap();
    assert!(matches!(choice, Choice::ToolSet(ref names) if names.as_slice()==["WebSearch"]));
    assert_eq!(text, "public question");
    assert!(!Choice::ToolSet(vec!["Read".into(), "WebSearch".into()]).valid());
    assert!(!Choice::DenyTools(vec!["WebSearch".into()]).valid());
}

/// The host rechecks availability for each turn. No general flag forwarding.
pub fn grok_tool(name: &str) -> Option<&'static str> {
    [
        "list_dir",
        "grep",
        "todo_write",
        "web_fetch",
        "ask_user_question",
    ]
    .into_iter()
    .find(|v| *v == name)
}
#[test]
fn one_grok_tool_cannot_be_mixed_or_excluded() {
    for name in [
        "list_dir",
        "grep",
        "todo_write",
        "web_fetch",
        "ask_user_question",
    ] {
        let input = format!("/tools {name} public task");
        let (choice, prompt) = parse(&input).unwrap();
        assert_eq!(choice.grok_tool(), Some(name));
        assert_eq!(prompt, "public task");
        assert!(!Choice::DenyTools(vec![name.into()]).valid());
        assert!(!Choice::ToolSet(vec![name.into(), "Read".into()]).valid());
    }
}
