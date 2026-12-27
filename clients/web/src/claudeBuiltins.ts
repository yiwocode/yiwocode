import type { Copy } from "./Access";

// Pinned public spellings checked by the isolated 2.1.353 startup.
const snapshot = `tools + Agent
tools - Artifact
tools + AskUserQuestion
tools + Bash
tools - ClaudeDesign
tools + CronCreate
tools + CronDelete
tools + CronList
tools + Edit
tools - EndConversation
tools + EnterPlanMode
tools + EnterWorktree
tools + ExitPlanMode
tools + ExitWorktree
tools + Glob
tools + Grep
tools - LSP
tools + ListAgents
tools - ListMcpResourcesTool
tools + Monitor
tools + NotebookEdit
tools - OfferChromeSetup
tools - PowerShell
tools - Projects
tools - PushNotification
tools + Read
tools - ReadMcpResourceDirTool
tools - ReadMcpResourceTool
tools - ReadNotifications
tools - RemoteTrigger
tools + ReportFindings
tools + ScheduleWakeup
tools - SendFeedback
tools + SendMessage
tools - SendUserFile
tools - SendUserMessage
tools - SetGoal
tools - ShareOnboardingGuide
tools - ShowOnboardingRolePicker
tools + Skill
tools - SubagentHandback
tools + TaskCreate
tools + TaskGet
tools + TaskList
tools + TaskStop
tools + TaskUpdate
tools - TodoWrite
tools + ToolSearch
tools - WaitForMcpServers
tools + WebFetch
tools + WebSearch
tools + Workflow
tools + Write
tools - propose_skills
commands + __remote-workflow
commands + agents
commands + auto-mode-setup
commands + autocompact
commands + batch
commands + claude-api
commands + clear
commands + code-review
commands + color
commands + compact
commands + config
commands + context
commands + dataviz
commands + debug
commands + deep-research
commands + doctor
commands + effort
commands + fast
commands + fewer-permission-prompts
commands + focus
commands + goal
commands + heapdump
commands + init
commands + insights
commands + list-agents
commands + loop
commands + mcp
commands + model
commands + output-style
commands + plugin-authoring
commands + recap
commands + reload-plugins
commands + reload-skills
commands + rename
commands + run
commands + run-skill-generator
commands + security-review
commands + simplify
commands + team-onboarding
commands + update-config
commands + usage
commands + verify
commands + workflow-authoring
commands + workflow-launch-exec
caps + ask_remote_control_permission_v1
caps + draft_activity_no_model_request_v1
caps + get_usage_detached_v1
caps + mcp_call_check_permissions_v1
caps + mcp_call_result_not_for_model_v1
caps + mcp_call_soft_error_result_v1
caps + mcp_set_servers_starts_in_v1
caps - quick_reply_held_v1
caps - quick_reply_v1
caps + reload_plugins_refuse_if_busy_v1
caps + rewind_if_unanswered_v1
caps + rewind_refuse_if_open_elsewhere_v1
caps + rewind_replaces_restart_v1
caps + rewind_replaces_restart_v2
caps + side_question_hooks_v1
caps + side_question_message_v1
caps + ui_pane_widget_v1
caps + ui_surface_v1
caps + voice_call_talk_line_v1
caps + voice_call_talk_line_v1:next
cap + ask_remote_control_permission_v1
cap + ask_user_question_unanswered_v1
cap + comment_images_v1
cap + draft_activity_no_model_request_v1
cap + file_attachments_keep_existing_v1
cap + get_usage_detached_v1
cap + interrupt_cancel_queued_v1
cap + interrupt_receipt_v1
cap + interrupt_requeue_taken_v1
cap + interrupt_send_now_v1
cap + lifecycle_idle_v1
cap + lifecycle_wakeup_source_v1
cap + mcp_call_check_permissions_v1
cap + mcp_call_result_not_for_model_v1
cap + mcp_call_soft_error_result_v1
cap + mcp_read_resource_v1
cap + mcp_set_servers_starts_in_v1
cap + mcp_tool_ui_meta_v1
cap + msg_lifecycle_v1
cap + reload_plugins_refuse_if_busy_v1
cap + request_marker_lists_v1
cap + rewind_if_unanswered_v1
cap + rewind_refuse_if_open_elsewhere_v1
cap + rewind_replaces_restart_v1
cap + rewind_replaces_restart_v2
cap + sdk_mcp_manifests
cap + sdk_mcp_tools_list_changed
cap + ui_pane_widget_v1
cap + ui_surface_v1
cap + voice_call_talk_line_v1
cap + voice_call_talk_line_v1:next
cap + withdrawn_files_note_v2
cap + withdrawn_tools_v1
agents + Explore
agents + Plan
agents + claude
agents + general-purpose
styles + Concise
styles + Explanatory
styles + Learning
styles + Proactive
styles + default
models - deepseek-v4.1-flash-1214
models + default
models + fable
models + haiku
models + opus
models + sonnet
plugins + cc-plugin-agents-md
plugins + cc-plugin-flag
plugins + cc-plugin-flag-gate
plugins + cc-plugin-plugin-authoring
plugins + cc-plugin-privacy
plugins - cc-plugin-telemetry
plugins + cc-plugin-verbs
terminal + color
terminal + doctor
terminal + focus
terminal + reload-plugins
skills + batch
skills + claude-api
skills + code-review
skills + dataviz
skills + debug
skills + deep-research
skills + doctor
skills + fewer-permission-prompts
skills + loop
skills + plugin-authoring
skills + run
skills + run-skill-generator
skills + simplify
skills + update-config
skills + verify
skills + workflow-authoring
aliases + reset=clear
aliases + new=clear
aliases + cost=usage
aliases + stats=usage
aliases + review=code-review
aliases + proactive=loop
aliases + checkup=doctor
aliases + settings=config
aliases + name=rename
aliases + peers=list-agents`;

export function builtins(
  state: "disabled" | "verified" | "unavailable",
  t: Copy,
) {
  if (state === "disabled")
    return [
      t(
        "Disabled · Ask the host operator to enable the offline SDK check",
        "未开启 · 请联系主机管理员开启离线 SDK 检查",
      ),
    ];
  if (state !== "verified")
    return [
      t(
        "Inventory unverified · Check SDK, CLI and Linux isolation on host, then retry",
        "清单未核实 · 请核对主机 SDK、CLI 和 Linux 隔离环境后重试",
      ),
    ];
  const groups = new Map([
    ["aliases", t("Native alias", "原生别名")],
    ["tools", t("Tool", "工具")],
    ["commands", t("Command", "命令")],
    ["caps", t("Handshake", "握手")],
    ["cap", t("Startup", "启动")],
    ["agents", t("Agent", "角色")],
    ["styles", t("Style", "样式")],
    ["models", t("Model alias", "模型别名")],
    ["plugins", t("Plugin", "插件")],
    ["terminal", t("Terminal command", "终端命令")],
    ["skills", t("Skill", "技能")],
  ]);
  return [
    t(
      "Claude 2.1.353 · SDK 0.3.353 · Isolated, no account",
      "Claude 2.1.353 · SDK 0.3.353 · 隔离环境，无账号",
    ),
    t(
      "Checked /list-agents · Empty · No model call or tool use",
      "已核对 /list-agents · 为空 · 未调用模型或工具",
    ),
    t(
      "Listed here does not grant access in your session",
      "此处列出不代表当前会话可用",
    ),
    t("Missing applies only to this offline check", "未列出仅指本次离线检查"),
    t(
      "Search by name · Use /status for session availability",
      "按名称筛选 · 用 /status 查看会话可用性",
    ),
    ...snapshot.split("\n").map((line) => {
      const [key = "", flag, name] = line.split(" ");
      const status =
        flag === "+" ? t("Listed", "已列出") : t("Missing", "未列出");
      return [
        groups.get(key),
        status,
        name === "Agent" && key === "tools" ? "Agent (Task)" : name,
      ].join(" · ");
    }),
  ];
}
