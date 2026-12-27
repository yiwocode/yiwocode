//! Human-readable summaries of explicit native inspections.
use super::tr;
use yiwocode_protocol::native::listing::Listing;

pub(super) fn append(rows: &mut Vec<String>, result: &Listing, sources: &[String]) {
    let (name, items) = match result {
        Listing::Config { groups, layers } => {
            rows.push(
                tr(
                    "/config  Inspection only · Values hidden",
                    "/config  本次检查 · 已隐藏设置值",
                )
                .into(),
            );
            for (source, group) in std::iter::once(tr("Effective", "生效"))
                .chain(sources.iter().map(String::as_str))
                .zip(groups)
            {
                let hidden = group.hidden;
                rows.push(ui_format!(
                    "/config  {source} · Fields {0} · Omitted {hidden}",
                    "/config  {source} · {} 项 · 已省略 {hidden} 项",
                    group.fields.len()
                ));
                rows.extend(
                    group
                        .fields
                        .iter()
                        .map(|key| format!("/config  {source} · {key}")),
                );
            }
            if let Some(layers) = layers {
                append_layers(rows, layers);
            }
            ("config", &[][..])
        }
        Listing::McpDisabled => {
            rows.push(tr("/mcp  Disabled by Claude Code. Ask the host operator to enable the service and check /mcp again.","/mcp  Claude Code 已停用服务。请主机管理员启用后用 /mcp 复查。").into());
            ("mcp", &[][..])
        }
        Listing::Mcp { tools } => {
            rows.push(
                if tools.is_empty() {
                    tr(
                        "/mcp  No tools. Ask the server operator to check YIWOCODE_CLAUDE_MCP.",
                        "/mcp  无工具。请服务管理员核对 YIWOCODE_CLAUDE_MCP。",
                    )
                } else {
                    tr(
                        "/mcp  /mcp-tool name task · /mcp-call name {} after chat · Each call requires approval",
                        "/mcp  /mcp-tool 名称 任务 · 对话后可用 /mcp-call 名称 {} · 每次调用均需审批",
                    )
                }
                .into(),
            );
            rows.extend(tools.iter().map(|t| format!("/mcp  {}", t.name)));
            for t in tools {
                if let Some(uri) = &t.resource {
                    rows.push(format!("/mcp-read  {} · {uri}", t.name));
                }
            }
            ("mcp", &[][..])
        }
        Listing::Records {
            messages,
            agents,
            children,
            replies,
            branch_preview,
        } => {
            rows.push(
                tr(
                    "/records  Import verified in memory · No saved copy",
                    "/records  内存导入核对通过，未保存副本",
                )
                .into(),
            );
            rows.push(ui_format!(
                "/records  Conversation {messages} · Subagents {agents}",
                "/records  主会话记录 {messages} · 子代理 {agents}"
            ));
            rows.push(ui_format!(
                "/records  Subagent records {children} · Text replies {replies}",
                "/records  子代理记录 {children} · 文字回复 {replies}"
            ));
            use yiwocode_protocol::native::listing::BranchPreview;
            if let Some(result) = branch_preview {
                rows.push(match result {
                    BranchPreview::Verified => tr(
                        "/records  Full and first-message copies verified and discarded in memory",
                        "/records  完整副本和首条消息副本均已在内存中核对并清除",
                    ),
                    BranchPreview::Unavailable => tr(
                        "/records  Branch preview unavailable. Check SDK and history on host, then retry.",
                        "/records  无法预览分支。请在主机核对 SDK 和历史后重试。",
                    ),
                }.into());
            }
            return;
        }
        Listing::RecordsUnavailable {} => {
            rows.push(
                tr(
                    "/records  Check SDK, history size and files on the host. Ctrl+R to retry.",
                    "/records  请在主机核对 SDK、历史大小和文件，按 Ctrl+R 重试。",
                )
                .into(),
            );
            return;
        }
        Listing::History {
            users,
            assistants,
            agents,
            tagged,
            archived,
        } => {
            rows.push(format!(
                "/history  {}",
                if *archived {
                    tr("Archived", "已归档")
                } else {
                    tr("Active", "未归档")
                }
            ));
            rows.push(format!(
                "/history  {} {users} · {} {assistants}",
                tr("User records", "用户记录"),
                tr("Assistant records", "助手记录")
            ));
            rows.push(format!(
                "/history  {} {agents}",
                tr("Subagent histories", "子代理历史")
            ));
            rows.push(
                tr(
                    "/history  /records verifies copies in memory without saving them",
                    "/history  /records 在内存中核对副本，不保存副本",
                )
                .into(),
            );
            if let Some(tagged) = tagged {
                rows.push(
                    tr(
                        "/history  /native-title title to rename via SDK",
                        "/history  /native-title 标题 通过 SDK 更改原生历史标题",
                    )
                    .into(),
                );
                rows.push(
                    if *archived {
                        tr(
                            "/history  /native-unarchive to reopen",
                            "/history  /native-unarchive 取消原生归档",
                        )
                    } else {
                        tr(
                            "/history  /native-archive marks this history until the next message",
                            "/history  /native-archive 归档原生历史，发消息后自动取消",
                        )
                    }
                    .into(),
                );
                rows.push(
                    if *tagged {
                        tr(
                            "/history  Tagged · /native-untag to remove",
                            "/history  已有标签 · /native-untag 清除",
                        )
                    } else {
                        tr(
                            "/history  No tag · /native-tag label to add",
                            "/history  无标签 · /native-tag 标签名 添加",
                        )
                    }
                    .into(),
                );
            }
            return;
        }
        Listing::HistoryUnavailable {} => {
            rows.push(
                tr(
                    "/history  Check SDK and the bound history on the host, then retry.",
                    "/history  请在主机核对 SDK 和绑定的历史后重试。",
                )
                .into(),
            );
            return;
        }
        Listing::Cost { usd, uncertain } => {
            rows.push(ui_format!(
                "/cost  Native estimate USD {usd} · May exclude earlier processes",
                "/cost  原生估算 USD {usd} · 可能不含先前进程"
            ));
            if *uncertain {
                rows.push(
                    tr(
                        "/cost  Unknown model pricing · Estimate may be inaccurate",
                        "/cost  模型定价未知 · 估算可能不准",
                    )
                    .into(),
                );
            }
            ("cost", &[][..])
        }
        Listing::Cli { state } => return cli(rows, *state),
        Listing::Builtins { state } => return builtins(rows, *state),
        Listing::Sdk {
            state,
            controls,
            launch,
        } => {
            use yiwocode_protocol::native::listing::SdkState;
            match state {
                SdkState::Disabled => rows.push(
                    tr(
                        "/sdk  Disabled · Ask the host operator to enable the offline SDK check",
                        "/sdk  未开启 · 请联系主机管理员开启离线 SDK 检查",
                    )
                    .into(),
                ),
                SdkState::Unavailable => rows.push(
                    tr(
                        "/sdk  Check SDK, Node and Linux isolation on the host, then retry",
                        "/sdk  请核对主机的 SDK、Node 和 Linux 隔离环境后重试",
                    )
                    .into(),
                ),
                SdkState::Verified => {
                    rows.push(
                        tr(
                            "/sdk  Verified offline · SDK and Claude Code",
                            "/sdk  离线核对通过 · SDK 和 Claude Code",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Temporary files only · No host changes or model request",
                            "/sdk  仅用临时文件 · 未更改主机或请求模型",
                        )
                        .into(),
                    );
                    if *controls == Some(true) {
                        rows.push(tr("/sdk  Restricted CLI · set_has_subscribers acknowledged on and off","/sdk  受限 CLI · set_has_subscribers 已确认开启与关闭").into());
                        rows.push(
                            tr(
                                "/sdk  cancel_async_message · No match for an absent message",
                                "/sdk  cancel_async_message · 未找到指定的消息，未取消任何内容",
                            )
                            .into(),
                        );
                        rows.push(tr("/sdk  rename_session · Temporary title changed, other session refused","/sdk  rename_session · 临时标题已更改，其他会话请求被拒绝").into());
                        rows.push(
                            tr(
                                "/sdk  set_color · Unsupported here · Check /color on resume",
                                "/sdk  set_color · 当前模式不支持，恢复会话后检查 /color",
                            )
                            .into(),
                        );
                    }
                    if *launch == Some(true) {
                        rows.push(
                            tr(
                                "/sdk  argv and initialize · Temporary plugin and style verified",
                                "/sdk  argv 和 initialize · 已核实临时插件与样式",
                            )
                            .into(),
                        );
                        rows.push(
                            tr(
                                "/sdk  Local agent listed · No model call",
                                "/sdk  已列出本地代理 · 未调用模型",
                            )
                            .into(),
                        );
                        rows.push(
                            tr(
                                "/sdk  External MCP ignored in safe mode on both launches",
                                "/sdk  两种启动方式下安全模式都忽略了外部 MCP 配置",
                            )
                            .into(),
                        );
                        rows.push(
                            tr(
                                "/sdk  supportedDialogKinds rejected without a handler",
                                "/sdk  缺少处理器时拒绝 supportedDialogKinds",
                            )
                            .into(),
                        );
                        rows.push(
                            tr(
                                "/sdk  abortController · Both idle processes exited",
                                "/sdk  abortController · 两个空闲进程均已退出",
                            )
                            .into(),
                        );
                    }
                    rows.push(
                        tr(
                            "/sdk  Started a query and claimed a prewarmed process",
                            "/sdk  已启动查询并接管预热进程",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Read models, commands and agents without account credentials",
                            "/sdk  未使用账号凭据，已读取模型、命令和角色",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Reloaded styles, plugins and skills",
                            "/sdk  已刷新样式、插件和技能",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Switched to Sonnet and plan mode · Checked context usage",
                            "/sdk  已切换到 Sonnet 和计划模式，并检查上下文用量",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Read a temporary file and submitted its read state",
                            "/sdk  已读取临时文件并提交读取状态",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  MCP · Registered one SDK tool without calling it",
                            "/sdk  MCP · 已注册一个 SDK 工具，未调用",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  MCP · Disabled, restored and removed the temporary server",
                            "/sdk  MCP · 已停用、恢复并移除临时服务",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Local · Saved Concise and verified it at the next startup",
                            "/sdk  本地 · 已保存 Concise 并在下次启动时核对",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Local · Refused a language write and kept the style",
                            "/sdk  本地 · 已拒绝语言写入，样式保持不变",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  User · Saved medium effort for the selected model",
                            "/sdk  用户 · 已为所选模型保存中等推理强度",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Project · Recorded refusal to load outside instructions",
                            "/sdk  项目 · 已记录拒绝加载外部指令",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  No model usage · No matching task or queued input",
                            "/sdk  无模型用量 · 无匹配任务或排队输入",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  File rewind disabled in this temporary query",
                            "/sdk  临时查询未启用文件回退",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  SDK server · Resource reads and reconnect refused",
                            "/sdk  SDK 服务 · 已拒绝资源读取和重连",
                        )
                        .into(),
                    );
                    rows.push(
                        tr(
                            "/sdk  Inspect the actual host settings separately with /config",
                            "/sdk  请用 /config 单独检查主机实际设置",
                        )
                        .into(),
                    );
                }
            }
            return;
        }
        Listing::Host {
            version,
            login,
            help,
            ..
        } => {
            rows.push(match version {
                Some(v) => format!("/host  Claude Code {v}"),
                None => "/host  Claude Code".into(),
            });
            for tip in [
                tr(
                    if login == "token" {
                        "Restricted · Token login detected. Model access untested."
                    } else {
                        "Restricted · Environment key detected. Model access untested."
                    },
                    if login == "token" {
                        "受限模式 · 已检测到令牌登录，未测试模型访问。"
                    } else {
                        "受限模式 · 已检测到环境密钥，未测试模型访问。"
                    },
                ),
                tr(
                    "On the server host, check claude auth status and claude --version.",
                    "在服务主机检查 claude auth status 和 claude --version。",
                ),
                tr(
                    "Keep credentials on the host. After a service restart, start a new session.",
                    "凭据留在主机。服务重启后请新建会话。",
                ),
                tr(
                    "Installation and program trust need host approval. See claude install --help.",
                    "安装与程序信任需要主机授权。请查看 claude install --help。",
                ),
                tr(
                    "For settings, check /config, /permissions and /hooks. Host policy applies.",
                    "通过 /config、/permissions、/hooks 核对设置。主机策略始终生效。",
                ),
                tr(
                    "Use claude plugin list on the host. /plugins checks the restricted process and enrolled manifests.",
                    "在主机运行 claude plugin list。/plugins 检查受限进程和获准的清单。",
                ),
                tr(
                    "Use claude mcp --help on the host. Only enrolled services appear in /mcp.",
                    "在主机查看 claude mcp --help。/mcp 仅检查已登记服务。",
                ),
                tr(
                    "Host background sessions and logs stay separate. See claude agents --help.",
                    "主机后台会话及日志独立管理。请查看 claude agents --help。",
                ),
                tr(
                    "Check /host again for version and sign-in. Verify host-only changes there.",
                    "再次用 /host 核对版本与登录。主机专属变更请在主机复核。",
                ),
            ] {
                rows.push(format!("/host  {tip}"));
            }
            use yiwocode_protocol::native::listing::HostHelp;
            match help {
                Some(HostHelp::Verified)=>{
                    rows.push(tr("/host  Verified help · On the host, inspect a topic with --help. Flags are references only. Use a trusted directory and obtain authorization before making changes.","/host  帮助已核实 · 在主机用 --help 查看用法。选项仅供查阅，变更前请确认目录可信并取得授权。").into());
                    rows.extend(HostHelp::GUIDE.lines().map(|row|format!("/host  {row}")));
                }
                Some(HostHelp::Unavailable)=>rows.push(tr("/host  Help could not be verified. Check the CLI and host isolation, then retry.","/host  无法核实帮助。请检查 CLI 和主机隔离环境后重试。").into()),
                None=>{}
            }
            ("host", &[][..])
        }
        Listing::Version { version } => {
            rows.push(ui_format!(
                "/version  Claude Code {version} · Native control verified",
                "/version  Claude Code {version} · 原生控制接口已核实"
            ));
            ("version", &[][..])
        }
        Listing::Commands { names, hidden } => {
            rows.push(ui_format!(
                "/commands  Built-ins · {} · Hidden {hidden}",
                "/commands  内置命令 · {} · 隐藏 {hidden}",
                names.len()
            ));
            rows.push(
                tr(
                    "/commands  Inspection only. Use the composer menu for integrated actions.",
                    "/commands  仅供查看。已接入的操作见输入菜单。",
                )
                .into(),
            );
            ("commands", names.as_slice())
        }
        Listing::Models { names } => {
            rows.push(
                tr(
                    "/models  Native aliases · /model shows the authorized binding",
                    "/models  原生别名 · 用 /model 查看已授权的绑定",
                )
                .into(),
            );
            ("models", names.as_slice())
        }
        Listing::Styles { names } => {
            rows.push(
                tr(
                    "/styles  Restricted refresh · /style selects for one turn",
                    "/styles  受限刷新 · 用 /style 选择本轮风格",
                )
                .into(),
            );
            ("styles", names.as_slice())
        }
        Listing::Usage {
            usd,
            api_ms,
            added,
            removed,
            limits,
        } => {
            rows.push(
                tr(
                    "/usage  Native check · May exclude earlier processes",
                    "/usage  原生检查 · 可能不含先前进程",
                )
                .into(),
            );
            rows.push(ui_format!(
                "/usage  Estimate USD {usd} · API {api_ms} ms · Lines +{added} −{removed}",
                "/usage  估算 USD {usd} · API {api_ms} 毫秒 · 行数 +{added} −{removed}"
            ));
            rows.push(
                if *limits {
                    tr("/usage  Check limits on host", "/usage  请在主机查看限额")
                } else {
                    tr("/usage  Rate limits unavailable", "/usage  限额不可用")
                }
                .into(),
            );
            ("usage", &[][..])
        }
        Listing::Hooks {
            configured,
            events,
            disabled,
        } => {
            rows.push(ui_format!(
                "/hooks  Configured · {configured} · Known events · {}",
                "/hooks  已配置 · {configured} · 已知事件 · {}",
                events.len()
            ));
            if *disabled {
                rows.push(tr("/hooks  All hooks disabled", "/hooks  钩子全部禁用").into());
            }
            ("hooks", events.as_slice())
        }
        Listing::Permissions {
            allow,
            ask,
            deny,
            managed,
        } => {
            rows.push(ui_format!(
                "/permissions  Ask {ask} · Deny {deny} · Allow {allow}",
                "/permissions  询问 {ask} · 拒绝 {deny} · 允许 {allow}"
            ));
            if *managed {
                rows.push(
                    tr(
                        "/permissions  Managed rules only",
                        "/permissions  仅托管规则",
                    )
                    .into(),
                );
            }
            rows.push(
                tr(
                    "/permissions  Each tool still needs permission.",
                    "/permissions  每次工具调用仍需授权。",
                )
                .into(),
            );
            ("permissions", &[][..])
        }
        Listing::Plugins {
            names,
            held,
            errors,
            manifests,
        } => {
            rows.push(ui_format!(
                "/plugins  Reported · {} · Errors {errors}",
                "/plugins  报告的插件 · {} · 错误 {errors}",
                names.len()
            ));
            rows.push(
                if *held {
                    tr(
                        "/plugins  Refresh held to protect the prompt cache",
                        "/plugins  为保护提示缓存暂缓刷新",
                    )
                } else {
                    tr(
                        "/plugins  Restricted check only · no session change",
                        "/plugins  仅限受限检查 · 会话未改变",
                    )
                }
                .into(),
            );
            if let Some(pair) = manifests {
                use yiwocode_protocol::native::listing::Manifest;
                rows.push(tr("/plugins  Isolated copies · Referenced files omitted, which can cause errors. No installation or activation.","/plugins  隔离副本 · 未包含引用文件，可能因此报错。不安装或启用。").into());
                for (name, state) in [("plugin", pair.plugin), ("marketplace", pair.marketplace)] {
                    let status = match state {
                        Manifest::Absent => tr("File absent", "文件不存在"),
                        Manifest::Passed => tr("Passed", "通过"),
                        Manifest::Refused => tr("Copy has errors or warnings", "副本有错误或警告"),
                        Manifest::Unavailable => tr("Check unavailable", "检查不可用"),
                    };
                    rows.push(format!("/plugins  {name}.json · {status}"));
                }
                rows.push(tr("/plugins  On host use claude plugin validate --strict <path> for the .claude-plugin file. Recheck with Ctrl+R.","/plugins  在主机对 .claude-plugin 下的文件运行 claude plugin validate --strict <路径>。按 Ctrl+R 复查。").into());
            }
            ("plugins", names.as_slice())
        }
        Listing::Skills { names } => {
            rows.push(ui_format!(
                "/skills  Skills in this restricted check · {}",
                "/skills  本次受限检查中的技能 · {}",
                names.len()
            ));
            ("skills", names.as_slice())
        }
    };
    rows.push(ui_format!(
        "/{name}  Check host settings and policy, then Ctrl+R",
        "/{name}  请在主机核对设置和策略后按 Ctrl+R"
    ));
    for item in items {
        if name == "commands"
            && let Some(note) = yiwocode_protocol::native::shortcuts::command_notice(item)
        {
            rows.push(format!("/commands  {item} · {}", tr(note.en, note.zh)));
        } else {
            rows.push(format!("/{name}  {item}"));
        }
    }
}

fn cli(rows: &mut Vec<String>, state: yiwocode_protocol::native::listing::SdkState) {
    use yiwocode_protocol::native::listing::SdkState;
    let mut add = |s: &str| rows.push(format!("/cli  {s}"));
    match state {
        SdkState::Disabled => {
            add(tr(
                "Disabled · Ask the host to enable offline SDK checks",
                "未开启 · 请主机管理员开启离线 SDK 检查",
            ));
        }
        SdkState::Unavailable => {
            add(tr(
                "Unavailable · Check CLI, SDK and Linux isolation, then recheck",
                "未能核实 · 核对 CLI、SDK 和 Linux 隔离环境后重查",
            ));
        }
        SdkState::Verified => {
            add(tr(
                "Claude Code · Offline samples only · No host changes",
                "Claude Code · 仅检查离线样例 · 未改动主机",
            ));
            add(tr(
                "auth status · Temporary account signed out · agents list empty",
                "auth status · 临时环境未登录 · agents 列表为空",
            ));
            add(tr(
                "auto-mode config matches defaults in this blank profile",
                "空白配置中 auto-mode config 与 defaults 一致",
            ));
            add(tr(
                "mcp add · Local test connected · Duplicate refused",
                "mcp add · 本地样例已连接 · 拒绝重复添加",
            ));
            add(tr(
                "mcp add-json · Project pending approval · User trust needed",
                "mcp add-json · 项目等待审批 · 用户配置需信任目录",
            ));
            add(tr(
                "mcp get and list checked · mcp remove verified for all three",
                "已核对 mcp get 和 list · 三种作用域均核实 mcp remove",
            ));
            add(tr(
                "Local marketplace added, listed and refreshed",
                "本地 marketplace 已添加、列出并刷新",
            ));
            add(tr(
                "Plugin installed · Details read · Disabled and re-enabled",
                "样例插件已安装、读取详情、停用并重新启用",
            ));
            add(tr(
                "Version 1.0.0 → 1.0.1 · Verified uninstall and registry removal",
                "版本 1.0.0 → 1.0.1 · 确认已卸载并移除市场",
            ));
            add(tr(
                "plugin init · Manifest validated · plugin eval files created",
                "plugin init · 已校验清单 · 已创建 plugin eval 文件",
            ));
        }
    }
}

fn builtins(rows: &mut Vec<String>, state: yiwocode_protocol::native::listing::SdkState) {
    use yiwocode_protocol::native::listing::{BUILTINS, SdkState};
    let mut add = |row: &str| rows.push(format!("/builtins  {row}"));
    match state {
        SdkState::Disabled => {
            return add(tr(
                "Disabled · Ask the host operator to enable the offline SDK check",
                "未开启 · 请联系主机管理员开启离线 SDK 检查",
            ));
        }
        SdkState::Unavailable => {
            return add(tr(
                "Inventory unverified · Check SDK, CLI and Linux isolation on host, then retry",
                "清单未核实 · 请核对主机 SDK、CLI 和 Linux 隔离环境后重试",
            ));
        }
        SdkState::Verified => {}
    }
    add(tr(
        "Claude · SDK · Isolated, no account",
        "Claude · SDK · 隔离环境，无账号",
    ));
    add(tr(
        "Checked /list-agents · Empty · No model call or tool use",
        "已核对 /list-agents · 为空 · 未调用模型或工具",
    ));
    add(tr(
        "Listed here does not grant access in your session",
        "此处列出不代表当前会话可用",
    ));
    add(tr(
        "Missing applies only to this offline check",
        "未列出仅指本次离线检查",
    ));
    add(tr(
        "Search by name · Use /status for session availability",
        "按名称筛选 · 用 /status 查看会话可用性",
    ));

    for line in BUILTINS.lines() {
        let mut parts = line.split(' ');
        let key = parts.next().unwrap_or_default();
        let group = match key {
            "aliases" => tr("Native alias", "原生别名"),
            "tools" => tr("Tool", "工具"),
            "commands" => tr("Command", "命令"),
            "caps" => tr("Handshake", "握手"),
            "cap" => tr("Startup", "启动"),
            "agents" => tr("Agent", "角色"),
            "styles" => tr("Style", "样式"),
            "models" => tr("Model alias", "模型别名"),
            "plugins" => tr("Plugin", "插件"),
            "terminal" => tr("Terminal command", "终端命令"),
            "skills" => tr("Skill", "技能"),

            _ => continue,
        };
        let status = if parts.next() == Some("+") {
            tr("Listed", "已列出")
        } else {
            tr("Missing", "未列出")
        };
        let name = match (key, parts.next()) {
            ("tools", Some("Agent")) => "Agent (Task)",
            (_, Some(name)) => name,
            _ => continue,
        };
        add(&format!("{group} · {status} · {name}"));
    }
}

fn append_layers(rows: &mut Vec<String>, layers: &yiwocode_protocol::native::listing::FileLayers) {
    use yiwocode_protocol::native::listing::FileLayers;
    let FileLayers::Read {
        groups,
        not_returned,
        effective,
        filtered,
        denied,
        warnings,
    } = layers
    else {
        return;
    };
    rows.push(
        tr(
            "/config  SDK file preview · Separate from active CLI permissions",
            "/config  SDK 文件预览 · 与运行中的 CLI 权限分开显示",
        )
        .into(),
    );
    rows.push(
        if *filtered {
            tr(
                "/config  Escalating default mode filtered",
                "/config  已过滤会放宽权限的默认模式",
            )
        } else {
            tr(
                "/config  No default mode filtered",
                "/config  默认模式未被过滤",
            )
        }
        .into(),
    );
    rows.push(
        if *denied {
            tr(
                "/config  Model name matches a denial · Check host policy",
                "/config  模型名匹配禁止规则 · 请核对主机策略",
            )
        } else {
            tr(
                "/config  No model name match · Access unconfirmed",
                "/config  模型名未匹配禁止规则 · 未确认访问权限",
            )
        }
        .into(),
    );
    rows.push(ui_format!(
        "/config  Model check warnings · {warnings}",
        "/config  模型检查警告 · {warnings}"
    ));
    if not_returned
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|row| !row.is_empty()))
    {
        rows.push(
            tr(
                "/config  Check aliases and source restrictions on host. Ctrl+R to recheck.",
                "/config  请在主机核对别名和来源限制，按 Ctrl+R 复查。",
            )
            .into(),
        );
    }
    let labels = [
        tr("User", "用户"),
        tr("Project", "项目"),
        tr("Local", "项目本地"),
        tr("Managed", "托管"),
        tr("Merged", "合并"),
    ];
    for (index, (source, group)) in labels
        .into_iter()
        .zip(groups.iter().map(Option::as_ref).chain([Some(effective)]))
        .enumerate()
    {
        if let Some(group) = group {
            let count = group.fields.len();
            let omitted = group.hidden;
            rows.push(ui_format!(
                "/config  SDK {source} · Fields {count} · Omitted {omitted}",
                "/config  SDK {source} · {count} 项 · 已省略 {omitted} 项"
            ));
            rows.extend(
                group
                    .fields
                    .iter()
                    .map(|field| format!("/config  SDK {source} · {field}")),
            );
            if let Some(fields) = not_returned.as_ref().and_then(|rows| rows.get(index)) {
                rows.extend(fields.iter().map(|field| {
                    ui_format!(
                        "/config  SDK {source} · Not returned under this name · {field}",
                        "/config  SDK {source} · 未按此名称返回 · {field}"
                    )
                }));
            }
        } else {
            rows.push(ui_format!(
                "/config  SDK {source} · File absent",
                "/config  SDK {source} · 文件不存在"
            ));
        }
    }
}
