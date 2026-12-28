//! Evidence for one authorized native binding. Release the service while
//! inspecting the host, then rebuild and compare the entire authorized scope.

use super::{
    LoginFlow, PasswordSession,
    onboarding::Host,
    projects::{Error, ProjectResult},
    sessions::SessionStore,
};
use crate::domain::{
    authorization::SessionId,
    native::{Probe, Provider, Status},
};
use std::sync::Arc;
use yiwocode_protocol::capabilities::{Catalog, FEATURES, Offer, Origin, Sources};
use yiwocode_protocol::native::listing::Lookup;

#[derive(PartialEq, Eq)]
pub(crate) struct Scope {
    pub read_state: bool,
    pub rewind: bool,
    pub forkable: bool,
    pub pi_compactable: bool,
    pub grok_compactable: bool,
    pub session: SessionId,
    pub binding: String,
    pub profile: String,
    pub profile_revision: i64,
    pub service_revision: i64,
    pub session_choice: bool,
    pub provider: Provider,
    pub model: String,
    pub effort: String,
    pub revision: i64,
    pub generation: String,
    pub state: String,
    pub held: bool,
    pub resident: bool,
    pub approval: Option<bool>,
    pub question: Option<String>,
    pub correlated: bool,
    pub steer: bool,
    pub imported: bool,
    pub observed_mcp: Vec<String>,
    pub pending_mcp: bool,
    pub acp_observed: crate::domain::native::AcpObservations,
    pub pending_codex: Option<&'static str>,
    pub observed_usage: Vec<&'static str>,
    // None denotes the text-only transport. An empty list awaits a live inventory.
    pub agy_tools: Option<Vec<&'static str>>,
}

use yiwocode_protocol::native::{inspection::ClaudeSession, tree::Tree};

#[derive(Default)]
pub(crate) struct PiReading {
    pub defaults: Option<yiwocode_protocol::native::defaults::TurnDefaults>,
    pub invalid_resource: bool,
    pub resources: Vec<yiwocode_protocol::native::resource::Resource>,
    pub cycle: Vec<yiwocode_protocol::native::cycle::Choice>,
    pub tools: Vec<&'static str>,
    pub compactable: bool,
    pub reportable: bool,
    pub tree: Option<Tree>,
}

use yiwocode_protocol::native::host::AgyHost;
#[derive(Default)]
pub(crate) struct Details {
    pub grok_agent_host: bool,
    pub grok_plan: bool,
    pub grok_context: Option<(u32, u32)>,
    pub agy_schema: bool,
    pub agy_plan: bool,
    pub claude: Option<ClaudeSession>,
    pub pi: PiReading,
    pub agy_role: Option<yiwocode_protocol::native::host::AgyRole>,
    pub agy: Option<AgyHost>,
}

pub(crate) type Inspection =
    std::pin::Pin<Box<dyn std::future::Future<Output = (Probe, Details)> + Send>>;

pub(crate) type Download = std::pin::Pin<
    Box<dyn std::future::Future<Output = ProjectResult<zeroize::Zeroizing<Vec<u8>>>> + Send>,
>;
pub(crate) type Exporter =
    Box<dyn FnOnce(yiwocode_protocol::native::export::Format) -> Download + Send>;

pub(crate) struct Plan {
    pub exporter: Option<Exporter>,
    pub inspection: Option<Box<dyn FnOnce(Lookup) -> Inspection + Send>>,
    pub scope: Scope,
    pub host: Arc<dyn Host>,
}

pub(crate) struct Reading {
    grok: super::onboarding::GrokOptions,
    details: Details,
    probe: Probe,
    workspace_tools: bool,
}

pub(crate) struct Report {
    pub agy_role: Option<yiwocode_protocol::native::host::AgyRole>,
    pub grok_plan: bool,
    pub grok_context: Option<(u32, u32)>,
    pub agy: Option<AgyHost>,
    pub defaults: Option<yiwocode_protocol::native::defaults::TurnDefaults>,
    pub resources: Vec<yiwocode_protocol::native::resource::Resource>,
    pub pi_cycle: Vec<yiwocode_protocol::native::cycle::Choice>,
    pub tree: Option<Tree>,
    pub claude: Option<ClaudeSession>,
    pub scope: Scope,
    pub status: Status,
    pub version: Option<String>,
    pub catalog: Catalog,
    pub literal: bool,
}

impl Report {
    pub(crate) fn check(self, command: &super::commands::Submission) -> ProjectResult<String> {
        use super::commands::Intent;
        use yiwocode_protocol::capabilities::Decision;
        if self.scope.session != command.session || self.scope.revision != command.expected_revision
        {
            return Err(Error::Conflict);
        }
        if self.status != Status::Ready {
            return Err(match self.status {
                Status::Unavailable => Error::Busy,
                _ => Error::Unsupported,
            });
        }
        let name = match command.intent {
            Intent::Subagent => "agent.delegate",
            Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::Local(ref local))
                if (self.scope.provider == Provider::Codex && local.codex_local()
                    || self.scope.provider == Provider::Pi && local.pi_local()
                    || self.scope.provider == Provider::Rpi && local.rpi_local())
                    && !matches!(local, yiwocode_protocol::native::local::Local::Navigate(_)) =>
            {
                local.feature()
            }
            Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::Local(
                yiwocode_protocol::native::local::Local::Navigate(ref argument),
            )) if self.scope.provider == Provider::Pi => {
                let nav = yiwocode_protocol::native::tree::Navigation::parse(argument)
                    .ok_or(Error::Invalid)?;
                if !self
                    .tree
                    .as_ref()
                    .is_some_and(|tree| tree.navigable(nav.position, nav.summarize))
                {
                    return Err(Error::Invalid);
                }
                "session.tree.navigate"
            }
            Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::PermissionMode(
                ref mode,
            )) if matches!(self.scope.provider, Provider::Agy | Provider::Grok)
                && mode == "plan" =>
            {
                "permission.mode"
            }
            Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::OutputFields(
                ref fields,
            )) if matches!(self.scope.provider, Provider::Agy | Provider::Grok)
                && fields.valid() =>
            {
                "output.structured"
            }
            Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::AppendPreset(
                ref name,
            )) if self.scope.provider == Provider::Grok && name == "outline" => "prompt.append",
            Intent::NativeChoice(ref choice)
                if self.scope.provider == Provider::Grok && choice.grok_tool().is_some() =>
            {
                if choice.grok_tool() == Some("list_dir")
                    && !self
                        .catalog
                        .features
                        .get("tools.listDirectory")
                        .is_some_and(|f| f.integration == Decision::Available)
                {
                    return Err(Error::Unsupported);
                }
                "tools.select"
            }
            Intent::NativeChoice(ref choice)
                if self.claude.as_ref().is_some_and(|v| choice.available(v)) =>
            {
                if choice.requires_shell()
                    && !self
                        .catalog
                        .features
                        .get("tools.shell")
                        .is_some_and(|row| row.effective == Decision::Available)
                {
                    return Err(Error::Unsupported);
                }
                choice.feature()
            }
            Intent::TextStart(None) => "turn.start",
            // Platform queue admission checks text transport now and checks
            // the actual native receiver again before sending after the turn.
            Intent::Queue(_) => "input.text",
            _ => return Err(Error::Unsupported),
        };
        let row = self.catalog.features.get(name).ok_or(Error::Unsupported)?;
        if row.effective != Decision::Available {
            return Err(Error::Busy);
        }
        Ok(self.scope.binding)
    }
}

impl<S: SessionStore> LoginFlow<S> {
    pub(crate) async fn capability_plan(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
    ) -> ProjectResult<Plan> {
        self.require_access(actor, actor.binding)?;
        self.store
            .capability_plan(actor, session, &*self.clock)
            .await
    }
}

impl Plan {
    pub(crate) async fn export(
        &mut self,
        request: &yiwocode_protocol::native::export::Request,
    ) -> ProjectResult<zeroize::Zeroizing<Vec<u8>>> {
        if self.scope.binding != request.binding_id
            || self.scope.revision != request.expected_revision
            || self.scope.state != "idle"
            || self.scope.held
        {
            return Err(Error::Conflict);
        }
        let export = self.exporter.take().ok_or(Error::Unsupported)?;
        export(request.format).await
    }

    pub(crate) fn verify_export(self, current: Self) -> ProjectResult<()> {
        if self.scope != current.scope || current.exporter.is_none() {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) async fn inspect(&mut self, context: Lookup) -> ProjectResult<Reading> {
        static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let _permit = PROBES.try_acquire().map_err(|_| super::Failure::Busy)?;
        let (probe, details) = match self.inspection.take() {
            Some(inspect) => inspect(context).await,
            None => (
                self.host.probe(self.scope.provider).await,
                Details::default(),
            ),
        };
        let workspace_tools = probe.status == Status::Ready
            && match self.scope.provider {
                Provider::Rpi if self.scope.imported => false,
                Provider::Pi | Provider::Rpi => {
                    self.host.workspace_tools(self.scope.provider).await
                }
                Provider::Claude => self.host.claude_shell().await,
                _ => false,
            };
        let grok = if self.scope.provider == Provider::Grok
            && self.scope.state == "idle"
            && !self.scope.held
            && probe.status == Status::Ready
        {
            self.host.grok_options().await
        } else {
            Default::default()
        };
        Ok(Reading {
            grok,
            details,
            probe,
            workspace_tools,
        })
    }
    pub(crate) fn release(self, current: Self, reading: Reading) -> ProjectResult<Report> {
        if self.scope != current.scope {
            return Err(Error::Conflict);
        }
        Ok(self.scope.report(reading))
    }
}

impl Scope {
    fn report(mut self, reading: Reading) -> Report {
        let Reading {
            grok,
            details:
                Details {
                    claude,
                    pi,
                    agy,
                    agy_role,
                    agy_schema,
                    agy_plan,
                    grok_plan,
                    grok_agent_host,
                    grok_context,
                },
            mut probe,
            workspace_tools,
        } = reading;
        if self.provider == Provider::Codex && self.session_choice {
            probe.include_codex_selection(&self.model, &self.effort, self.service_revision);
        }
        let mut cycle = pi.cycle;
        if self.provider == Provider::Rpi && !self.imported && self.profile_revision > 1 {
            cycle = probe
                .models
                .iter()
                .filter(|m| m.service_revision == Some(self.profile_revision))
                .map(|m| yiwocode_protocol::native::cycle::Choice {
                    id: m.id.clone(),
                    efforts: m.efforts.clone(),
                })
                .collect();
            if let Some(current) = cycle.iter().position(|m| m.id == self.model) {
                cycle.rotate_left(current);
            }
            if !yiwocode_protocol::native::cycle::valid(&cycle, &self.model) {
                cycle.clear()
            }
        }
        let tree = pi
            .tree
            .filter(|_| matches!(self.provider, Provider::Pi | Provider::Rpi));
        self.pi_compactable &= pi.compactable;
        let workspace_tools = workspace_tools && !(self.provider == Provider::Rpi && self.imported);
        let selected = probe
            .models
            .iter()
            .find(|m| m.id == self.model && m.efforts.contains(&self.effort));
        let acp = self.provider == Provider::Acp;
        let status = match probe.status {
            Status::Ready if acp && probe.profile_revision != Some(self.profile_revision) => {
                Status::Unsupported
            }
            Status::Ready
                if matches!(
                    self.provider,
                    Provider::Pi | Provider::Rpi | Provider::Codex
                ) && selected
                    .is_some_and(|m| m.service_revision.unwrap_or(1) != self.service_revision) =>
            {
                Status::Unsupported
            }
            Status::Ready if !self.resident => Status::Unavailable,
            Status::Ready if selected.is_none() => Status::MissingModel,
            status => status,
        };
        let ready = status == Status::Ready;
        let text = selected.is_some_and(|m| m.inputs.contains(&"text"));
        let idle = self.state == "idle" && !self.held;
        // Changes outside the snapshot must invalidate a previous selection too.
        use sha2::{Digest, Sha256};
        let mut stamp = Sha256::new();
        for field in [
            &self.generation,
            &self.state,
            self.question.as_deref().unwrap_or_default(),
            self.pending_codex.unwrap_or_default(),
        ] {
            stamp.update((field.len() as u64).to_be_bytes());
            stamp.update(field.as_bytes());
        }
        for name in &self.observed_mcp {
            stamp.update((name.len() as u64).to_be_bytes());
            stamp.update(name.as_bytes());
        }
        let defaults = pi.defaults.filter(|_| {
            (self.provider == Provider::Pi || (self.provider == Provider::Rpi && workspace_tools))
                && ready
                && idle
        });
        if let Some(policy) = &defaults {
            use yiwocode_protocol::native::defaults::DeliveryMode::All;
            stamp.update([
                policy.retry as u8,
                policy.auto_compact as u8,
                (policy.steer == All) as u8,
                (policy.follow_up == All) as u8,
            ]);
            stamp.update([pi.reportable as u8, policy.host_tools.len() as u8]);
            for name in &policy.host_tools {
                stamp.update([name.len() as u8]);
                stamp.update(name.as_bytes());
            }
        }
        for r in &pi.resources {
            stamp.update(r.revision.as_bytes());
        }
        for row in &cycle {
            stamp.update((row.id.len() as u64).to_be_bytes());
            stamp.update(row.id.as_bytes());
            for level in &row.efforts {
                stamp.update([level.len() as u8]);
                stamp.update(level.as_bytes());
            }
        }
        for name in &pi.tools {
            stamp.update([name.len() as u8]);
            stamp.update(name.as_bytes());
        }
        stamp.update([
            self.read_state as u8,
            self.rewind as u8,
            self.forkable as u8,
            self.pi_compactable as u8,
            self.grok_compactable as u8,
            tree.is_some() as u8,
            self.imported as u8,
            self.pending_mcp as u8,
            status as u8,
            self.provider as u8,
            self.held as u8,
            self.approval.is_some() as u8,
            (self.approval == Some(true)) as u8,
            self.correlated as u8,
            self.steer as u8,
            workspace_tools as u8,
            text as u8,
            selected.is_some_and(|m| m.inputs.contains(&"image")) as u8,
            selected.is_some_and(|m| m.inputs.contains(&"audio")) as u8,
        ]);
        if self.provider == Provider::Claude
            && let Some(model) = selected
        {
            if let Some(info) = &claude {
                stamp.update([
                    info.project_guide as u8,
                    info.fork_pending as u8,
                    info.resumed as u8,
                    info.history_probe as u8,
                    info.context.is_some() as u8,
                ]);
                if let Some(c) = &info.context {
                    stamp.update([c.auto_compact as u8]);
                    stamp.update(c.used.to_be_bytes());
                    stamp.update(c.limit.to_be_bytes());
                }
                for number in [info.commands, info.mcp_servers] {
                    stamp.update(number.to_be_bytes());
                }
                if let Some(list) = &info.listing
                    && let Ok(bytes) = serde_json::to_vec(list)
                {
                    stamp.update((bytes.len() as u64).to_be_bytes());
                    stamp.update(bytes);
                }
                stamp.update(info.style.as_bytes());
                for names in [
                    &info.agents,
                    &info.settings,
                    &info.styles,
                    &info.session_actions,
                    &info.builtin_skills,
                ] {
                    stamp.update([names.len() as u8]);
                    for name in names {
                        stamp.update([name.len() as u8]);
                        stamp.update(name.as_bytes());
                    }
                }
                stamp.update(info.applied_effort.as_bytes());
            }
            for level in &model.efforts {
                stamp.update((level.len() as u64).to_be_bytes());
                stamp.update(level.as_bytes());
            }
        }
        if self.provider == Provider::Grok {
            stamp.update([
                u8::from(cfg!(any(target_os = "linux", windows))),
                u8::from(grok.rules),
                u8::from(grok.selection),
                u8::from(grok.bundled_directory),
                u8::from(grok.fork),
                u8::from(grok_agent_host),
                u8::from(grok_plan),
                u8::from(grok_context.is_some()),
                u8::from(grok.plan),
                u8::from(grok.schema),
            ]);
        }
        if self.provider == Provider::Agy {
            stamp.update([
                u8::from(self.agy_tools.is_some()),
                u8::from(agy_schema),
                u8::from(agy_plan),
            ]);
        }
        for feature in self
            .agy_tools
            .iter()
            .flatten()
            .chain(self.observed_usage.iter())
        {
            stamp.update((feature.len() as u64).to_be_bytes());
            stamp.update(feature.as_bytes());
        }
        self.generation = data_encoding::HEXLOWER.encode(&stamp.finalize());
        // Only verified features of this particular transport. CLI inventory
        // alone is never positive evidence. ACP must have completed initialize.
        let mut absent = Vec::new();
        let mut supplied = vec!["turn.start", "input.text", "interrupt"];
        let mut implemented = supplied.clone();
        let mut enabled = Vec::new();
        if !self.held && self.state != "unknown" {
            enabled.push("input.text");
        }
        if idle {
            enabled.push("turn.start");
        }
        if matches!(
            self.state.as_str(),
            "running" | "waiting_approval" | "waiting_input" | "accepted"
        ) {
            enabled.push("interrupt");
        }
        // Readings are observable during a turn. They never guarantee a
        // particular message, measurement or visible thinking delta.
        let mut observations = vec!["stream", "output.text"];
        match self.provider {
            Provider::Pi | Provider::Rpi | Provider::Claude => {
                observations.extend(["thinking.status", "thinking.text"])
            }
            Provider::Acp => {
                if self.acp_observed.thinking {
                    observations.push("thinking.text");
                }
                if self.acp_observed.context {
                    observations.extend(["context.used", "context.limit"]);
                }
                if self.acp_observed.tools {
                    observations.push("toolEvents");
                }
            }
            Provider::Grok => {
                implemented.extend([
                    "session.fork",
                    "session.compact.start",
                    "context.used",
                    "context.limit",
                    "usage",
                    "usage.input",
                    "usage.output",
                    "usage.thinking",
                    "usage.cacheRead",
                    "usage.cacheWrite",
                    "usage.total",
                ]);
                if idle && ready && self.forkable {
                    observations.extend(self.observed_usage.iter().copied());
                    if grok_context.is_some() {
                        observations.extend(["context.used", "context.limit"]);
                    }
                }
                if self.grok_compactable {
                    supplied.push("session.compact.start");
                    if idle && ready {
                        enabled.push("session.compact.start");
                    }
                }
                if grok.selection {
                    if !grok.bundled_directory && !grok_agent_host {
                        implemented.push("tools.listDirectory");
                    }
                    implemented.extend(["tools.search", "tools.manageTask", "tools.webFetch"]);
                }
                if grok.selection && idle && ready && !grok_plan {
                    implemented.push("tools.select");
                    supplied.push("tools.select");
                    enabled.push("tools.select");
                }
                if grok.rules && idle && ready {
                    implemented.push("prompt.append");
                    supplied.push("prompt.append");
                    enabled.push("prompt.append");
                }
                if grok.plan && idle && ready {
                    implemented.extend(["permission.mode", "execution.mode"]);
                    supplied.extend(["permission.mode", "execution.mode"]);
                    enabled.extend(["permission.mode", "execution.mode"]);
                }
                if grok.schema && idle && ready {
                    implemented.extend(["output.schema", "output.structured"]);
                    supplied.extend(["output.schema", "output.structured"]);
                    enabled.extend(["output.schema", "output.structured"]);
                }
                if grok.fork && !grok_agent_host {
                    supplied.push("session.fork");
                    if idle && ready && self.forkable {
                        enabled.push("session.fork");
                    }
                }
                observations.push("thinking.text");
                if cfg!(any(target_os = "linux", windows)) {
                    observations.push("toolEvents");
                    let tools = ["tools.read", "tools.edit", "tools.write", "tools.shell"];
                    implemented.extend(tools);
                    supplied.extend(tools);
                }
            }
            Provider::Codex => observations.push("thinking.status"),
            Provider::Agy => {
                implemented.extend([
                    "usage",
                    "usage.input",
                    "usage.output",
                    "usage.thinking",
                    "usage.cacheRead",
                    "usage.total",
                ]);
                observations.extend(self.observed_usage.iter().copied());
                if agy_plan && idle {
                    implemented.extend(["permission.mode", "execution.mode"]);
                    supplied.extend(["permission.mode", "execution.mode"]);
                    enabled.extend(["permission.mode", "execution.mode"]);
                }
                if agy_schema && idle {
                    implemented.extend(["output.schema", "output.structured"]);
                    supplied.extend(["output.schema", "output.structured"]);
                    enabled.extend(["output.schema", "output.structured"]);
                }
                if let Some(view) = &agy
                    && idle
                {
                    for (known, key) in [
                        (view.quota.is_some(), "account.quota"),
                        (view.conversation_listed.is_some(), "command.conversations"),
                        (view.plugins.is_some(), "plugin.list"),
                        (view.mcp.is_some(), "mcp.list"),
                        (view.has_agents.is_some(), "agent.list"),
                        (view.daemon_active.is_some(), "remoteControl.status.read"),
                    ] {
                        if known {
                            observations.push(key);
                        }
                    }
                }
                if let Some(tools) = &self.agy_tools {
                    observations.push("toolEvents");
                    // Discovery proves the model can request a tool. Only AGY
                    // knows the permission decision for a particular operation.
                    implemented.extend([
                        "tools.read",
                        "tools.edit",
                        "tools.write",
                        "tools.shell",
                        "tools.webSearch",
                        "tools.runWorkflow",
                        "tools.manageTask",
                        "agent.background.manage",
                        "agent.delegate",
                    ]);
                    supplied.extend(tools.iter().copied());
                }
            }
        }
        if self.provider == Provider::Pi {
            observations.extend(["context.used", "context.limit"]);
        }
        if self.provider == Provider::Codex {
            observations.extend([
                "context.limit",
                "event.item.started",
                "event.item.completed",
                "event.item.commandExecution.outputDelta",
                "event.item.commandExecution.terminalInteraction",
                "event.item.fileChange.outputDelta",
                "event.item.fileChange.patchUpdated",
                "event.turn.diff.updated",
                "event.turn.plan.updated",
            ]);
            let requests = [
                "item.commandExecution.requestApproval",
                "item.fileChange.requestApproval",
                "item.permissions.requestApproval",
                "item.tool.requestUserInput",
            ];
            supplied.extend(requests);
            implemented.extend(requests);
            // Only the live responder can act, including refusal-only
            // decisions. This does not confer a right to grant permissions.
            if let Some(feature) = self.pending_codex
                && requests.contains(&feature)
            {
                let available = if feature == "item.tool.requestUserInput" {
                    self.state == "waiting_input" && self.question.is_some()
                } else {
                    self.state == "waiting_approval" && self.approval.is_some()
                };
                if available {
                    enabled.push(feature);
                }
            }
        }
        if !matches!(
            self.provider,
            Provider::Agy | Provider::Acp | Provider::Grok
        ) {
            observations.extend(["usage", "usage.input", "usage.output"]);
        }
        if matches!(
            self.provider,
            Provider::Pi | Provider::Rpi | Provider::Claude | Provider::Codex
        ) {
            observations.push("toolEvents");
            let approvals = ["approval", "approval.allowOnce", "approval.deny"];
            supplied.extend(approvals);
            implemented.extend(approvals);
            if self.state == "waiting_approval"
                && let Some(allow) = self.approval
            {
                enabled.extend(["approval", "approval.deny"]);
                if allow {
                    enabled.push("approval.allowOnce");
                }
            }
        }
        if self.provider == Provider::Claude {
            if claude.as_ref().is_some_and(|item| item.resumed) && idle && ready && self.forkable {
                observations.extend(["session.fork", "session.compact.start"]);
                if claude
                    .as_ref()
                    .is_some_and(|info| info.session_actions.iter().any(|op| op == "clear"))
                {
                    observations.push("display.clear");
                }
            }
            if claude.as_ref().is_some_and(|info| {
                info.context
                    .as_ref()
                    .is_none_or(|c| c.auto_compact && c.limit >= 100000)
            }) && idle
                && ready
            {
                observations.push("option.autocompact");
            }
            if claude.is_some() && idle && ready {
                if let Some(info) = &claude {
                    if info.resumed {
                        observations.extend(["agent.background", "agent.background.manage"]);
                    }
                    if info.resumed
                        && info.history_probe
                        && matches!(
                            info.listing,
                            Some(yiwocode_protocol::native::listing::Listing::Records { .. })
                        )
                    {
                        observations.extend([
                            "session.list",
                            "session.messages",
                            "session.metadata.list",
                            "externalAgentConfig.import.readHistories",
                        ]);
                    }
                    if info.resumed
                        && info.history_probe
                        && matches!(
                            info.listing,
                            Some(yiwocode_protocol::native::listing::Listing::History { .. })
                        )
                    {
                        observations.push("session.read");
                        if let Some(yiwocode_protocol::native::listing::Listing::History {
                            archived,
                            tagged: Some(_),
                            ..
                        }) = &info.listing
                        {
                            observations.push(if *archived {
                                "session.unarchive"
                            } else {
                                "session.archive"
                            });
                            observations.extend(["session.metadata.update", "session.name.set"]);
                        }
                    }
                    for name in &info.session_actions {
                        match name.as_str() {
                            "code-review" => observations.push("command.review"),
                            "rename" => observations.push("session.name.set"),
                            "color" => observations.push("display.theme"),
                            "goal" => observations.extend([
                                "session.goal.get",
                                "session.goal.clear",
                                "session.goal.set",
                            ]),
                            _ => (),
                        }
                    }
                }
                observations.push("model.set");
                if claude
                    .as_ref()
                    .is_some_and(|info| info.agents.iter().any(|s| s == "general-purpose"))
                {
                    observations.push("agent.delegate");
                }
                if claude
                    .as_ref()
                    .is_some_and(|c| !c.builtin_skills.is_empty())
                {
                    observations.push("skills.invoke");
                }
                if claude.as_ref().is_some_and(|info| {
                    info.project_guide || info.session_actions.iter().any(|s| s == "recap")
                }) {
                    observations.push("nativeCommands.invoke");
                }
                observations.push("workspace.addRoot");
                observations.push("session.checkpoint");
                if self.read_state && claude.as_ref().is_some_and(|c| c.resumed) {
                    observations.push("session.readState.update");
                }
                if self.rewind && claude.as_ref().is_some_and(|c| c.resumed) {
                    observations.push("session.rewind");
                }
                observations.push("permission.mode");
                if claude.as_ref().is_some_and(|c| c.thinking_off) {
                    observations.push("thinking.level.set");
                }
                if claude.as_ref().is_some_and(|c| c.fetch_page.is_some()) {
                    observations.push("tools.webFetch");
                }
                if workspace_tools {
                    observations.extend(["tools.shell.background", "tools.process"]);
                }
                if matches!(claude.as_ref().and_then(|s|s.listing.as_ref()),Some(yiwocode_protocol::native::listing::Listing::Mcp{tools}) if !tools.is_empty())
                {
                    observations.extend(["mcp.tools", "mcp.call"]);
                    if matches!(claude.as_ref(),Some(v) if v.resumed && matches!(&v.listing,Some(yiwocode_protocol::native::listing::Listing::Mcp{tools}) if tools.iter().any(|t|t.resource.is_some())))
                    {
                        observations.push("mcpServer.resource.read");
                    }
                }
                observations.extend([
                    "session.retryAttempt",
                    "nativeCommands.list",
                    "command.version",
                    "command.usage",
                    "cost.total",
                    "hooks.list",
                    "hooks.events",
                    "skills.list",
                    "plugin.list",
                    "permission.rules",
                    "cost.budget",
                    "option.bare",
                    "option.excludeDynamicSystemPromptSections",
                    "prompt.system",
                    "prompt.append",
                    "option.permissionPrompts",
                    "option.replayUserMessages",
                    "config.session",
                    "option.promptSuggestions",
                    "tools.deny",
                    "tools.select",
                    "tools.webSearch",
                    "agent.select",
                    "output.schema",
                    "output.structured",
                    "config.read",
                    "model.list",
                    "agent.list",
                    "mcp.status",
                    "context.used",
                    "context.limit",
                ]);
            }
            let mut tools = vec![
                "tools.read",
                "tools.write",
                "tools.edit",
                "input.projectFile",
                "input.lines",
            ];
            if selected.is_some_and(|model| model.efforts.len() > 1) {
                tools.push("reasoning");
            }
            if !workspace_tools {
                implemented.push("tools.shell");
            }
            if workspace_tools {
                tools.push("tools.shell")
            }
            supplied.extend(&tools);
            implemented.extend(&tools);
            if idle {
                enabled.extend(tools)
            }
        }
        if matches!(
            self.provider,
            Provider::Codex | Provider::Claude | Provider::Pi | Provider::Rpi
        ) {
            supplied.extend(["input", "input.answer"]);
            implemented.extend(["input", "input.answer"]);
            if self.provider == Provider::Claude {
                implemented.push("mcp.elicitation");
                if self.state == "waiting_input" && self.question.as_deref() == Some("select") {
                    supplied.push("mcp.elicitation");
                    enabled.push("mcp.elicitation");
                }
            }
            if self.state == "waiting_input" && self.question.is_some() {
                enabled.extend(["input", "input.answer"]);
            }
        }
        if matches!(self.provider, Provider::Pi | Provider::Rpi) && workspace_tools {
            observations.extend(["display.status", "display.widget", "display.notification"]);
        }
        supplied.extend(&observations);
        implemented.extend(&observations);
        enabled.extend(observations);
        if self.provider == Provider::Rpi && !self.imported {
            implemented.extend(["mcp.tools", "mcp.call", "mcp.enabled"]);
            if workspace_tools && pi.tools.contains(&"mcp") {
                supplied.push("mcp.enabled");
                enabled.push("mcp.enabled");
            } else if defaults.is_some() {
                absent.push("mcp.enabled");
            }
            if !self.observed_mcp.is_empty() {
                supplied.extend(["mcp.tools", "mcp.call"]);
                enabled.push("mcp.tools");
            }
            if self.pending_mcp && self.approval == Some(true) && self.state == "waiting_approval" {
                supplied.push("mcp.call");
                enabled.push("mcp.call");
            }
        }
        if matches!(self.provider, Provider::Pi | Provider::Rpi) {
            supplied.extend([
                "session.compact.start",
                "model.set",
                "thinking.level.set",
                "nativeCommands.list",
            ]);
            for (name, feature) in [
                ("read", "tools.read"),
                ("edit", "tools.edit"),
                ("write", "tools.write"),
                ("bash", "tools.shell"),
                ("ls", "tools.listDirectory"),
                ("find", "tools.find"),
                ("grep", "tools.search"),
            ] {
                if cfg!(target_os = "linux") {
                    implemented.push(feature);
                }
                if workspace_tools {
                    if (self.provider == Provider::Pi || defaults.is_some())
                        && !pi.tools.contains(&name)
                    {
                        absent.push(feature);
                        continue;
                    }
                    supplied.push(feature);
                    if idle {
                        enabled.push(feature);
                    }
                }
            }
            if self.provider == Provider::Pi && cfg!(target_os = "linux") {
                for feature in ["extension.list", "extension.invoke"] {
                    implemented.push(feature);
                    if workspace_tools {
                        supplied.push(feature);
                        if idle {
                            enabled.push(feature);
                        }
                    }
                }
                implemented.push("session.shellCommand");
                if workspace_tools && pi.tools.contains(&"bash") {
                    supplied.push("session.shellCommand");
                    if idle {
                        enabled.push("session.shellCommand");
                    }
                }
            }
            let dialogs = [
                "extension.bind",
                "extension.ui.request",
                "extension.ui.response",
                "extension.ui.confirm",
                "extension.ui.select",
                "extension.ui.input",
                "extension.ui.editor",
            ];
            implemented.extend(dialogs);
            if workspace_tools {
                supplied.extend(dialogs);
                if let ("waiting_input", Some(method)) =
                    (self.state.as_str(), self.question.as_deref())
                    && let Some(action) = dialogs
                        .iter()
                        .find(|id| id.strip_prefix("extension.ui.") == Some(method))
                {
                    enabled.extend(["extension.ui.request", "extension.ui.response", *action]);
                }
            }
            let context = ["input.projectFile", "input.lines"];
            supplied.extend(context);
            implemented.extend(context);
            if idle {
                enabled.extend(context);
            }
        }
        if self.provider == Provider::Rpi && workspace_tools {
            let exports = [
                "session.export",
                "session.export.html",
                "session.export.jsonl",
            ];
            supplied.extend(exports);
            implemented.extend(exports);
            supplied.extend(["steer", "followUp"]);
            implemented.extend(["steer", "followUp"]);
            if self.correlated {
                enabled.push("followUp");
            }
            if self.steer {
                enabled.push("steer");
            }
            let history = [
                "session.clone",
                "session.fork",
                "session.tree",
                "session.stats",
                "session.name",
            ];
            supplied.extend(history);
            implemented.extend(history);
            if idle && let Some(tree) = &tree {
                enabled.extend(["session.tree", "session.stats", "session.name"]);
                if tree.stats.users > 0 || tree.stats.assistants > 0 {
                    enabled.extend(exports);
                }
                if self.forkable {
                    enabled.push("session.clone");
                    if tree.nodes.iter().any(|n| n.can_fork) {
                        enabled.push("session.fork");
                    }
                }
            }
            let mut maintenance = vec!["session.compact.start", "session.name.set"];
            if defaults.is_none() || pi.tools.contains(&"bash") {
                maintenance.push("session.shellCommand");
            } else {
                implemented.push("session.shellCommand");
                absent.push("session.shellCommand");
            }
            supplied.extend(&maintenance);
            implemented.extend(&maintenance);
            if idle && self.forkable {
                enabled.extend(maintenance);
            }
        }
        if self.provider == Provider::Pi || (self.provider == Provider::Rpi && !self.imported) {
            implemented.extend(["input.file", "input.image"]);
            supplied.push("input.file");
            if idle {
                enabled.push("input.file");
            }
            if (self.provider == Provider::Pi || workspace_tools)
                && selected.is_some_and(|m| m.inputs.contains(&"image"))
            {
                supplied.push("input.image");
                if idle {
                    enabled.push("input.image");
                }
            } else {
                absent.push("input.image");
            }
        }
        if self.provider == Provider::Pi || (self.provider == Provider::Rpi && !cycle.is_empty()) {
            implemented.push("model.set");
            let cycling = ["model.cycle", "thinking.level.cycle"];
            supplied.extend(cycling);
            implemented.extend(cycling);
            if idle && cycle.len() > 1 {
                enabled.extend(["model.set", "model.cycle"]);
            }
            if idle && cycle.first().is_some_and(|m| m.efforts.len() > 1) {
                enabled.push("thinking.level.cycle");
            }
            if selected.is_some_and(|model| model.efforts.len() > 1) {
                let levels = ["reasoning", "thinking.level.set"];
                supplied.push("reasoning");
                implemented.extend(levels);
                if idle {
                    enabled.extend(levels);
                }
            }
        }
        let supports_resources =
            self.provider == Provider::Pi || (self.provider == Provider::Rpi && workspace_tools);
        if supports_resources {
            use yiwocode_protocol::native::resource::Kind;
            for (kind, feature) in [
                (Kind::Template, "prompt.template"),
                (Kind::Skill, "skills.invoke"),
            ] {
                implemented.push(feature);
                if pi.resources.iter().any(|r| r.kind == kind) {
                    supplied.push(feature);
                    if idle {
                        enabled.push(feature);
                    }
                }
            }
        }
        if self.provider == Provider::Pi {
            let branches = ["session.clone", "session.fork"];
            supplied.extend(branches);
            implemented.extend(branches);
            if idle && self.forkable && tree.is_some() {
                enabled.push("session.clone");
                if tree.as_ref().is_some_and(|t| {
                    t.nodes
                        .iter()
                        .any(|n| matches!(n.kind, yiwocode_protocol::native::tree::Kind::Assistant))
                }) {
                    enabled.push("session.fork");
                }
            }
            supplied.push("session.tree.navigate");
            implemented.push("session.tree.navigate");
            if idle
                && tree.as_ref().is_some_and(|tree| {
                    (0..tree.nodes.len() as u32).any(|n| tree.navigable(tree.total - n, false))
                })
            {
                enabled.push("session.tree.navigate");
            }
            let inspection = [
                "session.tree",
                "session.stats",
                "session.name",
                "session.name.set",
            ];
            implemented.push("session.summarizeForBugReport");
            if pi.reportable {
                supplied.push("session.summarizeForBugReport");
                if idle && tree.is_some() {
                    enabled.push("session.summarizeForBugReport");
                }
            }
            let exports = [
                "session.export",
                "session.export.html",
                "session.export.jsonl",
            ];
            supplied.extend(exports);
            implemented.extend(exports);
            if idle
                && tree
                    .as_ref()
                    .is_some_and(|t| t.stats.users > 0 || t.stats.assistants > 0)
            {
                enabled.extend(exports);
            }
            supplied.extend(inspection);
            implemented.extend(inspection);
            if idle && tree.is_some() {
                enabled.extend(inspection);
            }
            implemented.push("session.compact.start");
            if idle && self.pi_compactable {
                enabled.push("session.compact.start");
            }
            supplied.extend(["agent.delegate", "steer", "followUp"]);
            implemented.extend(["agent.delegate", "steer", "followUp"]);
            if idle {
                enabled.push("agent.delegate");
            }
            if self.correlated {
                enabled.push("followUp");
            }
            if self.steer {
                enabled.push("steer");
            }
        }
        if self.provider == Provider::Codex {
            implemented.push("steer");
            supplied.push("steer");
            if self.steer {
                enabled.push("steer");
            }
            supplied.push("session.fork");
            implemented.push("session.fork");
            if idle && self.forkable {
                enabled.push("session.fork");
            }
            let mut features = vec![
                "agent.delegate",
                "session.compact.start",
                "tools.shell",
                "tools.edit",
                "tools.write",
                "input.file",
                "input.projectFile",
                "input.lines",
                "reasoning",
            ];
            features.extend(
                yiwocode_protocol::native::shortcuts::codex_commands()
                    .iter()
                    .map(|entry| entry.feature),
            );
            if let Some(model) = selected {
                if model.inputs.contains(&"image") {
                    features.extend(["input.image", "tools.image"]);
                } else {
                    implemented.push("input.image");
                    absent.push("input.image");
                }
                if model.inputs.contains(&"audio") {
                    supplied.push("input.audio");
                } else {
                    absent.push("input.audio");
                }
            }
            supplied.extend(&features);
            implemented.extend(&features);
            if idle {
                enabled.extend(features);
            }
        }
        let supported = if ready {
            Offer::support(&supplied, &absent)
        } else {
            Offer::support(&[], &[])
        };
        let origin = if acp {
            Origin::Acp(&supported)
        } else {
            Origin::Native(&supported)
        };
        let missing: Vec<_> = FEATURES
            .iter()
            .copied()
            .filter(|f| !implemented.contains(f))
            .collect();
        let sources = Sources {
            server: Offer::support(&implemented, &missing),
            adapter: Offer::support(&implemented, &[]),
            model: Offer::support(if ready && text { &implemented } else { &[] }, &[]),
            policy: Offer::support(&enabled, &[]),
            client: Offer::support(&implemented, &[]),
        };
        let catalog = sources.catalog(origin);
        let literal = matches!(
            self.provider,
            Provider::Pi | Provider::Claude | Provider::Codex
        ) && ready
            && text;
        Report {
            agy_role: if self.provider == Provider::Agy
                && self.profile_revision != 1
                && (ready
                    || !matches!(
                        agy_role,
                        Some(yiwocode_protocol::native::host::AgyRole::Selected { .. })
                    )) {
                agy_role
            } else {
                None
            },
            grok_context: if self.provider == Provider::Grok && ready && idle && self.forkable {
                grok_context
            } else {
                None
            },
            grok_plan: self.provider == Provider::Grok && ready && idle && grok_plan,
            agy: if self.provider == Provider::Agy && ready && idle {
                agy
            } else {
                None
            },
            defaults,
            resources: if ready && idle && supports_resources {
                pi.resources
            } else {
                vec![]
            },
            pi_cycle: if ready && idle && matches!(self.provider, Provider::Pi | Provider::Rpi) {
                cycle
            } else {
                vec![]
            },
            tree: if ready && idle { tree } else { None },
            claude: if ready && idle { claude } else { None },
            scope: self,
            status,
            version: probe.version,
            catalog,
            literal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::native::Model;
    use yiwocode_protocol::capabilities::Decision;

    fn scope(provider: Provider) -> Scope {
        Scope {
            read_state: false,
            rewind: false,
            forkable: false,
            pi_compactable: false,
            grok_compactable: false,
            session: 1.into(),
            binding: "one".into(),
            profile: "test".into(),
            profile_revision: 2,
            service_revision: 2,
            session_choice: false,
            provider,
            model: "model".into(),
            effort: "low".into(),
            revision: 1,
            generation: "initial".into(),
            state: "idle".into(),
            held: false,
            resident: true,
            approval: None,
            question: None,
            correlated: false,
            steer: false,
            imported: false,
            observed_mcp: vec![],
            pending_mcp: false,
            pending_codex: None,
            acp_observed: Default::default(),
            observed_usage: vec![],
            agy_tools: None,
        }
    }
    fn reading(status: Status) -> Reading {
        Reading {
            grok: Default::default(),
            details: Details {
                pi: PiReading {
                    defaults: None,
                    invalid_resource: false,
                    resources: vec![],
                    cycle: vec![],
                    tools: vec!["read", "edit", "write", "bash"],
                    compactable: true,
                    reportable: true,
                    tree: None,
                },
                ..Default::default()
            },
            workspace_tools: true,
            probe: Probe {
                version: Some("1".into()),
                profile_revision: Some(2),
                status,
                models: vec![Model {
                    service_revision: Some(2),
                    id: "model".into(),
                    efforts: vec!["low".into()],
                    inputs: vec!["text"],
                    default_effort: "low".into(),
                }],
            },
        }
    }
    #[test]
    fn codex_acknowledged_session_effort_requires_the_original_service() {
        for (acknowledged, service, expected) in [
            (false, 2, Status::MissingModel),
            (true, 2, Status::Ready),
            (true, 3, Status::MissingModel),
        ] {
            let mut s = scope(Provider::Codex);
            s.effort = "high".into();
            s.session_choice = acknowledged;
            s.service_revision = service;
            let report = s.report(reading(Status::Ready));
            assert_eq!(report.status, expected);
        }
    }
    fn yes(r: &Report, key: &str) -> bool {
        r.catalog
            .features
            .get(key)
            .is_some_and(|v| v.effective == Decision::Available)
    }

    #[test]
    fn claude_fetch_requires_enrollment_and_uses_the_current_page() {
        use yiwocode_protocol::native::turn::Choice;
        let page = "https://example.com/guide/index.html";
        for enrolled in [true, false] {
            let mut input = reading(Status::Ready);
            let mut details: ClaudeSession = serde_json::from_value(serde_json::json!({
                "resumed":false,"forkPending":false,"style":"default","styles":["default"],
                "appliedEffort":"low","agents":[],"mcpServers":0,"commands":0,"settings":[]
            }))
            .unwrap();
            details.fetch_page = enrolled.then(|| page.into());
            assert_eq!(Choice::WebFetch(page.into()).available(&details), enrolled);
            assert!(!Choice::WebFetch("https://other.com/".into()).available(&details));
            input.details.claude = Some(details);
            let report = scope(Provider::Claude).report(input);
            assert_eq!(yes(&report, "tools.webFetch"), enrolled);
        }
    }

    #[test]
    fn pi_cycles_require_a_scoped_sdk_choice_and_idle_binding() {
        for idle in [false, true] {
            for count in 0..=2 {
                let mut input = reading(Status::Ready);
                input.details.pi.cycle = ["model", "other"]
                    .into_iter()
                    .take(count)
                    .map(|name| yiwocode_protocol::native::cycle::Choice {
                        id: name.into(),
                        efforts: vec!["low".into()],
                    })
                    .collect();
                let mut target = scope(Provider::Pi);
                if !idle {
                    target.state = "running".into();
                }
                let report = target.report(input);
                assert_eq!(yes(&report, "model.set"), idle && count > 1);
                assert_eq!(yes(&report, "model.cycle"), idle && count > 1);
                assert!(!yes(&report, "thinking.level.cycle"));
                assert_eq!(report.pi_cycle.len(), if idle { count } else { 0 });
            }
        }
    }

    #[test]
    fn pi_search_requires_each_tool_and_the_workspace_sandbox() {
        let mut generations = std::collections::HashSet::new();
        for (sandbox, search) in [
            (true, vec![]),
            (true, vec!["read", "bash"]),
            (true, vec!["ls"]),
            (true, vec!["ls", "grep"]),
            (false, vec!["ls", "grep"]),
        ] {
            let mut input = reading(Status::Ready);
            input.workspace_tools = sandbox;
            input.details.pi.tools.clone_from(&search);
            let report = scope(Provider::Pi).report(input);
            assert_eq!(
                yes(&report, "tools.listDirectory"),
                sandbox && search.contains(&"ls")
            );
            assert_eq!(
                yes(&report, "tools.read"),
                sandbox && search.contains(&"read")
            );
            assert_eq!(
                yes(&report, "tools.shell"),
                sandbox && search.contains(&"bash")
            );
            assert!(!yes(&report, "tools.write") && !yes(&report, "tools.edit"));
            if sandbox {
                assert!(matches!(
                    report.catalog.features["tools.write"].reported,
                    Decision::Unavailable { .. }
                ));
            }
            assert_eq!(
                yes(&report, "tools.search"),
                sandbox && search.contains(&"grep")
            );
            assert!(!yes(&report, "tools.find"));
            assert!(generations.insert(report.scope.generation));
        }
    }

    #[test]
    fn claude_monitor_requires_workspace_shell() {
        for workspace_tools in [true, false] {
            let mut input = reading(Status::Ready);
            input.workspace_tools = workspace_tools;
            input.details.claude = Some(
                serde_json::from_value(serde_json::json!({
                    "resumed":false, "forkPending":false, "style":"default", "styles":["default"],
                    "appliedEffort":"low", "agents":[], "mcpServers":0, "commands":0, "settings":[]
                }))
                .unwrap(),
            );
            let report = scope(Provider::Claude).report(input);
            assert_eq!(yes(&report, "tools.process"), workspace_tools);
            assert_eq!(yes(&report, "tools.shell"), workspace_tools);
        }
    }

    #[test]
    fn claude_history_requires_a_successful_bound_observation() {
        use yiwocode_protocol::native::listing::Listing;
        let inspect = |listing| {
            let mut input = reading(Status::Ready);
            let mut info: ClaudeSession = serde_json::from_value(serde_json::json!({
                "resumed":true, "forkPending":false, "style":"default", "styles":["default"],
                "appliedEffort":"low", "agents":[], "mcpServers":0, "commands":0, "settings":[]
            }))
            .expect("valid Claude session");
            info.history_probe = true;
            info.listing = listing;
            input.details.claude = Some(info);
            scope(Provider::Claude).report(input)
        };
        for report in [inspect(None), inspect(Some(Listing::HistoryUnavailable {}))] {
            assert!(!yes(&report, "session.read"));
            assert_ne!(
                report.catalog.features["session.read"].reported,
                Decision::Available
            );
        }
        let records = inspect(Some(Listing::Records {
            branch_preview: None,
            messages: 1,
            agents: 0,
            children: 0,
            replies: 0,
        }));
        for feature in [
            "session.messages",
            "session.metadata.list",
            "session.list",
            "externalAgentConfig.import.readHistories",
        ] {
            assert!(yes(&records, feature), "{feature}");
            assert!(!yes(
                &inspect(Some(Listing::RecordsUnavailable {})),
                feature
            ));
        }
        assert!(!yes(&records, "session.archive"));
        assert!(!yes(&records, "agent.text"));
        assert!(yes(&records, "agent.background.manage"));
        let verified = inspect(Some(Listing::History {
            tagged: None,
            users: 1,
            assistants: 2,
            agents: 0,
            archived: false,
        }));
        assert!(yes(&verified, "session.read"));
        assert!(!yes(&verified, "session.archive"));
        assert!(!yes(&verified, "session.metadata.update"));
        assert!(!yes(&verified, "session.name.set"));
        for archived in [true, false] {
            let enabled = inspect(Some(Listing::History {
                users: 1,
                assistants: 1,
                agents: 0,
                tagged: Some(false),
                archived,
            }));
            assert_eq!(yes(&enabled, "session.archive"), !archived);
            assert_eq!(yes(&enabled, "session.unarchive"), archived);
            assert!(yes(&enabled, "session.metadata.update"));
            assert!(yes(&enabled, "session.name.set"));
        }
    }

    #[test]
    fn rpi_maintenance_requires_private_saved_history() {
        for saved in [false, true] {
            for imported in [false, true] {
                let mut s = scope(Provider::Rpi);
                s.forkable = saved;
                s.imported = imported;
                let r = s.report(reading(Status::Ready));
                for key in [
                    "session.name.set",
                    "session.shellCommand",
                    "session.compact.start",
                ] {
                    assert_eq!(yes(&r, key), saved && !imported, "{key}");
                }
            }
        }
    }

    #[test]
    fn imported_rpi_history_does_not_offer_workspace_tools() {
        let mut s = scope(Provider::Rpi);
        s.imported = true;
        let r = s.report(reading(Status::Ready));
        assert!(yes(&r, "input.text"));
        for name in [
            "tools.read",
            "tools.shell",
            "tools.search",
            "extension.ui.request",
            "input.file",
            "input.image",
            "mcp.enabled",
            "mcp.tools",
        ] {
            assert!(!yes(&r, name));
        }
    }

    #[test]
    fn observed_mcp_tools_do_not_grant_a_call() {
        let mut s = scope(Provider::Rpi);
        s.observed_mcp.push("mcp__fixture__receipt".into());
        let report = s.report(reading(Status::Ready));
        assert!(yes(&report, "mcp.tools"));
        assert!(!yes(&report, "mcp.call"));
        let mut s = report.scope;
        s.state = "waiting_approval".into();
        s.approval = Some(true);
        assert!(!yes(&s.report(reading(Status::Ready)), "mcp.call"));
        let mut s = scope(Provider::Rpi);
        s.state = "waiting_approval".into();
        s.approval = Some(true);
        s.pending_mcp = true;
        assert!(yes(&s.report(reading(Status::Ready)), "mcp.call"));
    }

    #[test]
    fn grok_counters_need_a_verified_latest_completion() {
        for (current, status, state, expected) in [
            (true, Status::Ready, "idle", true),
            (false, Status::Ready, "idle", false),
            (true, Status::Unavailable, "idle", false),
            (true, Status::Ready, "running", false),
        ] {
            let mut session = scope(Provider::Grok);
            session.forkable = current;
            session.state = state.into();
            let mut reading = reading(status);
            reading.details.grok_context = Some((0, 1024));
            session.observed_usage = vec!["usage", "usage.cacheWrite", "usage.thinking"];
            let report = session.report(reading);
            for feature in [
                "context.used",
                "context.limit",
                "usage",
                "usage.cacheWrite",
                "usage.thinking",
            ] {
                assert_eq!(yes(&report, feature), expected, "{feature}");
            }
            for feature in [
                "usage.total",
                "usage.input",
                "usage.output",
                "usage.cacheRead",
            ] {
                assert_eq!(
                    report.catalog.features[feature].integration,
                    Decision::Available
                );
                assert!(!yes(&report, feature));
            }
        }
        let mut compacted = scope(Provider::Grok);
        compacted.forkable = true;
        let report = compacted.report(reading(Status::Ready));
        assert!(!yes(&report, "usage"));
        assert!(!yes(&report, "context.used"));
    }

    #[test]
    fn grok_directory_needs_an_isolated_native_selector() {
        for (bundled, host) in [(false, false), (true, false), (false, true)] {
            let mut input = reading(Status::Ready);
            input.grok.selection = true;
            input.grok.bundled_directory = bundled;
            input.details.grok_agent_host = host;
            let report = scope(Provider::Grok).report(input);
            assert_eq!(
                report.catalog.features["tools.listDirectory"].integration == Decision::Available,
                !bundled && !host
            );
            assert!(yes(&report, "tools.select"));
        }
    }
    #[test]
    fn grok_reports_tools_without_granting_permission() {
        let ready = scope(Provider::Grok).report(reading(Status::Ready));
        let integrated = cfg!(any(target_os = "linux", windows));
        assert_eq!(yes(&ready, "toolEvents"), integrated);
        for key in ["tools.read", "tools.shell", "tools.edit", "tools.write"] {
            assert_eq!(
                ready.catalog.features[key].integration == Decision::Available,
                integrated
            );
            assert!(!yes(&ready, key));
        }
        for key in ["approval", "approval.allowOnce", "approval.deny"] {
            assert!(!yes(&ready, key));
        }
    }

    #[test]
    fn grok_single_tool_does_not_grant_effects_or_cross_plan_and_busy_boundaries() {
        for (enabled, plan, state, expected) in [
            (true, false, "idle", true),
            (true, true, "idle", false),
            (true, false, "running", false),
            (false, false, "idle", false),
        ] {
            let mut target = scope(Provider::Grok);
            target.state = state.into();
            let mut input = reading(Status::Ready);
            input.grok.selection = enabled;
            input.details.grok_plan = plan;
            let report = target.report(input);
            assert_eq!(yes(&report, "tools.select"), expected);
            for name in [
                "tools.listDirectory",
                "tools.search",
                "tools.manageTask",
                "tools.webFetch",
            ] {
                assert!(!yes(&report, name));
            }
        }
    }
    #[test]
    fn grok_options_require_current_host_and_authorized_idle_session() {
        for (state, held, status, reported, expected) in [
            ("idle", false, Status::Ready, true, true),
            ("idle", true, Status::Ready, true, false),
            ("running", false, Status::Ready, true, false),
            ("idle", false, Status::SignedOut, true, false),
            ("idle", false, Status::Ready, false, false),
        ] {
            let mut target = scope(Provider::Grok);
            target.forkable = true;
            target.grok_compactable = reported;
            target.held = held;
            target.state = state.into();
            let mut input = reading(status);
            input.grok.rules = reported;
            input.grok.plan = reported;
            input.grok.fork = reported;
            input.details.grok_plan = reported;
            input.details.grok_context = reported.then_some((123, 1000));
            input.grok.schema = reported;
            let report = target.report(input);
            assert_eq!(yes(&report, "prompt.append"), expected);
            assert_eq!(report.grok_plan, expected);
            assert_eq!(report.grok_context, expected.then_some((123, 1000)));
            assert_eq!(yes(&report, "session.compact.start"), expected);
            for key in [
                "session.fork",
                "permission.mode",
                "execution.mode",
                "output.structured",
                "output.schema",
            ] {
                assert_eq!(
                    yes(&report, key),
                    expected,
                    "{key} {state} {held} {reported}"
                );
            }
        }
    }

    #[test]
    fn agy_per_turn_options_are_scoped_to_current_authorized_idle_discovery() {
        for (state, held, status, reported, expected) in [
            ("idle", false, Status::Ready, true, true),
            ("idle", true, Status::Ready, true, false),
            ("running", false, Status::Ready, true, false),
            ("idle", false, Status::SignedOut, true, false),
            ("idle", false, Status::Ready, false, false),
        ] {
            let mut target = scope(Provider::Agy);
            target.held = held;
            target.state = state.into();
            let mut input = reading(status);
            input.details.agy_plan = reported;
            input.details.agy_schema = reported;
            let report = target.report(input);
            for key in [
                "permission.mode",
                "execution.mode",
                "output.structured",
                "output.schema",
            ] {
                assert_eq!(
                    yes(&report, key),
                    expected,
                    "{key} {state} {held} {reported}"
                );
            }
        }
    }

    #[test]
    fn agy_usage_support_does_not_imply_a_native_measurement() {
        let empty = scope(Provider::Agy).report(reading(Status::Ready));
        for key in [
            "usage",
            "usage.input",
            "usage.output",
            "usage.thinking",
            "usage.cacheRead",
            "usage.total",
        ] {
            assert_eq!(empty.catalog.features[key].integration, Decision::Available);
            assert_ne!(empty.catalog.features[key].reported, Decision::Available);
            assert!(!yes(&empty, key));
        }
        let mut measured = scope(Provider::Agy);
        measured.observed_usage = vec!["usage", "usage.input"];
        let observed = measured.report(reading(Status::Ready));
        assert!(yes(&observed, "usage.input"));
        assert!(!yes(&observed, "usage.output"));
        assert_ne!(empty.scope.generation, observed.scope.generation);
    }

    #[test]
    fn agy_discovery_is_live_evidence_only() {
        let mut absent = scope(Provider::Agy);
        absent.state = "running".into();
        let before = absent.report(reading(Status::Ready));
        assert!(!yes(&before, "toolEvents"));
        for key in ["tools.read", "tools.shell", "tools.edit", "tools.write"] {
            assert_ne!(
                before.catalog.features[key].integration,
                Decision::Available
            );
        }
        let mut live = scope(Provider::Agy);
        live.state = "running".into();
        live.agy_tools = Some(vec!["tools.read", "tools.shell"]);
        let mut idle = scope(Provider::Agy);
        idle.agy_tools = Some(vec![]);
        let ready = idle.report(reading(Status::Ready));
        assert!(yes(&ready, "toolEvents"));
        assert_ne!(
            ready.catalog.features["tools.shell"].reported,
            Decision::Available
        );
        let current = live.report(reading(Status::Ready));
        assert_ne!(before.scope.generation, current.scope.generation);
        assert_eq!(
            current.catalog.features["tools.read"].reported,
            Decision::Available
        );
        assert_ne!(
            before.catalog.features["tools.read"].reported,
            Decision::Available
        );
        assert_ne!(
            current.catalog.features["tools.write"].reported,
            Decision::Available
        );
        for key in [
            "tools.shell",
            "tools.read",
            "approval.allowOnce",
            "approval.deny",
            "input.lines",
        ] {
            assert!(!yes(&current, key));
        }
    }

    #[test]
    fn codex_decisions_are_specific_to_the_active_request() {
        let mut s = scope(Provider::Codex);
        s.state = "waiting_approval".into();
        s.pending_codex = Some("item.fileChange.requestApproval");
        s.approval = Some(false);
        let report = s.report(reading(Status::Ready));
        assert!(yes(&report, "item.fileChange.requestApproval"));
        assert!(yes(&report, "approval.deny"));
        for feature in [
            "item.commandExecution.requestApproval",
            "item.tool.requestUserInput",
            "approval.allowOnce",
            "tools.shell",
        ] {
            assert!(!yes(&report, feature));
        }
        let r = scope(Provider::Codex).report(reading(Status::Ready));
        for feature in [
            "tools.edit",
            "tools.write",
            "tools.shell",
            "event.item.fileChange.patchUpdated",
            "event.item.commandExecution.terminalInteraction",
        ] {
            assert!(yes(&r, feature), "{feature}");
        }
        assert!(!yes(&r, "item.fileChange.requestApproval"));
    }

    #[test]
    fn pi_tree_does_not_grant_compaction_or_cross_a_hold() {
        use yiwocode_protocol::native::tree::{Kind, Node};
        for held in [false, true] {
            let mut request = scope(Provider::Pi);
            request.held = held;
            let mut data = reading(Status::Ready);
            data.details.pi.tree = Some(Tree {
                name: None,
                stats: Default::default(),
                current: 1,
                total: 1,
                nodes: vec![Node {
                    parent: 0,
                    can_summarize: false,
                    can_fork: false,
                    kind: Kind::User,
                }],
            });
            let report = request.report(data);
            assert_eq!(report.tree.is_some(), !held);
            assert_eq!(yes(&report, "session.tree"), !held);
            assert_eq!(yes(&report, "session.stats"), !held);
            assert_eq!(yes(&report, "session.name.set"), !held);
            assert!(!yes(&report, "session.compact.start"));
        }
    }

    #[test]
    fn pi_reply_requires_the_current_method() {
        let mut waiting = scope(Provider::Pi);
        waiting.state = "waiting_input".into();
        waiting.question = Some("confirm".into());
        let available = waiting.report(reading(Status::Ready));
        assert!(yes(&available, "extension.ui.confirm"));
        assert!(yes(&available, "extension.ui.response"));
        assert!(!yes(&available, "extension.ui.select"));
        assert!(!yes(&available, "approval.allowOnce"));
    }

    #[test]
    fn integration_is_distinct_from_native_evidence_and_current_turn() {
        for provider in [
            Provider::Pi,
            Provider::Rpi,
            Provider::Claude,
            Provider::Grok,
            Provider::Codex,
            Provider::Agy,
        ] {
            let active = scope(provider).report(reading(Status::Ready));
            assert_eq!(active.catalog.features.len(), FEATURES.len());
            assert!(yes(&active, "turn.start"));
            assert!(!yes(&active, "interrupt"));
            assert_eq!(
                yes(&active, "session.compact.start"),
                provider == Provider::Codex
            );
            assert_eq!(
                yes(&active, "agent.delegate"),
                matches!(provider, Provider::Pi | Provider::Codex)
            );
            if matches!(provider, Provider::Pi | Provider::Rpi) {
                let compact = active.catalog.features["session.compact.start"];
                assert_eq!(compact.reported, Decision::Available);
                assert_eq!(compact.integration, Decision::Available);
                let mut resumed = scope(provider);
                resumed.pi_compactable = true;
                // Pi reports compactability directly. RPi needs a saved branch.
                assert_eq!(
                    yes(
                        &resumed.report(reading(Status::Ready)),
                        "session.compact.start"
                    ),
                    provider == Provider::Pi
                );
            }
            let mut busy = scope(provider);
            busy.state = "running".into();
            let running = busy.report(reading(Status::Ready));
            assert!(!yes(&running, "turn.start") && !yes(&running, "session.compact.start"));
            assert!(yes(&running, "interrupt"));
            assert_ne!(running.scope.generation, active.scope.generation);
        }
    }

    #[test]
    fn stale_profile_missing_login_and_lost_acp_receiver_do_not_grant_actions() {
        let good = scope(Provider::Acp).report(reading(Status::Ready));
        assert!(yes(&good, "turn.start"));
        assert!(!good.catalog.features.contains_key("agent.delegate"));
        assert!(!good.catalog.features.contains_key("toolEvents"));
        let mut peer = scope(Provider::Acp);
        for key in ["thinking.text", "context.used", "context.limit"] {
            assert!(!good.catalog.features.contains_key(key));
        }
        peer.acp_observed.tools = true;
        let observed = peer.report(reading(Status::Ready));
        assert!(yes(&observed, "toolEvents"));
        assert!(!observed.catalog.features.contains_key("thinking.text"));
        let mut readings = scope(Provider::Acp);
        readings.acp_observed.thinking = true;
        readings.acp_observed.context = true;
        let readings = readings.report(reading(Status::Ready));
        for key in ["thinking.text", "context.used", "context.limit"] {
            assert!(yes(&readings, key));
        }
        assert!(!readings.catalog.features.contains_key("toolEvents"));
        for grant in ["tools.read", "tools.shell", "approval.allowOnce"] {
            assert!(!observed.catalog.features.contains_key(grant));
        }
        let mut stale = scope(Provider::Acp);
        stale.profile_revision += 1;
        let mut absent = scope(Provider::Acp);
        absent.resident = false;
        for r in [
            stale.report(reading(Status::Ready)),
            absent.report(reading(Status::Ready)),
        ] {
            assert!(r.catalog.features.is_empty());
            assert_ne!(r.scope.generation, good.scope.generation);
        }
        let before = scope(Provider::Pi).report(reading(Status::SignedOut));
        let repaired = scope(Provider::Pi).report(reading(Status::Ready));
        assert!(!yes(&before, "turn.start") && !before.literal);
        assert!(yes(&repaired, "turn.start") && repaired.literal);
        assert_ne!(before.scope.generation, repaired.scope.generation);
        let mut mismatch = scope(Provider::Pi);
        mismatch.model = "other".into();
        assert_eq!(
            mismatch.report(reading(Status::Ready)).status,
            Status::MissingModel
        );
    }
}
