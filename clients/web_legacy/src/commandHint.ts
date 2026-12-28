import type { claudeSession } from "./claudeSession";
import type { Copy } from "./Access";
import { agents, type turn } from "./structured";

function enrollPage(t: Copy) {
  return t(
    "No public page enrolled. Ask the host, then check /status. Draft kept.",
    "主机尚未登记公开页面，请联系管理员后用 /status 复查。草稿已保留。",
  );
}
export function fetchUnavailable(
  draft: string,
  ready: boolean,
  page: string | undefined,
  t: Copy,
) {
  if (ready && !page && draft.trimStart().split(/\s/u, 1)[0] === "/fetch")
    return enrollPage(t);
}

export function reviewUnavailable(
  resumed: boolean | undefined,
  idle: boolean,
  t: Copy,
) {
  return idle && resumed === false
    ? t(
        "New session · Send a Claude message first, then check /status.",
        "新会话 · 先发送 Claude 消息，收到回复后用 /status 检查。",
      )
    : t(
        "Review unavailable. When idle, recheck /status for this session.",
        "审阅不可用。空闲时用 /status 复查本会话。",
      );
}

export function commandHint(
  mode: string,
  info: ReturnType<typeof claudeSession>,
  output: ReturnType<typeof turn>,
  shell: boolean,
  t: Copy,
  draft = "",
) {
  const mcp = info.listing?.kind === "mcp" ? info.listing.tools : [];
  if (["init", "skill", "code-review"].includes(mode) && draft.includes("@"))
    return t(
      "Remove @ to prevent automatic file inclusion. Paste the text to send.",
      "请移除 @，避免自动附加文件。请粘贴要发送的文字。",
    );
  switch (mode) {
    case "read-state":
      return t(
        "/read-state latest task · Reuse the previous verified Read · Edits still require approval",
        "/read-state latest 任务 · 复用上轮已核实的读取 · 编辑仍需审批",
      );
    case "root":
      return t(
        "/root subdir task · Register a project directory for this turn · Read and questions only",
        "/root 子目录 任务 · 本轮登记项目目录 · 仅读取与提问",
      );
    case "init":
      return t(
        "/init project task · Review each read and CLAUDE.md change",
        "/init project 任务 · 逐项审批读取和 CLAUDE.md 修改",
      );
    case "skill": {
      const name = draft.trimStart().split(/\s+/u, 2)[1];
      if (
        name &&
        ["doctor", "update-config", "run", "loop"].includes(name) &&
        !info.builtinSkills.includes(name)
      )
        return t(
          "Unavailable in this session. Recheck /status or choose another listed skill.",
          "本会话不可用。请用 /status 复查或另选已列出的技能。",
        );
      switch (name) {
        case "debug":
          return t(
            "Keep debug logs on the host. This skill can send them to the model. Choose another skill.",
            "调试日志留在主机。此技能可能将日志发给模型，请选择其他技能。",
          );
        case "code-review":
          return t(
            "This skill starts a separate review agent. Use /code-review text after a Claude reply if listed, or choose another skill.",
            "此技能会另起审阅代理。收到 Claude 回复后，若列表提供 /code-review text 可用它审阅，或换一个技能。",
          );
        case "update-config":
          return t(
            "Settings advice only · Includes a large settings schema in the model input · No writes",
            "仅提供设置建议 · 模型输入包括大型设置定义 · 不写文件",
          );
        case "doctor":
          return t(
            "Troubleshooting advice only · No tools or host changes",
            "仅提供排查建议 · 不用工具，不改主机设置",
          );
        case "loop":
          return t(
            "Text only · No repeat or timer · Use /cron for a reminder",
            "仅文本 · 不重复，不设定时器 · 如需提醒请用 /cron",
          );
        case "run":
          return t(
            "Text only · No shell command or tool runs",
            "仅文本 · 不执行命令或工具",
          );
      }
      return (
        t("/skill name task · No tools · ", "/skill 名称 任务 · 无工具 · ") +
        info.builtinSkills.join(", ")
      );
    }
    case "suggest":
      return t(
        "/suggest off task · on after first reply may use another model call. Never sent automatically.",
        "/suggest off 任务 · 首次回复后可选 on，可能另调模型。建议不会自动发送。",
      );
    case "deny-tools":
      return t(
        "/deny-tools Edit,Write task · Block these tools for one turn",
        "/deny-tools Edit,Write 任务 · 仅本轮禁用指定工具",
      );
    case "checkpoint":
      return t(
        "/checkpoint on task · Save native file backups · Read, Edit and Write only",
        "/checkpoint on 任务 · 原生文件备份 · 仅限读取、编辑与写入",
      );
    case "rewind":
      return t(
        "/rewind latest · Review the affected files before restoration",
        "/rewind latest · 恢复前核对受影响的文件",
      );
    case "budget":
      return t(
        "/budget 1..1000000 task · USD millionths · estimate checked after response, may exceed · no tools",
        "/budget 1..1000000 任务 · 百万分之一美元 · 回复后按估算检查，可能超额 · 无工具",
      );
    case "bare":
      return t(
        "/bare on task · Minimal startup · No tools · History and working directory may be included",
        "/bare on 任务 · 精简启动 · 无工具 · 可能包含历史和工作目录",
      );
    case "dynamic":
      return t(
        "/dynamic off task · Exclude dynamic prompt sections · No tools · History and working directory may be included",
        "/dynamic off 任务 · 排除动态提示段 · 无工具 · 可能包含历史和工作目录",
      );
    case "system":
      return t(
        "/system outline task · Replace instructions with outline preset · no tools",
        "/system outline 任务 · 用提纲预设替换指令 · 无工具",
      );
    case "append":
      return t(
        "/append outline task · Add outline instructions · no tools",
        "/append outline 任务 · 追加提纲指令 · 无工具",
      );
    case "prompts":
      return t(
        "/prompts host task · Keep tool approvals with the host",
        "/prompts host 任务 · 工具审批交由主机处理",
      );
    case "delegate":
      return t(
        "/delegate general-purpose task · Review one background subagent. Additional model calls.",
        "/delegate general-purpose 任务 · 审批一个后台子代理，增加模型调用。",
      );
    case "language":
      return t(
        "/language Chinese or English · task · This turn only",
        "/language Chinese 或 English 加任务 · 只在本轮生效",
      );
    case "receipt":
      return t(
        "/receipt on task · Check the exact native input",
        "/receipt on 任务 · 核对原生接收内容",
      );
    case "use-model":
      return t(
        "/use-model current task · Apply the authorized model for this turn",
        "/use-model current 任务 · 本轮显式选择已授权的模型",
      );
    case "mode":
      return t(
        "/mode plan task · Plan with read requests and questions only",
        "/mode plan 任务 · 只可申请读取和提问",
      );
    case "native-archive":
      return t(
        "Archive this native history. A new message reopens it.",
        "归档当前原生历史。发送新消息会取消归档。",
      );
    case "native-unarchive":
      return t("Unarchive this native history.", "取消当前原生历史的归档。");
    case "native-title":
      return t(
        "/native-title title · Replace the native history title via SDK. Start with a letter or digit. Use 1–80 English letters, Chinese characters, digits, spaces, _ or -. No trailing spaces.",
        "/native-title 标题 · 通过 SDK 更改原生历史标题。首字符须为文字或数字。限 1–80 个中英文字、数字、空格、_ 或 -，末尾不能有空格。",
      );
    case "native-tag":
      return t(
        "/native-tag label · Up to 80 letters, digits, spaces, _ or -",
        "/native-tag 标签 · 最多 80 个中英文字、数字、空格、_ 或 -",
      );
    case "native-untag":
      return t(
        "Remove the current native history tag.",
        "移除当前原生历史标签。",
      );
    case "code-review":
      return t(
        "/code-review text snippet · Sends that line to a separate Claude review agent · Model call, no tools or files · 1–2000 ASCII or Chinese characters, start with a letter or digit, single spaces, no backticks or @",
        "/code-review text 片段 · 将这一行交给独立 Claude 审阅代理 · 调用模型，无工具和文件 · 1–2000 个 ASCII 或汉字，以字母、数字或汉字开头，单空格，不含反引号或 @",
      );
    case "rename":
      return t(
        "/rename title · Up to 80 letters, digits, spaces, _ or -",
        "/rename 名称 · 最多 80 个中英文字、数字、空格、_ 或 -",
      );
    case "color":
      return "/color red | blue | green | yellow | purple | orange | pink | cyan";
    case "recap":
      return t("One-line recap · Calls the model", "一行会话摘要 · 调用模型");
    case "list-agents":
      return t(
        "Check peers · Other sessions stay private",
        "检查可联系代理 · 其他会话内容保密",
      );
    case "goal":
      return t(
        "/goal status | clear | run condition · Run uses up to two model turns plus evaluation. No tools or saved native history.",
        "/goal status 查看、clear 移除、run 条件 · 最多两轮模型及评估，不使用工具，不写原生历史",
      );
    case "thinking":
      return t(
        "/thinking off task · Ask Claude Code to omit extended thinking this turn",
        "/thinking off 任务 · 请 Claude Code 本轮关闭扩展思考",
      );
    case "fetch":
      return info.fetchPage
        ? "/fetch " +
            info.fetchPage +
            t(
              " task · Review URL and prompt before the host contacts the site",
              " 任务 · 主机访问站点前核对网址和提问",
            )
        : enrollPage(t);
    case "monitor":
      return t(
        "/monitor shell task · Approve one host command, 1–300 s. Output may trigger model calls. Stop ends this turn.",
        "/monitor shell 任务 · 审批一条主机命令，1–300 秒。输出可能触发模型调用。停止会结束本轮。",
      );
    case "job":
      return t(
        "/job shell task · One background command with approval. Claude may call the model again when it ends.",
        "/job shell 任务 · 审批一条后台命令。结束时 Claude 可能再次调用模型。",
      );
    case "watch":
      return t(
        "/watch hooks task · Show native hook event names this turn",
        "/watch hooks 任务 · 显示本轮原生钩子事件名称",
      );
    case "mcp-read":
      return (
        t(
          "/mcp-read name · Display registered UI resource as text",
          "/mcp-read 名称 · 查看登记的 UI 资源文本",
        ) +
        " · " +
        mcp
          .filter((t) => t.resource)
          .map((t) => t.name)
          .join(", ")
      );
    case "mcp-reconnect":
      return (
        t(
          "/mcp-reconnect name · Reconnect service in this process",
          "/mcp-reconnect 名称 · 本进程重连服务",
        ) +
        " · " +
        mcp.map((t) => t.name).join(", ")
      );
    case "mcp-call":
      return (
        t(
          "/mcp-call name {} · Review JSON and call directly without a model",
          "/mcp-call 名称 {} · 核对 JSON，直接调用，不经过模型",
        ) +
        " · " +
        mcp.map((t) => t.name).join(", ")
      );
    case "mcp-tool":
      return (
        t(
          "Choose one tool, then enter a task · Each call requires approval",
          "选择一个工具后输入任务 · 每次调用均需审批",
        ) +
        " · " +
        mcp.map((t) => t.name).join(", ")
      );
    case "cron":
      return t(
        "Within 8 min UTC · minute hour * * * · recurring=false, durable=false · No prior history or native save · Interrupt to cancel",
        "8 分钟内 UTC 提醒 · 分 时 * * * · recurring=false、durable=false · 不读取或保存原生历史 · 中断可取消",
      );
    case "wake":
      return t(
        "One reminder · Ask for 60–480 seconds and a message · Timing is approximate · Interrupt to cancel",
        "单次提醒 · 写明 60 至 480 秒的延迟和内容 · 时间有偏差 · 中断可取消",
      );
    case "report":
      return t(
        "Review task · Only Read and ReportFindings · Approve each request separately",
        "审查任务 · 仅限 Read 和 ReportFindings · 逐次审批",
      );
    case "tools":
      return (
        t(
          "This turn · none or comma-separated names, then task · approval still required",
          "本轮 · none 或逗号分隔的工具名称，再输入任务 · 仍需审批",
        ) +
        " · WebSearch / ScheduleWakeup (60–480s) / Read,NotebookEdit / EnterPlanMode,ExitPlanMode / Glob,Grep,ListAgents,ReportFindings,TaskCreate,TaskGet,TaskList,TaskUpdate,ToolSearch (+ Task*),Read,Edit,Write,AskUserQuestion" +
        (shell ? ",Bash / Workflow" : "")
      );
    case "agent":
      return (
        t(
          "Main role for this turn · choose a name then enter the task",
          "本轮主代理 · 输入名称和任务",
        ) +
        " · " +
        info.agents.filter((v) => agents.includes(v)).join(", ") +
        t(" · Explore and Plan are read-only", " · Explore 和 Plan 只读")
      );
    case "style":
      return (
        t(
          "Style for this turn · choose a name then enter the task",
          "本轮风格 · 输入名称和任务",
        ) +
        " · " +
        info.styles.join(", ")
      );
    case "autocompact":
      return (
        t(
          "Auto-compact window for this turn · tokens then task",
          "本轮自动压缩窗口 · 输入令牌数和任务",
        ) +
        " · 100000–" +
        Math.min(1000000, info.limit)
      );
    case "json":
      return jsonHint(output, t);
    default:
      return "/" + mode;
  }
}

export function jsonHint(output: ReturnType<typeof turn>, t: Copy) {
  return output && "choice" in output && "outputFields" in output.choice
    ? t("Required JSON fields for this turn", "本轮必填 JSON 字段") +
        " · " +
        Object.keys(output.choice.outputFields).join(", ")
    : t(
        "Use /json count:integer,ok:boolean followed by your task. Types include string, integer, number and boolean.",
        "输入 /json count:integer,ok:boolean 后加空格和任务。类型可选 string、integer、number、boolean。",
      );
}
