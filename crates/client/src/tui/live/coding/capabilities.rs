//! Background discovery for one snapshot. Never apply a result to a different
//! room, generation, or turn. The ordinary server still checks every action.
use super::{
    Command, Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Room, Snapshot, Wire, pi, tr,
    wrap,
};
use serde_json::Value;
use yiwocode_protocol::native::{
    cycle::{self, Choice as CycleChoice},
    listing::Lookup,
    resource::{Kind as ResourceKind, Resource},
    shortcuts,
};
mod listing;
use tokio::{sync::oneshot, task::JoinHandle};
use yiwocode_protocol::{
    capabilities::FEATURES,
    native::slash::{self, Route},
};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct Menu {
    lookup: Lookup,
    // Discovery consumes lookup. Keep explicit rechecks separate from background probes.
    inspection: Lookup,
    scoped: Option<(String, u64, String, Option<String>)>,
    pending: Option<Pending>,
    report: Option<Report>,
    closed: bool,
    refusal: bool,
    cursor: Option<usize>,
    details: bool,
    filter: String,
    start: usize,
}
struct Pending {
    lookup: Lookup,
    task: JoinHandle<()>,
    rx: oneshot::Receiver<Result<Value, Error>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort()
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Composer {
    #[serde(default)]
    syntax: Option<String>,
    #[serde(default)]
    catalog_models: bool,
    project: bool,
    device: bool,
    #[serde(default)]
    handoff_targets: Vec<String>,
}
struct Report {
    composer: Option<Composer>,
    agent: Option<String>,
    grok_plan: bool,
    grok_directory: bool,
    connection_bound: bool,
    resources: Vec<Resource>,
    cycle: Vec<CycleChoice>,
    branch_points: Vec<u32>,
    summary_points: Vec<u32>,
    current: Option<u32>,
    claude: Option<yiwocode_protocol::native::inspection::ClaudeSession>,
    notices: Vec<String>,
    details: Vec<String>,
    observed_offered: bool,
    observed: Vec<String>,
    ready: bool,
    message: &'static str,
    literal: bool,
    entries: Vec<(&'static str, State)>,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Available,
    NotIntegrated,
    Busy,
    Unsupported,
    Unknown,
}
impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Available => tr("Available", "可用"),
            Self::NotIntegrated => tr("Not integrated", "尚未接入"),
            Self::Busy => tr("Check model and turn", "检查模型和轮次"),
            Self::Unsupported => tr("Unsupported", "原生不支持"),
            Self::Unknown => tr("Not verified", "尚未核实"),
        }
    }
}

fn turn(state: &Snapshot) -> &str {
    state
        .active_turn
        .as_ref()
        .map_or("idle", |v| v.state.as_str())
}
fn decode(data: Value, state: &Snapshot, lookup: Lookup) -> Option<Report> {
    let b = &state.binding;
    let catalog = &data["capabilityCatalog"];
    let acp = b.profile_id.as_str() == "acp";
    if data["sessionId"] != state.session_id.as_str()
        || data["revision"] != state.revision
        || data["bindingId"] != b.binding_id.as_str()
        || data["profileId"] != b.profile_id.as_str()
        || data["profileRevision"] != b.profile_revision
        || data["model"] != b.model.as_ref()?.as_str()
        || data["effort"] != b.effort.as_ref()?.as_str()
        || data["state"] != turn(state)
        || data["generation"].as_str()?.len() != 64
        || !data["generation"]
            .as_str()?
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || catalog["mode"] != if acp { "acp" } else { "native" }
    {
        return None;
    }
    let mut entries = Vec::new();
    let features = catalog["features"].as_object()?;
    if features.len() > 2048 {
        return None;
    }
    for (key, item) in features {
        let Ok(index) = FEATURES.binary_search(&key.as_str()) else {
            continue;
        };
        let reported = item["reported"]["state"].as_str()?;
        let integrated = item["integration"]["state"].as_str()?;
        let effective = item["effective"]["state"].as_str()?;
        if ![reported, integrated, effective]
            .iter()
            .all(|v| matches!(*v, "available" | "unknown" | "unavailable"))
        {
            return None;
        }
        if acp && reported != "available" {
            return None;
        }
        let status = match (reported, integrated, effective) {
            ("available", "available", "available") if data["status"] == "ready" => {
                State::Available
            }
            (_, _, "available") => return None,
            ("available", "available", _) => State::Busy,
            ("available", _, _) => State::NotIntegrated,
            ("unavailable", _, _) => State::Unsupported,
            _ => State::Unknown,
        };
        entries.push((FEATURES[index], status));
    }
    entries.sort_by_key(|(_, s)| *s);
    use yiwocode_protocol::native::host::{AgyAgent, AgyRole};
    let mut agent = None;
    let mut repair = None;
    if let Some(value) = data.get("agyRole") {
        if !super::agy(state) || !AgyAgent::valid_revision(data["profileRevision"].as_i64()?) {
            return None;
        }
        match serde_json::from_value::<AgyRole>(value.clone()).ok()? {
            AgyRole::Selected { name }
                if AgyAgent::valid_name(&name) && data["status"] == "ready" =>
            {
                agent = Some(name)
            }
            AgyRole::Missing if data["status"] == "unsupported" => {
                repair = Some(tr(
                    "AGY role missing. Restore it on the host and press Ctrl+R.",
                    "AGY 角色缺失。请在主机恢复原角色后按 Ctrl+R。",
                ))
            }
            AgyRole::Unavailable if data["status"] == "unavailable" => {
                repair = Some(tr(
                    "Can't verify AGY roles. Check agy agent on the host, then Ctrl+R.",
                    "无法核实角色。请在主机检查 agy agent 后按 Ctrl+R。",
                ))
            }
            _ => return None,
        }
    }
    let message = match data["status"].as_str()? {
        "ready" => tr("Ready", "就绪"),
        "missing" => tr(
            "Install on the server host, then recheck.",
            "请在服务主机上安装后重新检查。",
        ),
        "unsupported" if super::agy(state) => tr(
            "AGY unverified. Restore host login and home, then Ctrl+R or start a new session.",
            "无法核实 AGY。请恢复主机原登录和主目录后按 Ctrl+R 复查，或新建会话。",
        ),
        "signedOut" if super::agy(state) => tr(
            "Run agy login with the original account on the service host. Ctrl+R to recheck.",
            "请在服务主机用 agy login 恢复原账号后按 Ctrl+R 复查。",
        ),
        "unsupported" if super::codex(state) => tr(
            "Restore the original Codex service, then Ctrl+R, or start a new session.",
            "请恢复原先的 Codex 服务后按 Ctrl+R 复查，或新建会话。",
        ),
        "unsupported" if super::rpi(state) => tr(
            "RPi unverified. Restore API and URL, then Ctrl+R, or start a new session.",
            "无法核实 RPi 服务。请恢复原 API 和地址后复查，或新建会话。",
        ),
        "unsupported" if pi(state) => tr(
            "Pi unverified. Restore API and URL, then Ctrl+R, or start a new session.",
            "无法核实 Pi 服务。请恢复原 API 和地址后复查，或新建会话。",
        ),
        "signedOut" | "unsupportedLogin" | "missingModel" if pi(state) => tr(
            "Check Pi host login, API key and model. Never paste keys here.",
            "请在主机检查 Pi 登录、API 密钥和模型。不要在此粘贴密钥。",
        ),
        "signedOut" | "unsupportedLogin" if super::claude(state) => tr(
            "Have the host operator check claude auth status and the service token or API key, then recheck. Never paste the key.",
            "请主机管理员核对 claude auth status 和服务令牌或 API 密钥后重新检查。请勿粘贴密钥。",
        ),
        "signedOut" | "unsupportedLogin" => tr(
            "Sign in on the host, then recheck.",
            "请在主机上登录后重新检查。",
        ),
        "unavailable"
            if super::claude(state) && matches!(lookup, Lookup::Records | Lookup::History) =>
        {
            tr(
                "History unverified. Check host files, SDK and connection. Ctrl+R.",
                "无法核实历史。请在主机检查历史文件、SDK 和连接，按 Ctrl+R 重试。",
            )
        }
        "unavailable" if super::claude(state) && lookup == Lookup::Basic => tr(
            "Check host connection and any existing native history. Ctrl+R.",
            "请检查主机连接和已有的原生历史，按 Ctrl+R 重试。",
        ),
        "unavailable" if super::grok(state) => tr(
            "Check history. New login? New session. Source changed? Fork again.",
            "请检查历史。更换登录后请新建会话，原会话有变化时请重新建分支。",
        ),
        "unavailable" if acp => tr(
            "Check the ACP host. Restore the original session if disconnected.",
            "请检查 ACP 主机。断开后需恢复原会话。",
        ),
        "missingModel" => tr("Restore this model on the host.", "请在主机上恢复此模型。"),
        "unsupported" => tr(
            "Unsupported action. Check agent settings.",
            "当前操作不受支持。请检查 Agent 配置。",
        ),
        _ => tr("Check the connection, then retry.", "请检查连接后重试。"),
    };
    let mut observed = Vec::new();
    if let Some(list) = data.get("observedMcpTools") {
        if data["status"] != "ready" || list.as_array()?.len() > 64 {
            return None;
        }
        for item in list.as_array()? {
            let name = item.as_str()?;
            if !(6..=128).contains(&name.len())
                || !name.starts_with("mcp__")
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            {
                return None;
            }
            observed.push(name.to_owned());
        }
    }
    let grok_plan = match data.get("grokPlan") {
        None => false,
        Some(Value::Bool(true))
            if super::grok(state) && turn(state) == "idle" && data["status"] == "ready" =>
        {
            true
        }
        _ => return None,
    };
    let mut notices = Vec::new();
    if let Some(value) = data.get("grokContext") {
        let used = u32::try_from(value["used"].as_u64()?).ok()?;
        let limit = u32::try_from(value["limit"].as_u64()?).ok()?;
        if !super::grok(state)
            || turn(state) != "idle"
            || data["status"] != "ready"
            || value.as_object()?.len() != 2
            || limit == 0
        {
            return None;
        }
        notices.push(ui_format!(
            "Grok context · {used} / {limit} tokens",
            "Grok 上下文 · {used} / {limit} 词元"
        ));
    }
    let mut details = Vec::new();
    if let Some(value) = data.get("agyHost") {
        if !super::agy(state)
            || lookup != Lookup::Host
            || data["status"] != "ready"
            || turn(state) != "idle"
        {
            return None;
        }
        use yiwocode_protocol::native::host::{AgyHost, Inventory};
        let host: AgyHost = serde_json::from_value(value.clone()).ok()?;
        if !host.valid() || agent.is_some() && agent != host.selected_agent {
            return None;
        }
        if let Some(quota) = host.quota {
            for b in quota {
                details.push(format!(
                    "{} · {} · {} · {:.2}%",
                    tr("Quota remaining", "剩余额度"),
                    b.group,
                    b.window,
                    f64::from(b.remaining) / 100.
                ));
            }
        } else {
            details.push(
                tr(
                    "Quota unknown · Check agy usage",
                    "额度未知 · 请检查 agy usage",
                )
                .into(),
            );
        }
        let unknown = tr("Unknown", "未知");
        let count = |v: Option<Inventory>| {
            v.map_or_else(
                || unknown.to_owned(),
                |i| format!("{}/{} {}", i.enabled, i.total, tr("enabled", "已启用")),
            )
        };
        details.push(format!(
            "{} · {}",
            tr(
                "This conversation · First 100 entries",
                "当前会话 · 前 100 条"
            ),
            match host.conversation_listed {
                Some(true) => tr("Listed", "已列出"),
                Some(false) => tr("Not listed", "未列出"),
                None => unknown,
            }
        ));
        details.push(format!(
            "{} · {}",
            tr("Remote control daemon", "远程控制服务"),
            match host.daemon_active {
                Some(true) => tr("Active", "运行中"),
                Some(false) => tr("Inactive", "未运行"),
                None => unknown,
            }
        ));
        details.push(format!("MCP · {}", count(host.mcp)));
        details.push(format!(
            "{} · {}",
            tr("Plugins", "插件"),
            count(host.plugins)
        ));
        if let Some(name) = &host.selected_agent {
            details.push(format!("{} · {}", tr("AGY agent", "AGY 角色"), name));
        }
        details.push(format!(
            "{} · {}",
            tr("Agent choices", "Agent 选项"),
            match host.has_agents {
                Some(true) => tr("Listed", "已列出"),
                Some(false) => tr("None listed", "未列出"),
                None => unknown,
            }
        ));
        details.push(tr("Host · agy server status, plugins, remote pairing and history maintenance. Check the exact conversation before changing it. This session uses a separate process.","主机 · agy server status、插件、远程配对和历史维护。修改历史前请核对会话。本会话使用独立进程。").into());
        details.push(tr("Host · agy conversations list, agy agent, agy plugin list, agy mcp list, agy remote-control status · Ctrl+R","主机 · agy conversations list、agy agent、agy plugin list、agy mcp list、agy remote-control status · Ctrl+R").into());
    }
    if let Some(value) = data.get("turnDefaults") {
        use yiwocode_protocol::native::defaults::{DeliveryMode, TurnDefaults};
        if data["status"] != "ready" || data["state"] != "idle" {
            return None;
        }
        let policy: TurnDefaults = serde_json::from_value(value.clone()).ok()?;
        if !policy.valid() {
            return None;
        }
        let mode = |v| {
            if v == DeliveryMode::All {
                "all"
            } else {
                "one-at-a-time"
            }
        };
        let toggle = |v| if v { tr("on", "开") } else { tr("off", "关") };
        details.push(
            tr(
                "Host defaults · Next turn · Edit settings.json on host and recheck",
                "主机设置 · 下个普通轮次生效 · 主机修改 settings.json 后复查",
            )
            .into(),
        );
        details.push(ui_format!(
            "Host · Retry {} · Auto compaction {}",
            "主机 · 重试 {} · 自动压缩 {}",
            toggle(policy.retry),
            toggle(policy.auto_compact)
        ));
        details.push(ui_format!(
            "Host · Steer {} · Follow-up {}",
            "主机 · 引导 {} · 后续输入 {}",
            mode(policy.steer),
            mode(policy.follow_up)
        ));
        details.push(
            tr(
                "Host · Cache warming off · No background model requests",
                "主机 · 缓存预热关闭 · 无后台预热请求",
            )
            .into(),
        );
        for name in &policy.host_tools {
            details.push(ui_format!(
                "Host tools · {name} · Check during turn · Approval required",
                "主机工具 · {name} · 运行时核对 · 需要审批"
            ));
        }
    }
    let mut branch_points = Vec::new();
    let mut summary_points = Vec::new();
    let mut current = None;
    if let Some(raw) = data.get("sessionTree") {
        use yiwocode_protocol::native::tree::{Kind, Tree};
        let tree: Tree = serde_json::from_value(raw.clone()).ok()?;
        if data["state"] != "idle"
            || !entries.contains(&("session.tree", State::Available))
            || !entries.contains(&("session.stats", State::Available))
            || !tree.valid()
        {
            return None;
        }
        details.push(ui_format!(
            "/tree  Filter by tree · Current #{} · Latest {} of {} entries",
            "/tree  输入 tree 查看 · 当前 #{} · 最近 {} 项，共 {} 项",
            tree.current,
            tree.nodes.len(),
            tree.total
        ));
        current = Some(tree.current);
        if entries.contains(&("session.tree.navigate", State::Available)) {
            details.push(tr("/tree N · Continue here from answer #N. Add summary to summarize the previous branch with this model.","/tree N · 在原会话从回复 #N 继续。追加 summary 可让当前模型总结离开的分支。").into());
        }
        if let Some(name) = &tree.name {
            details.push(ui_format!(
                "/tree Session name · {name}",
                "/tree 会话名称 · {name}"
            ));
        }
        let counts = &tree.stats;
        details.push(ui_format!(
            "/tree Stats · All {} messages · User {} · Assistant {}",
            "/tree 统计 · 全部 {} 条消息 · 用户 {} · 助手 {}",
            counts.messages,
            counts.users,
            counts.assistants
        ));
        details.push(ui_format!(
            "/tree Stats · Tool calls {} · Results {} · Tokens {} incl. cache",
            "/tree 统计 · 工具调用 {} · 结果 {} · 含缓存共 {} 个 Token",
            counts.calls,
            counts.results,
            counts.tokens
        ));
        for (i, node) in tree.nodes.iter().rev().enumerate() {
            let position = tree.total - i as u32;
            let kind = match node.kind {
                Kind::ModelChange => tr("Model", "模型"),
                Kind::ThinkingLevelChange => tr("Reasoning level", "推理强度"),
                Kind::System => tr("System", "系统"),
                Kind::User => {
                    if node.can_fork {
                        branch_points.push(position);
                    }
                    tr("User", "用户")
                }
                Kind::Step => tr("Assistant step", "助手步骤"),
                Kind::Assistant => {
                    if !data["composer"]["forkBeforeUser"]
                        .as_bool()
                        .unwrap_or_else(|| super::rpi(state))
                    {
                        branch_points.push(position);
                    }
                    if node.can_summarize {
                        summary_points.push(position);
                    }
                    tr("Assistant", "助手")
                }
                Kind::ToolResult => tr("Tool result", "工具结果"),
                Kind::Compaction => tr("Compaction", "压缩"),
                Kind::BranchSummary => tr("Branch summary", "分支摘要"),
                Kind::Navigation => tr("Branch switch", "分支切换"),
                Kind::SessionInfo => tr("Session name", "会话名称"),
                Kind::Other => tr("Other", "其他"),
            };
            let parent = if node.parent == 0 {
                tr("Root", "根节点").to_owned()
            } else {
                ui_format!("Parent #{}", "父节点 #{}", node.parent)
            };
            let marker = if tree.current == position {
                tr("Current · ", "当前 · ")
            } else {
                ""
            };
            details.push(format!("/tree #{position}  {marker}{kind} · {parent}"));
        }
    }
    let mut claude = None;
    if let Some(value) = data.get("claudeSession") {
        let info: yiwocode_protocol::native::inspection::ClaudeSession =
            serde_json::from_value(value.clone()).ok()?;
        if !super::claude(state)
            || data["status"] != "ready"
            || data["state"] != "idle"
            || !info.valid()
        {
            return None;
        }

        let label = if info.fork_pending {
            tr("Branch prepared", "分支已准备")
        } else if info.resumed {
            tr("Resumed", "已恢复")
        } else {
            tr("New session", "新会话")
        };
        details.push(ui_format!(
            "/model  {} · Session effort {}",
            "/model  {} · 会话推理强度 {}",
            b.model.as_ref()?.as_str(),
            info.applied_effort
        ));
        if let Some(context) = &info.context {
            let auto = if context.auto_compact {
                tr("On", "开")
            } else {
                tr("Off", "关")
            };
            details.push(format!(
                "/context  {label} · {} / {} tokens",
                context.used, context.limit
            ));
            details.push(ui_format!(
                "/context  Auto-compact · {auto}",
                "/context  自动压缩 · {auto}"
            ));
        } else {
            details.push(ui_format!(
                "/context  {label} · Use /context for token counts",
                "/context  {label} · 输入 /context 查看令牌数"
            ));
        }
        details.push(ui_format!(
            "/agents  Reported · {}",
            "/agents  原生报告 · {}",
            info.agents.join(", ")
        ));
        details.push(ui_format!(
            "/mcp  Servers in this connection · {}",
            "/mcp  当前连接的服务数 · {}",
            info.mcp_servers
        ));
        details.push(ui_format!(
            "/config  Sources · {}",
            "/config  来源 · {}",
            info.settings.join(", ")
        ));
        for (name, en, zh) in [
            ("policySettings", "Managed policy", "托管策略"),
            ("flagSettings", "Launch", "本次启动"),
            ("localSettings", "Project local", "项目本地"),
            ("projectSettings", "Project", "项目"),
            ("userSettings", "User", "用户"),
        ] {
            let state = if info.settings.iter().any(|v| v == name) {
                tr("reported", "已报告")
            } else {
                tr("not reported", "未报告")
            };
            details.push(format!("/config  {} · {state}", tr(en, zh)));
        }
        details.push(
            tr(
                "/plugins  Refresh plugins and check workspace manifests when enabled by the host.",
                "/plugins  刷新插件，主机启用时检查工作区清单。",
            )
            .into(),
        );
        details.push(tr("/config  /language and /style apply once. Manage persistent settings on the host. Restricted mode can ignore them.","/config  /language 和 /style 只作用于本轮。持久设置由主机管理，受限模式可能忽略。").into());
        details.push(ui_format!(
            "/config  Native text commands · {}",
            "/config  原生文本命令 · {}",
            info.commands
        ));
        details.push(
            tr(
                "/config  Restricted mode · /host for sign-in · /model for model",
                "/config  受限模式 · 用 /host 核对登录方式，用 /model 查看模型",
            )
            .into(),
        );
        details.push(ui_format!(
            "/config  Style · {} · {}",
            "/config  风格 · {} · {}",
            info.style,
            info.styles.join(", ")
        ));
        if let Some(result) = &info.listing {
            use yiwocode_protocol::native::listing::{Listing, SdkState};
            let target = match result {
                Listing::McpDisabled => &mut notices,
                Listing::Mcp { tools } if tools.is_empty() => &mut notices,
                Listing::Sdk { state, .. }
                | Listing::Builtins { state }
                | Listing::Cli { state }
                    if *state != SdkState::Verified =>
                {
                    &mut notices
                }
                _ => &mut details,
            };
            listing::append(target, result, &info.settings);
        }
        claude = Some(info);
    }
    let resources = if let Some(raw) = data.get("promptResources") {
        let entries_from_host: Vec<Resource> = serde_json::from_value(raw.clone()).ok()?;
        if data["state"] != "idle"
            || data["status"] != "ready"
            || !Resource::catalog(&entries_from_host)
            || entries_from_host.iter().any(|r| {
                let name = match r.kind {
                    ResourceKind::Skill => "skills.invoke",
                    ResourceKind::Template => "prompt.template",
                };
                !entries.contains(&(name, State::Available))
            })
        {
            return None;
        }
        entries_from_host
    } else {
        vec![]
    };
    let cycle = if let Some(value) = data.get("turnCycle") {
        let rows: Vec<CycleChoice> = serde_json::from_value(value.clone()).ok()?;
        let current = b.model.as_ref()?.as_str();
        let level = b.effort.as_ref()?.as_str();
        if data["state"] != "idle"
            || data["status"] != "ready"
            || !cycle::valid(&rows, current)
            || !rows[0].efforts.iter().any(|s| s == level)
            || (rows.len() > 1
                && !["model.set", "model.cycle"]
                    .iter()
                    .all(|k| entries.contains(&(*k, State::Available))))
            || (rows[0].efforts.len() > 1
                && !entries.contains(&("thinking.level.cycle", State::Available)))
        {
            return None;
        }
        rows
    } else {
        vec![]
    };
    Some(Report {
        composer: data
            .get("composer")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .ok()?,
        agent,
        grok_plan,
        grok_directory: features
            .get("tools.listDirectory")
            .is_some_and(|item| item["integration"]["state"] == "available"),
        connection_bound: acp,
        resources,
        cycle,
        current,
        branch_points,
        summary_points,
        notices,
        claude,
        details,
        observed_offered: data.get("observedMcpTools").is_some(),
        observed,
        ready: data["status"] == "ready",
        message: repair.unwrap_or(message),
        literal: data["literal"].as_bool()?,
        entries,
    })
}

impl Menu {
    #[cfg(test)]
    pub(super) fn enable(&mut self, feature: &'static str) {
        self.report = Some(Report {
            composer: None,
            agent: None,
            grok_plan: false,
            grok_directory: false,
            connection_bound: false,
            claude: None,
            ready: true,
            resources: vec![],
            cycle: if feature == "model.set" {
                ["local/test", "local/other"]
                    .into_iter()
                    .map(|id| CycleChoice {
                        id: id.into(),
                        efforts: vec!["low".into()],
                    })
                    .collect()
            } else {
                vec![]
            },
            current: None,
            branch_points: vec![],
            summary_points: vec![],
            notices: vec![],
            details: vec![],
            observed_offered: false,
            observed: vec![],
            message: "Ready",
            literal: true,
            entries: vec![(feature, State::Available)],
        });
    }
    fn claude(&self) -> Option<&yiwocode_protocol::native::inspection::ClaudeSession> {
        self.report.as_ref()?.claude.as_ref()
    }
    fn history_unavailable(&self) -> bool {
        self.report.as_ref().is_some_and(|r| r.ready)
            && !self.claude().is_some_and(|info| info.history_probe)
    }
    pub(super) fn choice<'a>(
        &self,
        text: &'a str,
    ) -> Option<(yiwocode_protocol::native::turn::Choice, &'a str)> {
        use yiwocode_protocol::native::{listing::Listing, turn};
        if let Some((entry, arg)) = shortcuts::pi_arguments(text)
            && entry.action.is_some()
        {
            if entry.kind == shortcuts::PiKind::Tree && self.navigation(text).is_none() {
                return None;
            }
            return yiwocode_protocol::native::local::Local::parse(entry.name, Some(arg))
                .map(|op| (turn::Choice::Local(op), arg));
        }
        if matches!(
            text.trim(),
            "/recap" | "/list-agents" | "/native-archive" | "/native-unarchive" | "/native-untag"
        ) {
            return yiwocode_protocol::native::local::Local::parse(&text.trim()[1..], None)
                .map(|op| (turn::Choice::Local(op), ""));
        }
        if let Some((command, arg)) = text.trim_start().split_once(' ')
            && matches!(
                command,
                "/code-review" | "/color" | "/goal" | "/native-tag" | "/native-title"
            )
        {
            let arg_value = if command == "/goal" && arg == "status" {
                None
            } else {
                Some(arg)
            };
            return yiwocode_protocol::native::local::Local::parse(&command[1..], arg_value)
                .map(|op| (turn::Choice::Local(op), arg));
        }
        if let Some((cmd, rest)) = text.trim_start().split_once(' ')
            && matches!(
                cmd,
                "/mcp-tool" | "/mcp-call" | "/mcp-read" | "/mcp-reconnect"
            )
        {
            let Some(Listing::Mcp { tools }) = &self.claude()?.listing else {
                return None;
            };
            if matches!(cmd, "/mcp-read" | "/mcp-reconnect") && self.claude()?.resumed {
                let tool = tools.iter().find(|t| t.name == rest)?.clone();
                let option = if cmd == "/mcp-read" {
                    turn::Choice::McpRead(tool)
                } else {
                    turn::Choice::McpReconnect(tool)
                };
                return option.valid().then_some((option, rest));
            }
            let (name, prompt) = rest.split_once(char::is_whitespace)?;
            let tool = tools.iter().find(|t| t.name == name)?;
            if cmd == "/mcp-call" {
                turn::Choice::arguments(prompt)?;
                return self
                    .claude()?
                    .resumed
                    .then(|| (turn::Choice::McpCall(tool.clone()), prompt));
            }
            return (!prompt.trim().is_empty())
                .then(|| (turn::Choice::McpTool(tool.clone()), prompt));
        }
        turn::parse(text)
    }
    pub(super) fn navigation(
        &self,
        text: &str,
    ) -> Option<yiwocode_protocol::native::tree::Navigation> {
        let (entry, argument) = shortcuts::pi_arguments(text)?;
        if entry.kind != shortcuts::PiKind::Tree {
            return None;
        }
        let nav = yiwocode_protocol::native::tree::Navigation::parse(argument)?;
        (self.has(entry.required(argument))
            && self.branch_points().contains(&nav.position)
            && self.report.as_ref()?.current != Some(nav.position)
            && (!nav.summarize || self.report.as_ref()?.summary_points.contains(&nav.position)))
        .then_some(nav)
    }

    pub(super) fn empty_summary(&self, text: &str) -> bool {
        text.strip_suffix(" summary")
            .and_then(|direct| self.navigation(direct))
            .is_some_and(|n| !n.summarize && self.navigation(text).is_none())
    }

    pub(super) fn branch_points(&self) -> &[u32] {
        self.report.as_ref().map_or(&[], |r| &r.branch_points)
    }
    fn composer(&self) -> Option<&Composer> {
        self.report.as_ref()?.composer.as_ref()
    }
    pub(super) fn catalog_models(&self, state: &Snapshot) -> bool {
        self.composer()
            .map_or_else(|| super::codex(state), |c| c.catalog_models)
    }
    pub(super) fn tuning(&self, state: &Snapshot) -> bool {
        self.catalog_models(state)
            || self.has("reasoning")
            || self.cycle().len() > 1
            || self.cycle().first().is_some_and(|c| c.efforts.len() > 1)
    }
    fn observed_tools(&self) -> bool {
        self.report
            .as_ref()
            .is_some_and(|r| r.ready && (r.observed_offered || !r.observed.is_empty()))
    }
    pub(super) fn inputs(&self) -> Option<(bool, bool)> {
        self.composer().map(|c| (c.project, c.device))
    }
    pub(super) fn handoff(&self, state: &Snapshot) -> Option<&str> {
        if let Some(c) = self.composer() {
            return c
                .handoff_targets
                .iter()
                .find(|id| crate::tui::Agent::for_profile(id).is_some())
                .map(String::as_str);
        }
        // Old servers expose only the original two-way native transfer.
        if super::rpi(state) {
            Some("claude")
        } else if super::claude(state) {
            Some("rpi")
        } else {
            None
        }
    }
    pub(super) fn codex_syntax(&self, state: &Snapshot) -> bool {
        self.composer()
            .and_then(|c| c.syntax.as_deref())
            .map_or_else(|| super::codex(state), |s| s == "codex")
    }
    fn tree_syntax(&self, state: &Snapshot) -> bool {
        self.composer()
            .and_then(|c| c.syntax.as_deref())
            .map_or_else(|| pi(state) || super::rpi(state), |s| s == "tree")
    }
    fn has_tree(&self) -> bool {
        self.report.as_ref().is_some_and(|r| r.current.is_some())
    }
    pub(super) fn branch_available(&self, branch: super::Branch) -> bool {
        if self.has_tree() {
            !branch.clear
                && match branch.position {
                    None => self.has("session.clone"),
                    Some(pos) => self.has("session.fork") && self.branch_points().contains(&pos),
                }
        } else {
            self.has("session.fork") && (!branch.clear || self.has("display.clear"))
        }
    }
    pub(super) fn agent(&self) -> Option<&str> {
        self.report.as_ref()?.agent.as_deref()
    }
    pub(super) fn grok_plan(&self) -> bool {
        self.report.as_ref().is_some_and(|r| r.grok_plan)
    }
    pub(super) fn branch_pending(&self) -> bool {
        self.claude().is_some_and(|s| s.fork_pending)
    }
    fn resources(&self) -> &[Resource] {
        self.report.as_ref().map_or(&[], |r| &r.resources)
    }

    pub(super) fn resource(&self, text: &str) -> Option<&Resource> {
        self.resources().iter().find(|r| r.matches(text))
    }

    pub(super) fn cycle(&self) -> &[CycleChoice] {
        self.report.as_ref().map_or(&[], |r| &r.cycle)
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.report
            .as_ref()
            .is_some_and(|r| r.entries.contains(&(name, State::Available)))
    }

    pub(super) fn resource_refused(&mut self) {
        self.refusal = true;
    }
    pub(super) fn resource_expired(&mut self) {
        self.resource_refused();
        self.invalidate();
    }
    pub(super) fn invalidate(&mut self) {
        self.scoped = None;
    }
    pub(super) fn details(&self) -> bool {
        self.details
    }
    pub(super) fn open(&mut self) {
        // A background probe can race a prompt transition. Retry once on
        // explicit entry without replacing a live lookup or a denial.
        // A process or a named role can disappear without a new session revision.
        if self
            .report
            .as_ref()
            .is_none_or(|report| report.connection_bound || report.agent.is_some())
            && self.pending.is_none()
        {
            self.report = None;
            self.invalidate();
        }
        self.inspection = Lookup::Basic;
        self.details = true;
        self.start = 0;
        self.filter.clear();
        self.cursor = None;
    }
    fn observed_mcp(&mut self) {
        self.open();
        self.filter = "mcp".into();
        self.invalidate();
    }
    pub(super) fn inspect(&mut self, name: &str) {
        self.open();
        self.filter = name.into();
        self.lookup = Lookup::shortcut(name);
        self.inspection = self.lookup;
        if self.lookup != Lookup::Basic {
            self.invalidate();
        }
    }
    fn history_target(&self) -> Option<Lookup> {
        if !matches!(
            self.inspection,
            Lookup::Basic | Lookup::History | Lookup::Records
        ) || self.pending.is_some()
            || !self.claude()?.history_probe
        {
            return None;
        }
        let target = match self.filter.trim() {
            "history" => Lookup::History,
            "records" => Lookup::Records,
            _ => return None,
        };
        (target != self.inspection).then_some(target)
    }
    fn detail_key(&mut self, event: &Event, claude: bool) {
        let Event::Key(k) = event else { return };
        if k.kind == KeyEventKind::Release {
            return;
        }
        match k.code {
            Key::Esc => {
                self.details = false;
                self.closed = true;
            }
            Key::Enter if claude && k.modifiers.is_empty() => {
                if let Some(target) = self.history_target() {
                    self.inspection = target;
                    self.lookup = target;
                    self.start = 0;
                    self.invalidate();
                }
            }
            Key::Char('r') if k.modifiers == KeyModifiers::CONTROL => {
                if self.pending.is_some() {
                    return;
                }
                if claude {
                    // Only the selected operation may be repeated. A filter can
                    // match a service name without authorizing a new connection.
                    self.lookup = match self.inspection {
                        Lookup::Records | Lookup::History if self.history_unavailable() => {
                            Lookup::Basic
                        }
                        scope => scope,
                    };
                    self.start = 0;
                }
                self.invalidate();
            }
            Key::Up => self.start = self.start.saturating_sub(1),
            Key::Down => self.start = self.start.saturating_add(1),
            Key::PageUp => self.start = self.start.saturating_sub(8),
            Key::PageDown => self.start = self.start.saturating_add(8),
            Key::Home => self.start = 0,
            Key::Backspace => {
                self.filter.pop();
                self.start = 0;
            }
            Key::Char(c)
                if (c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
                    && self.filter.len() + c.len_utf8() <= 96 =>
            {
                self.filter.push(c.to_ascii_lowercase());
                self.start = 0;
            }
            _ => (),
        }
    }
    pub(super) fn render(&mut self, frame: &mut Frame, state: &Snapshot) {
        frame.title = tr("Session capabilities", "会话能力").into();
        frame.keys = tr(
            " Type to filter  ↑↓ scroll  Ctrl+R recheck  Esc draft ",
            " 输入筛选  ↑↓ 滚动  Ctrl+R 复查  Esc 草稿 ",
        )
        .into();
        let b = &state.binding;
        frame.rows.push(format!(
            "{} · {}",
            b.profile_id.as_str(),
            b.model.as_ref().map_or("", |v| v.as_str())
        ));
        let Some(report) = &self.report else {
            frame.rows.push(
                if self.pending.is_some() {
                    tr("Checking…", "检查中…")
                } else {
                    tr(
                        "Unavailable. Ctrl+R to retry.",
                        "暂不可用，请按 Ctrl+R 重试。",
                    )
                }
                .into(),
            );
            return;
        };
        frame.rows.push(report.message.into());
        if let Some(agent) = &report.agent {
            frame
                .rows
                .push(ui_format!("AGY agent · {agent}", "AGY 角色 · {agent}"));
        }
        if let Some(yiwocode_protocol::native::listing::Listing::Config {
            layers: Some(layers),
            ..
        }) = report
            .claude
            .as_ref()
            .and_then(|info| info.listing.as_ref())
            && matches!(
                layers.as_ref(),
                yiwocode_protocol::native::listing::FileLayers::Unavailable { .. }
            )
        {
            frame.rows.push(
                tr(
                    "/config  File check unavailable · Check host files and SDK, then Ctrl+R",
                    "/config  文件检查不可用 · 请在主机检查文件和 SDK，按 Ctrl+R 重试",
                )
                .into(),
            );
        }
        let history = matches!(self.filter.as_str(), "history" | "records")
            && report.claude.as_ref().is_some_and(|c| {
                matches!(
                    c.listing,
                    Some(
                        yiwocode_protocol::native::listing::Listing::History { .. }
                            | yiwocode_protocol::native::listing::Listing::HistoryUnavailable {}
                            | yiwocode_protocol::native::listing::Listing::Records { .. }
                            | yiwocode_protocol::native::listing::Listing::RecordsUnavailable {}
                    )
                )
            });
        let matches = report
            .details
            .iter()
            .chain(report.observed.iter())
            .map(|name| (name.as_str(), None))
            .chain(report.entries.iter().map(|(key, kind)| (*key, Some(kind))))
            .filter(|(key, kind)| {
                (!key.starts_with("/tree #") || !self.filter.trim().is_empty())
                    && (!history || kind.is_none())
                    && key.to_ascii_lowercase().contains(self.filter.trim())
                    && (!super::rpi(state)
                        || self.filter.trim() != "mcp"
                        || kind.is_none()
                        || matches!(*key, "mcp.enabled" | "mcp.tools" | "mcp.call"))
            });
        let shown: Vec<_> = report
            .notices
            .iter()
            .map(|row| (row.as_str(), None))
            .chain(matches)
            .collect();
        frame.rows.push(format!(
            "{} · {}  {}",
            tr("Filter", "筛选"),
            self.filter,
            shown.len()
        ));
        let policy = (super::agy(state) || super::grok(state)) && report.ready;
        let host_tools = policy && self.has("toolEvents");
        wrap(
            &mut frame.rows,
            if super::claude(state)
                && self.history_unavailable()
                && matches!(self.filter.trim(), "history" | "records")
            {
                if self.claude().is_some_and(|info| !info.resumed) {
                    tr(
                        "Finish your first message, then try again.",
                        "首条消息完成后重试。",
                    )
                } else {
                    tr(
                        "Ask the host operator to check the Claude history SDK.",
                        "请主机管理员核对 Claude 历史 SDK。",
                    )
                }
            } else if super::claude(state) && self.history_target().is_some() {
                if self.history_target() == Some(Lookup::Records) {
                    tr(
                        "Enter opens /records. Ctrl+R repeats the current check.",
                        "按 Enter 打开 /records。Ctrl+R 复查当前操作。",
                    )
                } else {
                    tr(
                        "Enter opens /history. Ctrl+R repeats the current check.",
                        "按 Enter 打开 /history。Ctrl+R 复查当前操作。",
                    )
                }
            } else if super::claude(state)
                && report.ready
                && self.pending.is_none()
                && !self.filter.trim().is_empty()
                && shown.is_empty()
            {
                tr(
                    "No matching capability. Clear the filter or press Esc and type / to choose an available command.",
                    "没有匹配的能力。请清空筛选，或按 Esc 后输入 / 选择可用命令。",
                )
            } else if history {
                tr(
                    "Current session · A reply can have multiple records. Ctrl+R to recheck.",
                    "当前会话 · 一次回复可能包含多条记录，按 Ctrl+R 复查。",
                )
            } else if super::pi(state)
                && report.ready
                && shown.is_empty()
                && !self.filter.trim().is_empty()
            {
                tr(
                    "No match. Clear the filter or check the host and press Ctrl+R.",
                    "没有匹配结果。清空筛选或检查主机后按 Ctrl+R。",
                )
            } else if super::grok(state) && report.ready {
                if host_tools {
                    tr(
                        "Ask Grok in a message. Host permissions apply. Operations needing approval stop.",
                        "可在消息中向 Grok 提出请求。按主机权限执行，需要审批时操作会停止。",
                    )
                } else {
                    tr(
                        "This server supports Grok text only. Tools are disabled.",
                        "此服务器仅支持 Grok 文本对话，工具已停用。",
                    )
                }
            } else if super::agy(state) && report.ready && turn(state) == "idle" {
                tr(
                    "Ctrl+R · Host and quota. Host rules apply. AGY denies approval requests.",
                    "Ctrl+R · 检查主机与额度。遵循主机规则，需审批的操作会被拒绝。",
                )
            } else if policy && !host_tools {
                tr(
                    "This server supports AGY text only. Tools are disabled.",
                    "此服务器仅支持 AGY 文本对话，工具已停用。",
                )
            } else if host_tools {
                tr(
                    "AGY lists tools only during a live turn. Ask in a message. Host permissions apply and requests for approval are denied.",
                    "AGY 仅在轮次运行时报告工具。可在消息中提出请求。按主机权限执行，需审批的操作会被拒绝。",
                )
            } else {
                tr(
                    "Not verified: recheck host. Not integrated: update YiwoCode.",
                    "尚未核实请复查主机，尚未接入请更新 YiwoCode。",
                )
            },
            frame.width.max(1),
        );
        if super::rpi(state)
            && report.ready
            && (self.filter.trim() == "mcp"
                || (self.filter.is_empty() && report.observed.is_empty()))
        {
            wrap(
                &mut frame.rows,
                tr(
                    "Each turn opens fresh connections. Tools shown were observed earlier. For setup, login or reconnect, use /mcp on the RPi host. Recheck here, then request a tool and review its approval.",
                    "每轮重新连接。工具列表仅表示曾经观察到。配置、登录或重连请在 RPi 主机用 /mcp，返回复查后请求工具并审批。",
                ),
                frame.width.max(1),
            );
        }
        self.start = self.start.min(shown.len().saturating_sub(1));
        for (key, kind) in shown.into_iter().skip(self.start) {
            if frame.rows.len() >= frame.height {
                break;
            }
            if let Some(kind) = kind {
                let label = if super::rpi(state) && key == "mcp.enabled" {
                    if self.has("mcp.enabled") {
                        tr(
                            "Configured · connection unverified",
                            "已配置 · 尚未核实连接",
                        )
                    } else {
                        tr(
                            "Off or unavailable · Check host mcp.json and tools",
                            "未启用或不可用 · 检查主机 mcp.json 和工具",
                        )
                    }
                } else if super::pi(state)
                    && *kind == State::Unsupported
                    && key.starts_with("tools.")
                {
                    tr("Off · Check Pi tools on host", "未启用 · 检查主机 Pi 工具")
                } else if policy
                    && matches!(
                        key,
                        "tools.read" | "tools.edit" | "tools.write" | "tools.shell"
                    )
                {
                    match kind {
                        _ if !host_tools => State::NotIntegrated.label(),
                        State::Busy => {
                            tr("Listed · host policy applies", "已列出 · 受主机权限约束")
                        }
                        State::Unknown => tr("Check during a turn", "运行时可查"),
                        _ => kind.label(),
                    }
                } else {
                    kind.label()
                };
                frame.rows.push(format!("{label} · {key}"));
            } else if report.observed.iter().any(|tool| tool == key) {
                wrap(
                    &mut frame.rows,
                    &format!(
                        "{} · {key}",
                        tr("Observed · approval required", "曾报告 · 需要审批")
                    ),
                    frame.width.max(1),
                );
            } else {
                wrap(&mut frame.rows, key, frame.width.max(1));
            }
        }
    }
}

impl Room {
    pub(in crate::tui::live) fn discover(&mut self, wire: &Wire, token: &str) {
        if !self.coding() || self.offline {
            self.coding.capabilities = Menu::default();
            return;
        }
        let state = self.snapshot();
        let scope = (
            state.binding.binding_id.as_str().to_owned(),
            state.revision,
            turn(state).to_owned(),
            state
                .inputs
                .first()
                .map(|q| &q.input_id)
                .or_else(|| state.approvals.first().map(|q| &q.approval_id))
                .map(|id| id.as_str().to_owned()),
        );
        if self.coding.capabilities.scoped.as_ref() == Some(&scope) {
            return;
        }
        let host = super::agy(state) && turn(state) == "idle" && self.coding.capabilities.details;
        let lookup = std::mem::take(&mut self.coding.capabilities.lookup);
        let lookup = if host { Lookup::Host } else { lookup };
        let path = format!("sessions/{}/capabilities{}", self.id(), lookup.suffix());
        let token = Zeroizing::new(token.to_owned());
        let wire = wire.clone();
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let response = wire
                .request(&path, None, Some(&token), 200)
                .await
                .and_then(|bytes| Ok(yiwocode_protocol::http::decode(1, &bytes)?));
            let _ = tx.send(response);
        });
        let menu = &mut self.coding.capabilities;
        menu.scoped = Some(scope);
        menu.report = None;
        menu.pending = Some(Pending { task, rx, lookup });
        menu.cursor = None;
    }

    pub(in crate::tui) fn poll_capabilities(&mut self) -> bool {
        let menu = &mut self.coding.capabilities;
        let Some(pending) = &mut menu.pending else {
            return false;
        };
        let result = match pending.rx.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Ok(Ok(data)) => decode(data, self.replay.snapshot(), pending.lookup),
            Ok(Err(Error::Denied | Error::Status(403))) => Some(Report {
                composer: None,
                agent: None,
                grok_plan: false,
                grok_directory: false,
                connection_bound: false,
                claude: None,
                message: tr(
                    "Access denied. Check project access.",
                    "权限不足。请核对项目权限。",
                ),
                ready: false,
                literal: false,
                resources: vec![],
                cycle: vec![],
                current: None,
                branch_points: vec![],
                summary_points: vec![],
                notices: vec![],
                details: vec![],
                observed_offered: false,
                observed: vec![],
                entries: Vec::new(),
            }),
            _ => None,
        };
        menu.pending = None;
        menu.report = result;
        menu.cursor = None;
        true
    }

    fn resource_completion(&self) -> Option<&Resource> {
        if (self.caret() < self.draft.len() && !self.draft[self.caret()..].starts_with(' '))
            || !(self.draft.starts_with("/skill ") || self.draft.starts_with("/template "))
        {
            return None;
        }
        let prefix = &self.draft[..self.caret()];
        if !prefix.contains(' ') {
            return None;
        }
        self.coding
            .capabilities
            .resources()
            .iter()
            .find(|r| r.command().starts_with(prefix))
    }

    pub(in crate::tui) fn completes_on_tab(&self) -> bool {
        self.slash_open() || self.resource_completion().is_some()
    }

    pub(in crate::tui) fn slash_open(&self) -> bool {
        let menu = &self.coding.capabilities;
        menu.details
            || (!menu.closed
                && self.editor_active()
                && slash::query(&self.draft, self.caret()).is_some())
    }

    fn idle_source(&self) -> bool {
        let state = self.snapshot();
        !state.shared
            && state.active_turn.is_none()
            && state.state.as_str() != "archived"
            && self.position.delivery.is_none()
            && self.position.uncertain.is_none()
    }

    pub(super) fn can_copy_history(&self) -> bool {
        self.idle_source() && self.coding.capabilities.has("session.clone")
    }

    pub(super) fn can_branch(&self, clear: bool) -> bool {
        let menu = &self.coding.capabilities;
        self.idle_source()
            && menu.has("session.fork")
            && (!menu.has_tree() || !menu.branch_points().is_empty())
            && menu.claude().is_none_or(|info| info.resumed)
            && (!clear
                || menu.has("display.clear")
                    && menu
                        .claude()
                        .is_some_and(|info| info.session_actions.iter().any(|a| a == "clear")))
    }

    fn slash_items(&self) -> Vec<&'static str> {
        let Some(prefix) = slash::query(&self.draft, self.caret()) else {
            return vec![];
        };
        self.offered_commands()
            .into_iter()
            .filter(|name| name.starts_with(prefix))
            .collect()
    }

    fn offered_commands(&self) -> Vec<&'static str> {
        let mut items = vec!["status"];
        if self.coding.capabilities.observed_tools() {
            items.push("mcp");
        }
        if self.position.delivery.is_none()
            && self.position.uncertain.is_none()
            && self.snapshot().active_turn.is_none()
        {
            if self.coding.capabilities.tuning(self.snapshot())
                && !self.coding.capabilities.codex_syntax(self.snapshot())
            {
                items.push("effort");
            }
            let menu = &self.coding.capabilities;
            for (feature, name) in [
                ("permission.mode", "mode"),
                ("tools.select", "tools"),
                ("prompt.append", "append"),
                ("output.structured", "json"),
                ("agent.delegate", "subagent"),
            ] {
                if menu.has(feature) {
                    items.push(name);
                }
            }
            if menu.codex_syntax(self.snapshot()) {
                for entry in shortcuts::codex_commands() {
                    if menu.has(entry.feature) && !items.contains(&entry.name) {
                        items.push(entry.name);
                    }
                }
            }
            if menu.tree_syntax(self.snapshot()) {
                for entry in shortcuts::pi_commands() {
                    if menu.has(entry.feature)
                        && (entry.kind != shortcuts::PiKind::Cycle || menu.cycle().len() > 1)
                    {
                        items.push(entry.name);
                    }
                }
            }
            if let Some(info) = menu.claude() {
                for item in shortcuts::inspections() {
                    let available = if matches!(item.name, "history" | "records") {
                        info.history_probe
                    } else {
                        menu.has(item.feature)
                    };
                    if available {
                        items.push(item.name);
                    }
                }
                for action in shortcuts::actions() {
                    if action.offered(info, |feature| menu.has(feature)) {
                        items.push(action.name);
                    }
                }
            }
            if self.can_copy_history() {
                items.push("clone");
            }
            for (feature, name) in [
                ("session.fork", "fork"),
                ("display.clear", "clear"),
                ("session.compact.start", "compact"),
            ] {
                if name == "clear"
                    && !menu
                        .claude()
                        .is_some_and(|info| info.session_actions.iter().any(|n| n == name))
                {
                    continue;
                }
                if matches!(name, "fork" | "clear") && !self.can_branch(name == "clear") {
                    continue;
                }
                if menu.has(feature) {
                    items.push(name);
                }
            }
        }
        items
    }

    pub(super) fn export_format(&self) -> Option<yiwocode_protocol::native::export::Format> {
        use yiwocode_protocol::native::export::Format;
        let format = match self.draft.trim_start() {
            "/export html" => Format::Html,
            "/export jsonl" => Format::Jsonl,
            _ => return None,
        };
        (self.menu_flags().pi_export
            && !self.position.context.active()
            && self
                .coding
                .capabilities
                .has(&format!("session.export.{}", format.extension())))
        .then_some(format)
    }

    pub(super) fn slash_hint(&self) -> Option<String> {
        if self.editor_active()
            && self.coding.capabilities.codex_syntax(self.snapshot())
            && let Some(name) = self
                .draft
                .trim_start()
                .strip_prefix('/')
                .and_then(|s| s.split(' ').next())
        {
            let hints = shortcuts::codex_commands()
                .iter()
                .filter(|e| e.name == name && self.coding.capabilities.has(e.feature))
                .map(|e| tr(e.hint.en, e.hint.zh))
                .collect::<Vec<_>>();
            if !hints.is_empty() {
                return Some(hints.join(" · "));
            }
        }
        if self.editor_active()
            && pi(self.snapshot())
            && let Some((entry, _)) = shortcuts::pi_arguments(&self.draft)
            && let Some(hint) = &entry.hint
        {
            return Some(tr(hint.en, hint.zh).into());
        }
        if self.editor_active()
            && pi(self.snapshot())
            && self.draft.trim_start().starts_with("/tree ")
        {
            return Some(
                if let Some(nav) = self.coding.capabilities.navigation(&self.draft) {
                    let n = nav.position;
                    if nav.summarize {
                        ui_format!(
                            "Switch to #{n} · This model summarizes the old branch · Files stay",
                            "转到 #{n} · 由当前模型总结离开的分支 · 文件不回退"
                        )
                    } else {
                        ui_format!(
                            "Continue from #{n} · No summary · History and files stay",
                            "从 #{n} 继续 · 不作摘要 · 保留历史和文件"
                        )
                    }
                } else if self.coding.capabilities.empty_summary(&self.draft) {
                    tr(
                        "There is no content to summarize on the branch you are leaving.",
                        "要离开的分支没有可供总结的内容。",
                    )
                    .into()
                } else {
                    tr(
                        "/tree N [summary] · Choose another answer number from /tree",
                        "/tree N [summary] · 从 /tree 选择其他回复编号",
                    )
                    .into()
                },
            );
        }
        if self.editor_active()
            && pi(self.snapshot())
            && self.draft.trim_start().starts_with("/rename ")
        {
            return Some(
                if self.coding.capabilities.has("session.name.set") {
                    tr(
                        "Pi history only · 1–80 letters, digits, spaces, _ or - · No model call",
                        "仅 Pi 历史 · 限 1–80 个中英文字、数字、空格、_ 或 - · 不请求模型",
                    )
                } else {
                    tr(
                        "Pi needs saved history. Check /tree after a reply.",
                        "Pi 需要已保存的历史。收到回复后用 /tree 查看。",
                    )
                }
                .into(),
            );
        }
        if self.editor_active()
            && !self.coding.capabilities.resources().is_empty()
            && (self.draft.starts_with("/template ") || self.draft.starts_with("/skill "))
        {
            let menu = &self.coding.capabilities;
            if let Some(r) = menu.resource(&self.draft) {
                let revision = &r.revision[..8];
                return Some(if self.position.context.active() {
                    tr(
                        "Remove turn settings and files first.",
                        "请先移除本轮设置和附件。",
                    )
                    .into()
                } else {
                    ui_format!(
                        "{revision} · Send host instructions and arguments to this model",
                        "{revision} · 将主机指令和参数发送给当前模型"
                    )
                });
            }
            let prefix = if self.resource_completion().is_some() {
                &self.draft[..self.caret()]
            } else {
                &self.draft
            };
            let choices = menu
                .resources()
                .iter()
                .filter(|r| r.command().starts_with(prefix))
                .take(4)
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            return Some(if choices.is_empty() {
                tr("No match · /status to recheck", "未匹配 · 用 /status 复查").into()
            } else {
                ui_format!(
                    "Host · {choices} · Tab complete",
                    "主机 · {choices} · Tab 补全"
                )
            });
        }
        if self.editor_active()
            && super::claude(self.snapshot())
            && self.draft.split_whitespace().next() == Some("/code-review")
            && !(self.coding.capabilities.has("command.review")
                && self.coding.capabilities.claude().is_some_and(|c| {
                    c.resumed && c.session_actions.iter().any(|op| op == "code-review")
                }))
        {
            let menu = &self.coding.capabilities;
            let idle = self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && self.snapshot().active_turn.is_none()
                && menu.scoped.is_some()
                && menu.pending.is_none()
                && menu.report.as_ref().is_some_and(|r| r.ready)
                && !menu.branch_pending();
            return Some(review_unavailable(menu.claude().map(|c| c.resumed), idle).into());
        }

        if self.editor_active()
            && let Some(info) = self.coding.capabilities.claude()
            && let Some((name, arg)) = self.draft.trim_start().split_once(' ')
        {
            use yiwocode_protocol::native::turn::AGENTS;
            let task = tr("then task", "然后输入任务");
            match name {
                "/agent" => {
                    let list = info
                        .agents
                        .iter()
                        .filter(|v| AGENTS.contains(&v.as_str()))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    let policy =
                        if matches!(arg.split_whitespace().next(), Some("Plan" | "Explore")) {
                            tr(" · Read only", " · 只读")
                        } else {
                            ""
                        };
                    return Some(format!("Claude · {list} · {task}{policy}"));
                }
                "/style" => return Some(format!("Claude · {} · {task}", info.styles.join(", "))),
                "/native-title"=>return Some(tr("/native-title · SDK · 1–80 letters, digits, spaces, _ or -", "/native-title 标题 · SDK · 1–80 个中英文字、数字、空格、_ 或 -").into()),
                "/native-tag"=>return Some(tr("Claude · /native-tag label · Up to 80 letters, digits, spaces, _ or -","Claude · /native-tag 标签 · 最多 80 个中英文字、数字、空格、_ 或 -").into()),
                "/code-review" | "/skill" | "/init" if arg.contains('@')=>return Some(tr("Remove @ to prevent automatic file inclusion. Paste the text to send.", "请移除 @，避免自动附加文件。请粘贴要发送的文字。").into()),
                "/code-review"=>return Some(tr("/code-review text snippet · Sends that line to a separate Claude review agent · Model call, no tools or files · 1–2000 ASCII or Chinese characters, start with a letter or digit, single spaces, no backticks or @","/code-review text 片段 · 将这一行交给独立 Claude 审阅代理 · 调用模型，无工具和文件 · 1–2000 个 ASCII 或汉字，以字母、数字或汉字开头，单空格，不含反引号或 @").into()),
                "/rename"=>return Some(tr("Claude · /rename title · 1–80 letters, digits, spaces, _ or -","Claude · /rename 名称 · 1–80 个中英文字、数字、空格、_ 或 -").into()),
                "/color"=>return Some("Claude · /color red | blue | green | yellow | purple | orange | pink | cyan".into()),
                "/recap"=>return Some(tr("Claude · One-line recap · Calls the model","Claude · 一行会话摘要 · 调用模型").into()),
                "/list-agents"=>return Some(tr("Claude · Check peers · Other sessions stay private","Claude · 检查可联系代理 · 其他会话内容保密").into()),
                "/goal"=>return Some(tr("Claude · /goal status | clear | run condition · Up to two turns + evaluation. No tools or saved native history.","Claude · /goal status 查看、clear 清除、run 条件 · 最多两轮模型及评估，无工具，不写原生历史").into()),
                "/read-state"=>return Some(tr("/read-state latest task · Reuse the previous verified Read · Edits still require approval","/read-state latest 任务 · 复用上轮已核实的读取 · 编辑仍需审批").into()),
                "/root"=>return Some(tr("/root subdir task · Registers a project directory for this turn · Read and questions only","/root 子目录 任务 · 本轮登记项目目录 · 仅读取与提问").into()),
                "/init"=>return Some(tr("/init project task · Review each read and CLAUDE.md change","/init project 任务 · 逐项审批读取和 CLAUDE.md 修改").into()),
                "/skill" => return Some(skill_hint(arg, &info.builtin_skills)),
                "/suggest"=>return Some(tr("Claude · /suggest off task · on after first reply may call the model again. No auto-send.","Claude · /suggest off 任务 · 首次回复后可选 on，可能另调模型。不会自动发送。").into()),
                "/deny-tools"=>return Some(tr("Claude · /deny-tools Edit,Write task · Block for this turn","Claude · /deny-tools Edit,Write 任务 · 仅本轮禁用").into()),
                "/checkpoint"=>return Some(tr("Claude · /checkpoint on task · Save native file backups · Read, Edit and Write only","Claude · /checkpoint on 任务 · 原生文件备份 · 仅限读取、编辑与写入").into()),
                "/rewind"=>return Some(tr("Claude · /rewind latest · Preview restoring files before approval","Claude · /rewind latest · 先预览再审批文件恢复").into()),
                "/budget"=>return Some(tr("Claude · /budget 1..1000000 task · USD millionths · estimate checked after response, may exceed · no tools","Claude · /budget 1..1000000 任务 · 百万分之一美元 · 回复后按估算检查，可能超额 · 无工具").into()),
                "/bare"=>return Some(tr("/bare on task · Minimal startup · No tools · Keeps history and may include working directory","/bare on 任务 · 精简启动 · 无工具 · 保留历史，可能包含工作目录").into()),
                "/dynamic"=>return Some(tr("/dynamic off task · Exclude dynamic prompt sections · No tools · May include working directory","/dynamic off 任务 · 排除动态提示段 · 无工具 · 可能包含工作目录").into()),
                "/system"=>return Some(tr("Claude · /system outline task · Replace instructions with outline preset · no tools","Claude · /system outline 任务 · 用提纲预设替换指令 · 无工具").into()),
                "/append"=>return Some(tr("Claude · /append outline task · Add outline instructions · no tools","Claude · /append outline 任务 · 追加提纲指令 · 无工具").into()),
                "/prompts"=>return Some(tr("Claude · /prompts host task · Keep tool approvals with the host","Claude · /prompts host 任务 · 工具审批交由主机处理").into()),
                "/receipt"=>return Some(tr("Claude · /receipt on task · Check the exact native input","Claude · /receipt on 任务 · 核对原生接收内容").into()),
                "/delegate"=>return Some(tr("Claude · /delegate general-purpose task · Review one background subagent. Additional model calls.","Claude · /delegate general-purpose 任务 · 审批一个后台子代理，增加模型调用。").into()),
                "/language"=>return Some(tr("Claude · /language Chinese or English · task · This turn only","Claude · /language Chinese 或 English 加任务 · 只在本轮生效").into()),
                "/use-model"=>return Some(tr("Claude · /use-model current task · Apply the authorized model for this turn","Claude · /use-model current 任务 · 本轮显式选择已授权的模型").into()),
                "/mode"=>return Some(tr("Claude · /mode plan task · Read requests and questions only","Claude · /mode plan 任务 · 只可申请读取和提问").into()),
                "/thinking"=>return Some(tr("Claude · /thinking off task · Ask to omit extended thinking","Claude · /thinking off 任务 · 请求关闭本轮扩展思考").into()),
                "/fetch"=>return Some(info.fetch_page.as_ref().map(|p|format!("/fetch {p} {}",tr("task · Review URL and prompt before the host contacts the site","任务 · 主机访问站点前核对网址和提问"))).unwrap_or_else(||tr("No public page enrolled. Ask the host, then refresh.","主机尚未登记公开页面，请联系管理员后刷新。").into())),
                "/monitor"=>return Some(tr("/monitor shell task · Approve one host command, 1–300 s. Output may trigger model calls. Stop ends this turn.","/monitor shell 任务 · 审批一条主机命令，1–300 秒。输出可能触发模型调用。停止会结束本轮。").into()),
                "/job"=>return Some(tr("Claude · /job shell task · Approve one background command. May call model again.","Claude · /job shell 任务 · 审批一条后台命令。可能再次调用模型。").into()),
                "/watch" => {
                    return Some(
                        tr(
                            "Claude · /watch hooks task · Show event names this turn",
                            "Claude · /watch hooks 任务 · 显示本轮事件名称",
                        )
                        .into(),
                    );
                }
                "/mcp-read"=>return Some(tr("Claude · /mcp-read name · Read registered UI resource as text","Claude · /mcp-read 名称 · 读取登记的 UI 资源文本").into()),
                "/mcp-reconnect"=>return Some(tr("Claude · /mcp-reconnect name · Restart the service for this process","Claude · /mcp-reconnect 名称 · 本进程重新连接服务").into()),
                "/mcp-call"=>return Some(tr("Claude · /mcp-call name {} · Review JSON and call directly without a model","Claude · /mcp-call 名称 {} · 审核 JSON，直接调用，不经过模型").into()),
                "/mcp-tool" => {
                    if let Some(yiwocode_protocol::native::listing::Listing::Mcp { tools }) =
                        &info.listing
                    {
                        let list = tools
                            .iter()
                            .map(|t| t.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        return Some(format!("Claude · {list} · {task}"));
                    }
                    return Some(tr("Choose /mcp to inspect tools", "用 /mcp 查看工具").into());
                }
                "/cron"=>return Some(tr("Within 8 min UTC · minute hour * * * · recurring=false, durable=false · No prior history or native save · Interrupt to cancel","8 分钟内 UTC 提醒 · 分 时 * * * · recurring=false、durable=false · 不读取或保存原生历史 · 中断可取消").into()),
                "/wake"=>return Some(tr("One reminder · Ask for 60–480 seconds and a message · Timing is approximate · Interrupt to cancel","单次提醒 · 写明 60 至 480 秒的延迟和内容 · 时间有偏差 · 中断可取消").into()),
                "/report"=>return Some(tr("Review task · Only Read and ReportFindings · Approve each request separately", "审查任务 · 仅限 Read 和 ReportFindings · 逐次审批").into()),
                "/tools" => {
                    let bash = if self.coding.capabilities.has("tools.shell") {
                        ",Bash / Workflow"
                    } else {
                        ""
                    };
                    return Some(format!(
                        "Claude · none / WebSearch / ScheduleWakeup (60–480s) / Read,NotebookEdit / EnterPlanMode,ExitPlanMode / Glob,Grep,ListAgents,ReportFindings,TaskCreate,TaskGet,TaskList,TaskUpdate,ToolSearch (+ Task*),Read,Edit,Write,AskUserQuestion{bash} · {task}"
                    ));
                }
                "/autocompact" => {
                    return Some(format!(
                        "Claude · 100000–{} tokens · {task}",
                        info.context
                            .as_ref()
                            .map_or(1000000, |c| c.limit.min(1000000))
                    ));
                }
                _ => (),
            }
        }
        if super::grok(self.snapshot())
            && self.draft.trim_start().starts_with("/tools ")
            && self.editor_active()
        {
            if !self
                .coding
                .capabilities
                .report
                .as_ref()
                .is_some_and(|r| r.grok_directory)
            {
                return Some(tr("Cannot isolate list_dir. /tools grep task · todo_write, ask_user_question (no reply), web_fetch (external, public only)","无法单独启用 list_dir。/tools grep 任务 · todo_write、ask_user_question（无法回答）、web_fetch（外部，仅公开信息）").into());
            }
            return Some(tr("/tools name task · list_dir, grep, todo_write, ask_user_question (no reply) or web_fetch (external, public data only)","/tools 名称 任务 · list_dir、grep、todo_write、ask_user_question（无法交互回答）或 web_fetch（外部请求，仅限公开信息）").into());
        }
        if super::grok(self.snapshot())
            && self.draft.trim_start().starts_with("/append ")
            && self.editor_active()
        {
            return Some(
                tr(
                    "/append outline task · Numbered outline without tools",
                    "/append outline 任务 · 生成编号提纲，禁用工具",
                )
                .into(),
            );
        }
        if (super::agy(self.snapshot()) || super::grok(self.snapshot()))
            && self.draft.trim_start().starts_with("/mode ")
            && self.editor_active()
        {
            if super::grok(self.snapshot()) {
                return Some(tr("/mode plan task · Grok keeps planning on resume and forks. Use a new session for edits.","/mode plan 任务 · Grok 在续聊和分支中保留规划模式。编辑请新建会话。").into());
            }
            return Some(
                tr(
                    "/mode plan task · AGY planning for this turn. Host rules apply.",
                    "/mode plan 任务 · 仅本轮使用 AGY 规划模式。仍遵循主机规则。",
                )
                .into(),
            );
        }
        if (super::claude(self.snapshot())
            || (super::agy(self.snapshot()) || super::grok(self.snapshot())))
            && self.draft.trim_start().starts_with("/json ")
            && self.editor_active()
        {
            return Some(
                tr(
                    "/json count:integer,ok:boolean task · string integer number boolean",
                    "/json count:integer,ok:boolean 任务 · string integer number boolean",
                )
                .into(),
            );
        }
        if !self.slash_open() {
            if self.editor_active()
                && super::claude(self.snapshot())
                && self.coding.capabilities.pending.is_none()
                && self
                    .coding
                    .capabilities
                    .report
                    .as_ref()
                    .is_some_and(|r| r.ready)
                && let Some((name, _)) = self.draft.trim_start().split_once(char::is_whitespace)
                && let Some(command) = name.strip_prefix('/')
                && !self.offered_commands().contains(&command)
                && matches!(slash::resolve(&self.draft, &[], None), Route::Unknown)
            {
                return Some(
                    tr(
                        "Unavailable here. Type / to choose an available command.",
                        "本会话不可用。输入 / 选择可用命令。",
                    )
                    .into(),
                );
            }
            return None;
        }
        let items = self.slash_items();
        let cursor = self.coding.capabilities.cursor;
        let choices = items
            .iter()
            .enumerate()
            .skip(cursor.unwrap_or_default())
            .take(3)
            .map(|(i, n)| {
                if super::codex(self.snapshot())
                    && let Some(route) = shortcuts::codex_commands()
                        .iter()
                        .find(|e| e.name == *n && self.coding.capabilities.has(e.feature))
                {
                    let label = tr(route.hint.en, route.hint.zh);
                    return format!(
                        "{}/{n} Codex · {label}",
                        if cursor == Some(i) { ">" } else { "" }
                    );
                }
                let description = match *n {
                    "template" if super::rpi(self.snapshot()) => {
                        tr("RPi · host prompt", "RPi · 主机提示模板")
                    }
                    "skill" if super::rpi(self.snapshot()) => {
                        tr("RPi · host skill", "RPi · 主机技能")
                    }
                    "template" => tr("Pi · host prompt", "Pi · 主机提示模板"),
                    "skill" if pi(self.snapshot()) => tr("Pi · host skill", "Pi · 主机技能"),
                    "status" => tr("YiwoCode · capabilities", "YiwoCode · 能力"),
                    "plugins" => tr(
                        "Claude · refresh and check enrolled manifests",
                        "Claude · 刷新并检查获准的清单",
                    ),
                    "skills" | "styles" => tr("Claude · restricted refresh", "Claude · 受限刷新"),
                    "mcp" if super::rpi(self.snapshot()) => tr(
                        "RPi · MCP setup and observed tools",
                        "RPi · MCP 配置与已观察工具",
                    ),
                    "mcp" if self.coding.capabilities.observed_tools() => {
                        tr("Observed tools", "已观察工具")
                    }
                    "mcp" => tr(
                        "Claude · connect configured service",
                        "Claude · 连接已配置服务",
                    ),
                    "cli" => tr(
                        "Offline CLI check · Temporary MCP and plugin operations",
                        "离线 CLI 检查 · 临时 MCP 和插件操作",
                    ),
                    "builtins" => tr(
                        "Claude · Offline tools, skills and startup lists",
                        "Claude · 离线工具、技能和启动清单",
                    ),
                    "sdk" => tr(
                        "Offline SDK check · Disposable settings and tools",
                        "离线 SDK 检查 · 仅用临时设置和工具",
                    ),
                    "host" => tr(
                        "Claude · host status, setup and CLI help",
                        "Claude · 主机状态、设置与 CLI 帮助",
                    ),
                    "model" if super::rpi(self.snapshot()) => {
                        tr("RPi · model this turn", "RPi · 本轮模型")
                    }
                    "model" if pi(self.snapshot()) => tr("Pi · model this turn", "Pi · 本轮模型"),
                    "commands" | "version" | "history" | "cost" | "models" | "usage" | "model"
                    | "context" | "config" | "agents" | "permissions" | "hooks" => {
                        tr("Claude · inspect", "Claude · 查看")
                    }
                    "records" => tr(
                        "Verify native records in memory · No saved copy",
                        "在内存中核对原生记录，不保存副本",
                    ),
                    "native-archive" => tr(
                        "Archive native history until the next message",
                        "归档原生历史，发消息后自动取消",
                    ),
                    "native-unarchive" => tr("Unarchive native history", "取消原生历史归档"),
                    "native-title" => {
                        tr("Rename native history via SDK", "通过 SDK 更改原生历史标题")
                    }
                    "native-tag" => tr("Tag native history", "添加原生历史标签"),
                    "native-untag" => tr("Remove native history tag", "清除原生历史标签"),
                    "code-review" => tr(
                        "Claude · Review inline text via a separate agent",
                        "Claude · 由独立代理审阅单行文本",
                    ),
                    "rename" if super::rpi(self.snapshot()) => {
                        tr("RPi · session title", "RPi · 会话名称")
                    }
                    "bash" if super::rpi(self.snapshot()) => {
                        tr("RPi · review host command", "RPi · 核对主机命令")
                    }
                    "compact" if super::rpi(self.snapshot()) => {
                        tr("RPi · compact history", "RPi · 压缩历史")
                    }
                    "rename" if pi(self.snapshot()) => {
                        tr("Pi · native history title", "Pi · 原生历史名称")
                    }
                    "rename" => tr("Claude · session title", "Claude · 会话名称"),
                    "color" => tr("Claude · session color", "Claude · 会话颜色"),
                    "recap" => tr("Claude · recap · calls model", "Claude · 摘要 · 调用模型"),
                    "list-agents" => tr("Claude · peer status", "Claude · 代理状态"),
                    "goal" => tr(
                        "Claude · status, clear or run",
                        "Claude · 查看、清除或运行目标",
                    ),
                    "cron" => tr(
                        "One UTC reminder · Isolated turn",
                        "单次 UTC 提醒 · 独立轮次",
                    ),
                    "wake" => tr(
                        "Claude · one reminder in this turn · 60–480s",
                        "Claude · 本轮单次提醒 · 60 至 480 秒",
                    ),
                    "report" => tr(
                        "Claude · review code · Read and ReportFindings",
                        "Claude · 代码审查 · Read 和 ReportFindings",
                    ),
                    "tools" if super::grok(self.snapshot()) => {
                        tr("Grok · one tool and task", "Grok · 单个工具和任务")
                    }
                    "append" if super::grok(self.snapshot()) => {
                        tr("Grok · outline and task", "Grok · 提纲和任务")
                    }
                    "mode" if super::grok(self.snapshot()) => {
                        tr("Plan in this session", "在此会话中规划")
                    }
                    "mode" if !super::claude(self.snapshot()) => {
                        tr("Plan this turn", "规划本轮任务")
                    }
                    "json" if !super::claude(self.snapshot()) => {
                        tr("JSON fields and task", "JSON 字段和任务")
                    }
                    "agent" | "style" | "autocompact" | "tools" | "mcp-read" | "mcp-reconnect"
                    | "mcp-call" | "mcp-tool" | "watch" | "job" | "read-state" | "root"
                    | "init" | "skill" | "suggest" | "deny-tools" | "checkpoint" | "rewind"
                    | "budget" | "bare" | "dynamic" | "system" | "append" | "prompts"
                    | "delegate" | "receipt" | "language" | "use-model" | "mode" | "thinking" => {
                        tr("Claude · option and task", "Claude · 选项和任务")
                    }
                    "fetch" => tr(
                        "Claude · Read a registered public page",
                        "Claude · 读取主机登记的公开网页",
                    ),
                    "monitor" => tr(
                        "Claude · Monitor one command · shell task",
                        "Claude · 监控一条命令 · shell 任务",
                    ),
                    "json" => tr("Claude · fields and task", "Claude · 字段和任务"),
                    "clear" => tr("Claude · empty private context", "Claude · 空白私有会话"),
                    "export" if super::rpi(self.snapshot()) => tr(
                        "RPi · save branch text · html or jsonl",
                        "RPi · 保存分支文本 · html 或 jsonl",
                    ),
                    "clone" if super::rpi(self.snapshot()) => {
                        tr("RPi · copy private history", "RPi · 复制私有历史")
                    }
                    "fork" if super::rpi(self.snapshot()) => {
                        tr("RPi · branch before message", "RPi · 在消息前分叉")
                    }
                    "tree" if super::rpi(self.snapshot()) => {
                        tr("RPi · session tree", "RPi · 会话树")
                    }
                    "clone" => tr("Pi · copy private history", "Pi · 复制私有历史"),
                    "fork" if pi(self.snapshot()) => {
                        tr("Pi · branch at an answer", "Pi · 从回复处分叉")
                    }
                    "fork" if super::codex(self.snapshot()) => {
                        tr("Codex · private branch", "Codex · 私有分支")
                    }
                    "fork" if super::grok(self.snapshot()) => {
                        tr("Grok · private branch", "Grok · 私有分支")
                    }
                    "fork" => tr("Claude · private branch", "Claude · 私有分支"),
                    "effort" if super::rpi(self.snapshot()) => {
                        tr("RPi · this turn", "RPi · 仅本轮")
                    }
                    "effort" if pi(self.snapshot()) => tr("Pi · this turn", "Pi · 仅本轮"),
                    "effort" => tr("Claude · this turn", "Claude · 仅本轮"),
                    "subagent" if super::codex(self.snapshot()) => {
                        tr("Codex · isolated task", "Codex · 独立任务")
                    }
                    "subagent" => tr("Pi · task", "Pi · 任务"),
                    "extension" => tr(
                        "Host commands · list or /name args",
                        "主机扩展命令 · list 或 /名称 参数",
                    ),
                    "bug-summary" => tr(
                        "Pi · private bug summary · current model",
                        "Pi · 私有故障摘要 · 当前模型",
                    ),
                    "bash" => tr("Pi · review workspace shell command", "Pi · 核对工作区命令"),
                    "export" => tr(
                        "Pi · save branch text · html or jsonl",
                        "Pi · 保存分支文本 · html 或 jsonl",
                    ),
                    "tree" => tr(
                        "Pi · session tree and current entry",
                        "Pi · 会话树与当前位置",
                    ),
                    "compact" if super::grok(self.snapshot()) => {
                        tr("Grok · compact history", "Grok · 压缩历史")
                    }
                    "compact" if pi(self.snapshot()) => {
                        tr("Pi · compress context", "Pi · 压缩上下文")
                    }
                    "compact" if super::claude(self.snapshot()) => {
                        tr("Claude · compress context", "Claude · 压缩上下文")
                    }
                    _ => tr("Codex · compress context", "Codex · 压缩上下文"),
                };
                format!(
                    "{}/{n} {description}",
                    if cursor == Some(i) { ">" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join("  ");
        let hint = if self.coding.capabilities.pending.is_some() {
            tr("Checking…", "检查中…")
        } else if items.is_empty()
            && let Some(info) = self.coding.capabilities.claude()
            && (matches!(self.draft.trim(), "/history" | "/records")
                || (!info.resumed && self.draft.split_whitespace().next() == Some("/cron")))
        {
            if info.resumed {
                tr(
                    "Ask the host operator to check the Claude history SDK.",
                    "请主机管理员核对 Claude 历史 SDK。",
                )
            } else {
                tr(
                    "Finish your first message, then try again.",
                    "首条消息完成后重试。",
                )
            }
        } else if items.is_empty() {
            tr("Unavailable · /status", "不可用 · /status")
        } else {
            tr("↑↓ · Tab · Esc", "↑↓ · Tab · Esc")
        };
        if items.len() > 3 {
            Some(format!(
                "{}/{}  {choices}  {hint}",
                cursor.unwrap_or_default() + 1,
                items.len()
            ))
        } else {
            Some(format!("{choices}  {hint}"))
        }
    }

    pub(super) fn slash_key(&mut self, event: &Event) -> Option<Command> {
        if self.coding.capabilities.details {
            let claude = super::claude(self.snapshot());
            self.coding.capabilities.detail_key(event, claude);
            return Some(Command::Stay);
        }
        if self.coding.capabilities.refusal
            && (matches!(event, Event::Paste(_))
                || matches!(event,Event::Key(k) if matches!(k.code,Key::Char(_)|Key::Backspace|Key::Delete) && k.kind!=KeyEventKind::Release))
        {
            self.coding.capabilities.refusal = false;
            self.notice.clear();
        }
        if !self.coding.at_editor() {
            return None;
        }
        let Event::Key(k) = event else {
            self.coding.capabilities.closed = false;
            self.coding.capabilities.cursor = None;
            return None;
        };
        if k.kind != KeyEventKind::Press || !k.modifiers.is_empty() {
            return None;
        }
        if k.code == Key::Tab
            && let Some(r) = self.resource_completion()
        {
            let suffix = &self.draft[self.caret()..];
            let next = format!(
                "{}{}",
                r.command(),
                if suffix.is_empty() { " " } else { suffix }
            );
            if next.len() <= 8192 {
                self.draft = next;
                self.position.caret = None;
            } else {
                self.notice = tr("Draft limit reached", "已达草稿长度上限").into();
            }
            return Some(Command::Stay);
        }
        if self.slash_open() {
            let items = self.slash_items();
            let menu = &mut self.coding.capabilities;
            match k.code {
                Key::Esc => {
                    menu.closed = true;
                    menu.cursor = None;
                    return Some(Command::Stay);
                }
                Key::Down | Key::Up if !items.is_empty() => {
                    let down = k.code == Key::Down;
                    menu.cursor = Some(
                        menu.cursor
                            .map_or(if down { 0 } else { items.len() - 1 }, |i| {
                                (i + if down { 1 } else { items.len() - 1 }) % items.len()
                            }),
                    );
                    return Some(Command::Stay);
                }
                Key::Tab | Key::Enter if k.code == Key::Tab || menu.cursor.is_some() => {
                    let Some(&name) = items.get(menu.cursor.unwrap_or_default()) else {
                        return Some(Command::Stay);
                    };
                    if k.code == Key::Enter
                        && (name == "tree"
                            || (menu.claude().is_some()
                                && shortcuts::inspections().iter().any(|i| i.name == name)))
                        && !self.draft.trim().contains(char::is_whitespace)
                    {
                        menu.inspect(name);
                        return Some(Command::Stay);
                    }
                    if k.code == Key::Enter
                        && name == "mcp"
                        && menu.observed_tools()
                        && !self.draft.trim().contains(char::is_whitespace)
                    {
                        menu.observed_mcp();
                        return Some(Command::Stay);
                    }
                    if k.code == Key::Enter && name == "status" {
                        menu.open();
                        return Some(Command::Stay);
                    }
                    if k.code == Key::Enter
                        && matches!(name, "clone" | "fork" | "clear")
                        && !self.draft.trim().contains(char::is_whitespace)
                    {
                        menu.cursor = None;
                        return Some(Command::PreviewFork(super::Branch {
                            clear: name == "clear",
                            position: if name == "fork" {
                                menu.branch_points().first().copied()
                            } else {
                                None
                            },
                            consume_draft: true,
                        }));
                    }
                    if k.code == Key::Enter
                        && ((name == "effort" && self.draft.trim() == "/effort")
                            || (name == "model"
                                && self.draft.trim() == "/model"
                                && !menu.cycle().is_empty()))
                    {
                        menu.cursor = None;
                        return Some(Command::Open('h'));
                    }
                    if k.code == Key::Enter && name == "compact" && self.draft.trim() == "/compact"
                    {
                        menu.cursor = None;
                        return Some(Command::Compact);
                    }
                    let space = |c: char| c.is_whitespace() || c == '\u{feff}';
                    let token = self.draft.trim_start_matches(space);
                    let suffix = &token[token.find(space).unwrap_or(token.len())..];
                    let prefix = if name == "subagent" {
                        ""
                    } else {
                        &self.draft[..self.draft.len() - token.len()]
                    };
                    let separator = if matches!(
                        name,
                        "subagent"
                            | "json"
                            | "agent"
                            | "style"
                            | "autocompact"
                            | "wake"
                            | "cron"
                            | "report"
                            | "tools"
                            | "mcp-read"
                            | "mcp-reconnect"
                            | "mcp-call"
                            | "mcp-tool"
                            | "watch"
                            | "fetch"
                            | "monitor"
                            | "job"
                            | "read-state"
                            | "root"
                            | "init"
                            | "skill"
                            | "template"
                            | "suggest"
                            | "deny-tools"
                            | "checkpoint"
                            | "rewind"
                            | "budget"
                            | "bare"
                            | "dynamic"
                            | "system"
                            | "append"
                            | "prompts"
                            | "delegate"
                            | "receipt"
                            | "language"
                            | "use-model"
                            | "mode"
                            | "thinking"
                            | "native-title"
                            | "native-tag"
                            | "code-review"
                            | "extension"
                            | "bug-summary"
                            | "bash"
                            | "export"
                            | "rename"
                            | "color"
                            | "goal"
                    ) && !suffix.starts_with(' ')
                    {
                        " "
                    } else {
                        ""
                    };
                    let replacement = format!("{prefix}/{name}{separator}{suffix}");
                    if replacement.len() <= 8192 {
                        self.draft = replacement;
                        self.position.caret = None;
                    }
                    menu.cursor = None;
                    return Some(Command::Stay);
                }
                _ => (),
            }
        }
        self.coding.capabilities.closed = false;
        self.coding.capabilities.cursor = None;
        None
    }

    pub(super) fn grok_draft_only(&self) -> Option<&'static str> {
        let state = self.snapshot();
        let menu = &self.coding.capabilities;
        if !super::grok(state)
            || state.active_turn.is_some()
            || state.through_seq == 0
            || menu.has("turn.start")
        {
            return None;
        }
        Some(if menu.report.as_ref().is_some_and(|r| r.ready) {
            tr(
                "Draft kept. Start a new session for new work.",
                "草稿已保留。新任务请新建会话。",
            )
        } else if menu.pending.is_some() || menu.scoped.is_none() {
            tr("Draft kept. Checking Grok…", "草稿已保留。正在检测 Grok…")
        } else {
            tr(
                "Draft kept. Recheck /status.",
                "草稿已保留。请用 /status 复查。",
            )
        })
    }
    pub(super) async fn create_fork(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut super::Prompts,
        branch: super::Branch,
    ) -> Result<(), Error> {
        let clear = branch.clear;
        prompts.check().await?;
        let state = self.snapshot();
        let menu = &self.coding.capabilities;
        let copy = menu.has_tree() && branch.position.is_none();
        if !menu.branch_available(branch)
            || !(if copy {
                self.can_copy_history()
            } else {
                self.can_branch(clear)
            })
        {
            return Err(Error::Conflict);
        }
        let source = wire.session_summary(token, self.id()).await?;
        let binding = &state.binding;
        let selected = crate::sessions::Selection {
            fork: Some(crate::sessions::Source {
                snapshot: state,
                clear,
                position: branch.position,
            }),
            model: binding.model.as_ref().ok_or(Error::Protocol)?.as_str(),
            revision: binding.profile_revision,
            effort: Some(binding.effort.as_ref().ok_or(Error::Protocol)?.as_str()),
        };
        let title = format!(
            "{} · {:.8} · {}",
            if copy {
                tr("Copy", "副本")
            } else if clear {
                tr("Fresh session", "新会话")
            } else {
                tr("Branch", "分支")
            },
            self.id(),
            if super::rpi(state)
                && let Some(pos) = branch.position
            {
                ui_format!("Before #{pos}", "节点 #{pos} 之前")
            } else if !pi(state) && !super::rpi(state) {
                state.revision.to_string()
            } else if let Some(pos) = branch.position {
                ui_format!("Through #{pos}", "截至 #{pos}")
            } else {
                tr("Full history", "全部历史").to_owned()
            }
        );
        let key = super::command_id()?;
        let result = wire
            .create(
                token,
                &source.workspace_id,
                binding.profile_id.as_str(),
                Some(selected),
                Some(&title),
                &key,
            )
            .await;
        match result {
            Ok(item) => {
                self.coding.branch = Some(item["id"].as_str().ok_or(Error::Protocol)?.to_owned());
                if branch.consume_draft {
                    self.draft.clear();
                    self.position.caret = None;
                }
            }
            Err(e @ (Error::Denied | Error::Missing | Error::Status(403 | 404))) => return Err(e),
            Err(_) if clear => {
                self.coding.capabilities.invalidate();
                self.notice=tr("Reset unconfirmed. Check Sessions and /status before trying again. The original session remains available.","无法确认清空结果。重试前请检查会话列表和 /status。原会话仍可使用。").into();
            }
            Err(Error::Conflict | Error::Status(400 | 422)) => {
                self.coding.capabilities.invalidate();
                self.notice = tr(
                    "Branch refused. Check access and /status, then choose again. Nothing sent.",
                    "分叉被拒绝。请核对权限和 /status 后重新选择。未发送。",
                )
                .into();
            }
            Err(_) => {
                self.notice = tr(
                    "Branch unconfirmed. Check Sessions before retrying. Nothing sent.",
                    "分叉结果未知。请重试前核对会话列表。未发送。",
                )
                .into()
            }
        }
        Ok(())
    }
    pub(super) fn turn_settings_command(&self) -> bool {
        match self.draft.trim() {
            "/effort" => self.slash_items().contains(&"effort"),
            "/model" => {
                !self.coding.capabilities.cycle().is_empty()
                    && self.slash_items().contains(&"model")
            }
            _ => false,
        }
    }

    pub(super) fn slash_submit(&mut self, action: Command) -> Command {
        if !matches!(action, Command::Send) {
            return action;
        }
        if self.grok_draft_only().is_some() && self.draft.trim() != "/status" {
            return Command::Stay;
        }
        if let Some(name) = self.draft.trim().strip_prefix('/')
            && (name == "tree"
                || (self.coding.capabilities.claude().is_some()
                    && shortcuts::inspections().iter().any(|i| i.name == name)))
            && self.slash_items().contains(&name)
        {
            let menu = &mut self.coding.capabilities;
            menu.inspect(name);
            return Command::Stay;
        }
        if self.draft.trim() == "/clone" && self.slash_items().contains(&"clone") {
            return Command::PreviewFork(super::Branch {
                clear: false,
                position: None,
                consume_draft: true,
            });
        }
        if self.draft.trim() == "/fork" && self.slash_items().contains(&"fork") {
            return Command::PreviewFork(super::Branch {
                clear: false,
                position: self.coding.capabilities.branch_points().first().copied(),
                consume_draft: true,
            });
        }
        if self.draft.trim() == "/clear" && self.slash_items().contains(&"clear") {
            return Command::PreviewFork(super::Branch {
                clear: true,
                position: None,
                consume_draft: true,
            });
        }
        if self.turn_settings_command() {
            return Command::Open('h');
        }
        if let Some(op @ ("/bash" | "/bug-summary" | "/extension")) =
            self.draft.split_whitespace().next()
        {
            let flags = self.menu_flags();
            if (if op == "/extension" {
                flags.pi_extension
            } else if op == "/bash" {
                flags.pi_shell
            } else {
                flags.pi_report
            }) && !self.position.context.active()
                && self.coding.capabilities.choice(&self.draft).is_some()
            {
                return action;
            }
            return Command::Stay;
        }
        if self.draft.split_whitespace().next() == Some("/export")
            && self.coding.capabilities.has("session.export")
        {
            return self.export_format().map_or(Command::Stay, Command::Export);
        }
        let menu = &mut self.coding.capabilities;
        let draft = self.draft.trim();
        if draft == "/mcp" && menu.observed_tools() {
            menu.observed_mcp();
            return Command::Stay;
        }
        if draft == "/status" {
            menu.open();
            return Command::Stay;
        }
        if let Some(report) = &menu.report
            && !report.ready
        {
            menu.refusal = true;
            self.notice = format!("{} · /status", report.message);
            return Command::Stay;
        }
        if menu.codex_syntax(self.replay.snapshot())
            && let Some(name) = draft.strip_prefix('/').and_then(|s| s.split(' ').next())
            && shortcuts::codex_commands().iter().any(|e| e.name == name)
        {
            if self.position.delivery.is_none()
                && self.position.uncertain.is_none()
                && self.replay.snapshot().active_turn.is_none()
                && !self.position.context.active()
                && let Some((choice, _)) = super::codex_choice(&self.draft)
                && menu.has(choice.feature())
            {
                return action;
            }
            menu.refusal = true;
            self.notice = tr(
                "Check syntax and /status. Use an idle thread without files or overrides.",
                "请核对语法与 /status，在空闲线程中移除附件和本轮设置。",
            )
            .into();
            return Command::Stay;
        }
        if menu.resource(&self.draft).is_some() {
            if self.position.context.active()
                || self.position.delivery.is_some()
                || self.replay.snapshot().active_turn.is_some()
            {
                self.notice = tr(
                    "Use an idle turn without files or overrides.",
                    "请在空闲轮次中移除文件和本轮设置。",
                )
                .into();
                return Command::Stay;
            }
            return action;
        }
        if menu.has("session.tree.navigate") && draft.starts_with("/tree ") {
            if menu.navigation(&self.draft).is_some()
                && self.position.delivery.is_none()
                && !self.position.context.active()
                && self.replay.snapshot().active_turn.is_none()
            {
                return action;
            }
            menu.refusal = true;
            self.notice = if menu.empty_summary(&self.draft) {
                tr("Draft kept. Nothing sent.", "已保留草稿，未发送。")
            } else {
                tr(
                    "Choose another answer in /tree without files or overrides.",
                    "请从 /tree 选择其他回复并移除文件和本轮设置。",
                )
            }
            .into();
            return Command::Stay;
        }
        if draft == "/compact" && menu.has("session.compact.start") {
            menu.refusal = true;
            self.notice = tr(
                "Choose /compact with ↓ Enter or Tab actions. Nothing sent.",
                "请按 ↓ Enter 选择 /compact 或用 Tab 操作。未发送。",
            )
            .into();
            return Command::Stay;
        }
        if let Some(name) = action_name(&self.draft)
            && name.strip_prefix('/').and_then(shortcuts::action).is_some()
            && self.position.delivery.is_none()
            && self.replay.snapshot().active_turn.is_none()
        {
            if super::grok(self.replay.snapshot())
                && menu
                    .choice(&self.draft)
                    .is_some_and(|(choice, _)| choice.grok_tool() == Some("list_dir"))
                && !menu.report.as_ref().is_some_and(|r| r.grok_directory)
            {
                menu.refusal = true;
                self.notice = tr(
                    "Cannot isolate list_dir here. Edit the task. Nothing sent.",
                    "此处无法单独启用 list_dir。请修改任务。未发送。",
                )
                .into();
                return Command::Stay;
            }
            if !self.position.context.active()
                && let Some((choice, _)) = menu.choice(&self.draft)
                && menu.has(choice.feature())
                && (!choice.requires_shell() || menu.has("tools.shell"))
                && menu.claude().is_none_or(|info| choice.available(info))
            {
                return action;
            }
            menu.refusal = true;
            self.notice = if name == "/rename" && pi(self.replay.snapshot()) && !menu.has("session.name.set") {
                tr("Check /tree after the first Pi reply. Nothing sent.", "请在 Pi 首次回复后核对 /tree。未发送。")
            } else if matches!(name,"/rename"|"/native-title") && menu.choice(&self.draft).is_none() {
                tr(
                    "Start with a letter/digit. 1–80 letters, digits, spaces, _ or -. Trim ends.",
                    "标题限 1–80 个中英文字、数字、空格、_ 或 -。首字符用文字或数字，末尾不能有空格。",
                )
            } else if name == "/native-title" && !self.position.context.active() {
                tr(
                    "Check /history for SDK title access. Nothing sent.",
                    "请用 /history 检查 SDK 标题写入权限。未发送。",
                )
            } else {
                tr(
                    "Check option and task. Remove project inputs and turn settings. Nothing sent.",
                    "请核对选项和任务，移除项目输入和本轮设置。未发送。",
                )
            }.into();
            return Command::Stay;
        }
        if self.draft.starts_with("/subagent ")
            && menu.has("agent.delegate")
            && self.position.delivery.is_none()
        {
            if !slash::delegation(&self.draft) {
                menu.refusal = true;
                self.notice = tr(
                    "Enter a task after /subagent.",
                    "请在 /subagent 后输入任务。",
                )
                .into();
                return Command::Stay;
            }
            return action;
        }
        match slash::resolve(&self.draft, &[], None) {
            Route::Text(_)
                if !(draft.starts_with('!')
                    && (super::grok(self.replay.snapshot())
                        || super::acp(self.replay.snapshot()))) =>
            {
                return action;
            }
            Route::Literal(_) if menu.report.as_ref().is_some_and(|v| v.literal) => return action,
            _ => (),
        }
        menu.refusal = true;
        self.notice = if menu.pending.is_some() {
            tr(
                "Checking capabilities. Draft kept.",
                "检查能力中，草稿已保留。",
            )
        } else {
            tr(
                "Command unavailable. Check /status or edit the draft. Nothing sent.",
                "该命令不可用。请用 /status 核对或修改草稿。未发送。",
            )
        }
        .into();
        Command::Stay
    }
}

fn review_unavailable(resumed: Option<bool>, idle: bool) -> &'static str {
    if idle && resumed == Some(false) {
        tr(
            "New session · Send a Claude message first, then check /status.",
            "新会话 · 先发送 Claude 消息，收到回复后用 /status 检查。",
        )
    } else {
        tr(
            "Review unavailable. When idle, recheck /status for this session.",
            "审阅不可用。空闲时用 /status 复查本会话。",
        )
    }
}

#[test]
fn claude_review_hint_only_suggests_a_message_when_fresh_and_idle() {
    for resumed in [None, Some(true), Some(false)] {
        for idle in [false, true] {
            let hint = review_unavailable(resumed, idle);
            assert!(hint.contains("/status"));
            assert_eq!(
                hint.contains("Claude message"),
                resumed == Some(false) && idle
            );
        }
    }
}

fn skill_hint(arg: &str, skills: &[String]) -> String {
    match arg.split_whitespace().next() {
        Some("debug") => tr(
            "Keep debug logs on host. This skill can send them to the model. Choose another skill.",
            "调试日志留在主机。此技能可能将日志发给模型，请选择其他技能。",
        ),
        Some("code-review") => tr(
            "This skill starts a separate review agent. Use /code-review text after a Claude reply if listed, or choose another skill.",
            "此技能会另起审阅代理。收到 Claude 回复后，若列表提供 /code-review text 可用它审阅，或换一个技能。",
        ),
        Some(name @ ("doctor" | "update-config" | "run" | "loop"))
            if !skills.iter().any(|s| s == name) => tr(
                "Unavailable in this session. Recheck /status or choose another listed skill.",
                "本会话不可用。请用 /status 复查或另选已列出的技能。",
            ),
        Some("update-config") => tr(
            "Settings advice only · Large schema in model input · No writes",
            "仅提供设置建议 · 模型输入包括大型设置定义 · 不写文件",
        ),
        Some("doctor") => tr(
            "Troubleshooting advice only · No tools or host changes",
            "仅提供排查建议 · 不用工具，不改主机设置",
        ),
        Some("loop") => tr(
            "Text only · No repeat or timer · Use /cron for a reminder",
            "仅文本 · 不重复，不设定时器 · 如需提醒请用 /cron",
        ),
        Some("run") => tr(
            "Text only · No shell command or tool runs",
            "仅文本 · 不执行命令或工具",
        ),
        _ => return format!("Claude · {} · {}", skills.join(", "), tr("task · no tools", "任务 · 无工具")),
    }.into()
}

#[test]
fn text_skill_hint_depends_on_the_live_catalog() {
    for name in ["update-config", "doctor", "loop", "run"] {
        let draft = format!("{name} task");
        assert!(skill_hint(&draft, &[]).contains("/status"));
        assert!(skill_hint(&draft, &["dataviz".into()]).contains("/status"));
        assert!(!skill_hint(&draft, &[name.into()]).contains("/status"));
    }
    for name in ["debug", "code-review"] {
        assert!(!skill_hint(name, &[]).contains("/status"));
    }
}

fn action_name(text: &str) -> Option<&str> {
    match text.trim() {
        name @ ("/native-title" | "/recap" | "/list-agents" | "/native-archive"
        | "/native-unarchive" | "/native-untag") => Some(name),
        _ => text.trim_start().split_once(' ').map(|(name, _)| name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;
    use serde_json::json;
    fn key(code: Key) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }
    #[test]
    fn claude_no_argument_actions_submit_without_a_separator() {
        let menu = Menu::default();
        for text in [
            "/recap",
            "/list-agents",
            "/native-archive",
            "/native-unarchive",
            "/native-untag",
        ] {
            assert_eq!(action_name(text), Some(text));
            assert_eq!(action_name(&format!(" {text} ")), Some(text));
            assert!(menu.choice(text).is_some());
            assert!(menu.choice(&format!("{text} extra")).is_none());
        }
    }

    #[test]
    fn opening_status_rechecks_a_failed_background_lookup_once() {
        let scope = (
            "session".to_owned(),
            7,
            "waiting_input".to_owned(),
            Some("first".to_owned()),
        );
        let mut menu = Menu {
            scoped: Some(scope.clone()),
            ..Menu::default()
        };
        menu.open();
        assert!(menu.scoped.is_none());
        menu.scoped = Some(scope.clone());
        menu.enable("extension.ui.select");
        menu.open();
        assert_eq!(menu.scoped, Some(scope.clone()));
        assert!(menu.has("extension.ui.select"));
        menu.report.as_mut().unwrap().agent = Some("reader".into());
        menu.open();
        assert!(menu.scoped.is_none());
        assert!(menu.report.is_none());
        menu.scoped = Some(scope);
        menu.enable("extension.ui.select");
        menu.report.as_mut().unwrap().connection_bound = true;
        menu.open();
        assert!(menu.scoped.is_none());
        assert!(menu.report.is_none());
    }

    #[test]
    fn partial_transport_keeps_observations_and_model_choices() {
        let mut room = super::super::tests::room(1, "");
        let menu = &mut room.coding.capabilities;
        menu.enable("reasoning");
        let report = menu.report.as_mut().unwrap();
        report.composer = Some(
            serde_json::from_str(r#"{"project":true,"device":false,"catalogModels":true}"#)
                .unwrap(),
        );
        report.observed.push("mcp__fixture__list".into());
        assert_eq!(menu.inputs(), Some((true, false)));
        assert!(room.offered_commands().contains(&"mcp"));
        assert!(room.coding.capabilities.tuning(room.snapshot()));
    }

    #[test]
    fn read_only_settings_do_not_request_approval() {
        let room = super::super::tests::room(1, "");
        let mut menu = Menu::default();
        menu.enable("session.stats");
        let report = menu.report.as_mut().unwrap();
        report.details.push("Host · Retry off".into());
        report.observed.push("mcp__atlas__color".into());
        let mut frame = Frame {
            width: 80,
            height: 24,
            rows: vec![],
            title: String::new(),
            keys: String::new(),
        };
        menu.filter = "retry".into();
        menu.render(&mut frame, room.snapshot());
        assert!(frame.rows.iter().any(|row| row == "Host · Retry off"));
        menu.filter = "atlas".into();
        frame.rows.clear();
        menu.render(&mut frame, room.snapshot());
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.ends_with(" · mcp__atlas__color"))
        );
    }

    #[test]
    fn pi_export_action_prepares_a_local_save_without_dispatch() {
        let mut room = super::super::tests::room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
            state["activeTurn"] = json!(null);
        });
        room.coding.capabilities.enable("session.export");
        room.coding
            .capabilities
            .report
            .as_mut()
            .unwrap()
            .entries
            .push(("session.export.html", State::Available));
        room.open_menu();
        assert!(matches!(
            room.edit_coding(key(Key::Char('X')), true),
            Command::Back
        ));
        room.coding.focus = super::super::Focus::Draft;
        assert_eq!(room.draft, "/export ");
        assert!(matches!(room.slash_submit(Command::Send), Command::Stay));
        room.insert_coding("html");
        assert!(matches!(
            room.slash_submit(Command::Send),
            Command::Export(yiwocode_protocol::native::export::Format::Html)
        ));
        room.insert_coding(" extra");
        assert!(matches!(room.slash_submit(Command::Send), Command::Stay));
    }

    #[test]
    fn rpi_turn_choices_identify_the_active_provider() {
        for (command, feature) in [("/model", "model.set"), ("/effort", "reasoning")] {
            let mut room = super::super::tests::room_with(1, "", |state| {
                state["binding"]["profileId"] = json!("rpi");
                state["binding"]["provider"] = json!("rpi");
                state["binding"]["model"] = json!("local/test");
                state["binding"]["effort"] = json!("low");
                state["activeTurn"] = json!(null);
            });
            room.coding.capabilities.enable(feature);
            room.insert_coding(command);
            let hint = room.slash_hint().unwrap();
            assert!(hint.contains("RPi ·"), "{hint}");
        }
    }

    #[test]
    fn pi_resource_completion_claims_tab_before_the_action_palette() {
        let mut room = super::super::tests::room_with(1, "", |state| {
            state["binding"]["profileId"] = json!("pi");
            state["binding"]["provider"] = json!("pi");
            state["binding"]["model"] = json!("local/test");
            state["binding"]["effort"] = json!("low");
            state["activeTurn"] = json!(null);
        });
        room.coding.capabilities.enable("prompt.template");
        room.coding
            .capabilities
            .report
            .as_mut()
            .unwrap()
            .resources
            .push(Resource {
                kind: ResourceKind::Template,
                name: "atlas".into(),
                revision: "a".repeat(64),
            });
        room.insert_coding("蓝  two");
        assert!(room.menu_flags().pi_template);
        room.open_menu();
        assert!(matches!(
            room.edit_coding(key(Key::Char('P')), true),
            Command::Back
        ));
        room.coding.focus = super::super::Focus::Draft;
        assert!(room.completes_on_tab());
        assert!(matches!(
            room.slash_key(&key(Key::Tab)),
            Some(Command::Stay)
        ));
        assert_eq!(room.draft, "/template atlas 蓝  two");
        room.draft.clear();
        room.position.caret = None;
        room.insert_coding("/template a");
        assert!(room.completes_on_tab());
        assert!(matches!(
            room.slash_key(&key(Key::Tab)),
            Some(Command::Stay)
        ));
        assert_eq!(room.draft, "/template atlas ");
        assert!(!room.completes_on_tab());
        room.insert_coding("蓝");
        assert!(matches!(room.slash_submit(Command::Send), Command::Send));
    }

    #[test]
    fn codex_completions_describe_the_enabled_native_route() {
        for entry in shortcuts::codex_commands() {
            let mut room = super::super::tests::room(1, "");
            room.coding.capabilities.enable(entry.feature);
            room.draft = format!("/{}", &entry.name[..1]);
            let hint = room.slash_hint().unwrap();
            assert!(hint.contains(entry.hint.en), "{hint}");
        }
    }

    #[test]
    fn tab_preserves_multiline_arguments_and_paste_does_not_compact() {
        let mut room = super::super::tests::room(1, "");
        room.coding.capabilities.enable("session.compact.start");
        room.draft = " /com\n  日本語".into();
        room.position.caret = Some(5);
        assert!(matches!(
            room.slash_key(&key(Key::Tab)),
            Some(Command::Stay)
        ));
        assert_eq!(room.draft, " /compact\n  日本語");
        assert!(matches!(room.slash_submit(Command::Send), Command::Stay));
        room.draft = "/compact".into();
        assert!(matches!(room.slash_submit(Command::Send), Command::Stay));
        assert!(matches!(
            room.slash_key(&key(Key::Tab)),
            Some(Command::Stay)
        ));
        assert!(matches!(
            room.slash_key(&key(Key::Down)),
            Some(Command::Stay)
        ));
        assert!(matches!(
            room.slash_key(&key(Key::Enter)),
            Some(Command::Compact)
        ));
        assert!(matches!(
            room.slash_key(&key(Key::Esc)),
            Some(Command::Stay)
        ));
        assert!(!room.slash_open());
        assert_eq!(room.draft, "/compact");
    }
    #[test]
    fn never_reuse_a_report_for_a_different_room_binding_turn_or_profile() {
        let room = super::super::tests::room(1, "");
        let yes = json!({"state":"available"});
        let data = json!({"sessionId":"session","bindingId":"b","profileId":"codex","profileRevision":1,"revision":1,
        "state":"idle","generation":"a".repeat(64),"status":"ready","model":"model","effort":"low","literal":true,
        "capabilityCatalog":{"mode":"native","features":{"turn.start":{"reported":yes,"integration":yes,"effective":yes}}}});
        assert!(decode(data.clone(), room.snapshot(), Lookup::Basic).is_some());
        for field in [
            "generation",
            "sessionId",
            "bindingId",
            "profileId",
            "profileRevision",
            "revision",
            "model",
            "effort",
            "state",
            "status",
        ] {
            let mut other = data.clone();
            other[field] = json!("changed");
            assert!(
                decode(other, room.snapshot(), Lookup::Basic).is_none(),
                "{field}"
            );
        }
    }
}

#[test]
fn claude_host_search_preserves_spaces_and_inspection_on_retry() {
    use crossterm::event::KeyEvent;
    let mut menu = Menu::default();
    menu.inspect("host");
    assert!(std::mem::take(&mut menu.lookup) == Lookup::Host);
    menu.filter.clear();
    for c in "Auth status".chars() {
        menu.detail_key(
            &Event::Key(KeyEvent::new(Key::Char(c), KeyModifiers::NONE)),
            true,
        );
    }
    assert_eq!(menu.filter, "auth status");
    menu.detail_key(
        &Event::Key(KeyEvent::new(Key::Char('r'), KeyModifiers::CONTROL)),
        true,
    );
    assert!(menu.lookup == Lookup::Host);
    assert!(std::mem::take(&mut menu.lookup) == Lookup::Host);
    menu.filter = "mcp".into();
    menu.detail_key(
        &Event::Key(KeyEvent::new(Key::Char('r'), KeyModifiers::CONTROL)),
        true,
    );
    assert!(menu.lookup == Lookup::Host);
    menu.inspect("plugins");
    assert!(std::mem::take(&mut menu.lookup) == Lookup::Plugins);
    menu.filter = "marketplace".into();
    menu.detail_key(
        &Event::Key(KeyEvent::new(Key::Char('r'), KeyModifiers::CONTROL)),
        true,
    );
    assert!(std::mem::take(&mut menu.lookup) == Lookup::Plugins);
    menu.open();
    assert!(menu.inspection == Lookup::Basic);
    for (filter, scope) in [
        ("mcp", Lookup::Mcp),
        ("cli", Lookup::Cli),
        ("builtins", Lookup::Builtins),
        ("sdk", Lookup::Sdk),
        ("host", Lookup::Host),
        ("plugins", Lookup::Plugins),
        ("config", Lookup::Config),
        ("records", Lookup::Records),
        ("history", Lookup::History),
    ] {
        menu.inspect(filter);
        assert!(std::mem::take(&mut menu.lookup) == scope);
        for query in [
            filter,
            "sdk local",
            "sdk project",
            "auth status",
            "mcp",
            "mcp__atlas__ping",
        ] {
            menu.start = 127;
            menu.filter = query.into();
            menu.detail_key(
                &Event::Key(KeyEvent::new(Key::Char('r'), KeyModifiers::CONTROL)),
                true,
            );
            assert!(std::mem::take(&mut menu.lookup) == scope);
            if matches!(
                scope,
                Lookup::Mcp | Lookup::Cli | Lookup::Sdk | Lookup::Builtins
            ) {
                assert_eq!(menu.start, 0);
            }
        }
    }
}

#[test]
fn claude_host_search_keeps_ready_chat_without_history_probe() {
    use crossterm::event::KeyEvent;
    let mut menu = Menu::default();
    for name in ["history", "records"] {
        menu.enable("input.text");
        menu.open();
        menu.filter = name.into();
        for _ in 0..2 {
            menu.detail_key(
                &Event::Key(KeyEvent::new(Key::Char('r'), KeyModifiers::CONTROL)),
                true,
            );
            assert!(std::mem::take(&mut menu.lookup) == Lookup::Basic);
            assert!(menu.inspection == Lookup::Basic);
        }
    }
}

#[test]
fn claude_refresh_never_retargets_from_a_filter() {
    use crossterm::event::KeyEvent;
    let mut menu = Menu::default();
    for name in std::iter::once("").chain(shortcuts::inspections().iter().map(|i| i.name)) {
        menu.inspect(name);
        let original = std::mem::take(&mut menu.lookup);
        for other in shortcuts::inspections() {
            menu.filter = other.name.into();
            menu.detail_key(
                &Event::Key(KeyEvent::new(Key::Char('r'), KeyModifiers::CONTROL)),
                true,
            );
            assert!(
                std::mem::take(&mut menu.lookup) == original,
                "{name} -> {}",
                other.name
            );
            assert!(menu.inspection == original);
            assert_eq!(menu.filter, other.name);
        }
    }
}

#[test]
fn claude_history_requires_an_explicit_selection() {
    use crossterm::event::KeyEvent;
    let mut menu = Menu::default();
    menu.open();
    menu.filter = "records".into();
    assert!(menu.history_target().is_none());
    menu.enable("input.text");
    let report = menu.report.as_mut().unwrap();
    report.ready = false;
    assert!(menu.history_target().is_none());
    let report = menu.report.as_mut().unwrap();
    report.ready = true;
    report.claude = Some(
        serde_json::from_value(serde_json::json!({
            "resumed":true, "historyProbe":true, "forkPending":false,
            "style":"default","styles":["default"],"appliedEffort":"default",
            "agents":["claude"], "mcpServers":0, "commands":0, "settings":[]
        }))
        .unwrap(),
    );
    for (name, expected) in [
        ("history", Lookup::History),
        ("records", Lookup::Records),
        ("history", Lookup::History),
    ] {
        menu.filter = name.into();
        menu.detail_key(
            &Event::Key(KeyEvent::new(Key::Enter, KeyModifiers::NONE)),
            true,
        );
        assert!(std::mem::take(&mut menu.lookup) == expected);
        assert!(menu.inspection == expected);
    }
    menu.filter = "mcp".into();
    menu.detail_key(
        &Event::Key(KeyEvent::new(Key::Enter, KeyModifiers::NONE)),
        true,
    );
    assert!(std::mem::take(&mut menu.lookup) == Lookup::Basic);
    assert!(menu.inspection == Lookup::History);
}
