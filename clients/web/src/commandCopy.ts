import { codexCommands } from "./structured";
import type { Copy } from "./Access";
import { inspections } from "./claudeSession";

const labels = new Map<string, readonly [string, string]>([
  [
    "cli",
    [
      "Offline CLI check · Temporary MCP and plugin operations",
      "离线 CLI 检查 · 临时 MCP 和插件操作",
    ],
  ],
  [
    "builtins",
    [
      "Claude · Offline tools, skills and startup lists",
      "Claude · 离线工具、技能和启动清单",
    ],
  ],
  [
    "sdk",
    [
      "Offline SDK check · Disposable settings and tools",
      "离线 SDK 检查 · 仅用临时设置和工具",
    ],
  ],
  ["host", ["Host status, setup and CLI help", "主机状态、设置与 CLI 帮助"]],
  ["status", ["Check capabilities", "查看会话能力"]],
  ["mcp", ["Connect configured MCP service", "连接已配置的 MCP 服务"]],
  [
    "plugins",
    [
      "Refresh plugins and check enrolled manifests",
      "刷新插件并检查已登记的清单",
    ],
  ],
  ["skills", ["Refresh skills in an isolated check", "在独立检查中刷新技能"]],
  [
    "clear",
    ["Clear context in a new private session", "清空上下文并新建私有会话"],
  ],
  ["clone", ["Copy private history", "复制私有历史"]],
  ["fork", ["New private branch", "新建私有分支"]],
  ["model", ["Choose a model for this turn", "选择本轮模型"]],
  ["effort", ["Set effort for this turn", "设置本轮推理强度"]],
  [
    "read-state",
    ["Reuse verified Read for editing", "复用已核实的读取进行编辑"],
  ],
  ["root", ["Register project directory for this turn", "本轮登记项目子目录"]],
  ["recap", ["Recap · Calls the model", "会话摘要 · 调用模型"]],
  ["list-agents", ["Check peer status", "查看可联系代理状态"]],
  ["init", ["Create or update CLAUDE.md", "创建或更新 CLAUDE.md"]],
  ["skill", ["Built-in skill · name and task", "内置技能 · 名称和任务"]],
  ["suggest", ["Next prompt suggestions · on or off", "输入建议 · on 或 off"]],
  ["deny-tools", ["Disallow tools · names and task", "禁用工具 · 名称和任务"]],
  ["checkpoint", ["Back up files · on task", "备份文件 · on 任务"]],
  ["rewind", ["Preview file restore · latest", "预览文件恢复 · latest"]],
  [
    "budget",
    [
      "USD millionths · estimate checked after response, may exceed · no tools",
      "百万分之一美元 · 回复后按估算检查，可能超额 · 无工具",
    ],
  ],
  ["bare", ["Minimal startup for this turn", "本轮精简启动"]],
  ["dynamic", ["Exclude dynamic prompt sections", "排除动态提示段"]],
  [
    "system",
    [
      "Replace instructions with outline preset · no tools",
      "用提纲预设替换指令 · 无工具",
    ],
  ],
  ["append", ["Add outline instructions · no tools", "追加提纲指令 · 无工具"]],
  ["prompts", ["Keep tool approvals with the host", "工具审批交由主机处理"]],
  [
    "delegate",
    [
      "Background subagent · general-purpose task",
      "后台子代理 · general-purpose 任务",
    ],
  ],
  [
    "language",
    ["Reply language · Chinese or English", "回复语言 · Chinese 或 English"],
  ],
  ["receipt", ["Verify native input · on task", "核对原生输入 · on 任务"]],
  [
    "use-model",
    [
      "Select authorized model · current task",
      "选择已授权的模型 · current 任务",
    ],
  ],
  ["mode", ["Read-only planning · plan task", "只读规划 · plan 任务"]],
  [
    "native-archive",
    [
      "Archive native history until the next message",
      "归档原生历史，发消息后自动取消",
    ],
  ],
  ["native-unarchive", ["Unarchive native history", "取消原生历史归档"]],
  [
    "native-title",
    ["Rename native history via SDK", "通过 SDK 更改原生历史标题"],
  ],
  ["native-tag", ["Tag native history", "添加原生历史标签"]],
  [
    "records",
    [
      "Verify native records in memory · No saved copy",
      "在内存中核对原生记录，不保存副本",
    ],
  ],
  ["native-untag", ["Remove native history tag", "清除原生历史标签"]],
  [
    "code-review",
    [
      "Claude · Review inline text via a separate agent",
      "Claude · 由独立代理审阅单行文本",
    ],
  ],
  [
    "export",
    ["Save branch text · html or jsonl", "保存分支文本 · html 或 jsonl"],
  ],
  [
    "bug-summary",
    ["Private bug summary · uses current model", "私有故障摘要 · 使用当前模型"],
  ],
  [
    "extension",
    ["Host commands · list or /name args", "主机扩展命令 · list 或 /名称 参数"],
  ],
  ["bash", ["Workspace shell · approval required", "工作区命令 · 需审批"]],
  ["rename", ["Session title", "会话名称"]],
  ["color", ["Session color", "会话颜色"]],
  ["goal", ["Goal · status, clear or run", "查看、清除或运行目标"]],
  ["thinking", ["Thinking budget · off task", "思考预算 · off 任务"]],
  ["fetch", ["Read a registered public page", "读取主机登记的公开网页"]],
  ["monitor", ["Monitor a command · shell task", "监控命令 · shell 任务"]],
  ["job", ["Background command · shell task", "后台命令 · shell 任务"]],
  ["watch", ["Hook events · hooks task", "钩子事件 · hooks 任务"]],
  ["mcp-read", ["Read UI resource · name", "读取 UI 资源 · 名称"]],
  ["mcp-reconnect", ["Reconnect service · name", "重连服务 · 名称"]],
  [
    "mcp-call",
    ["Direct MCP call · name and JSON", "MCP 直接调用 · 名称和 JSON"],
  ],
  ["mcp-tool", ["Select MCP tool · task", "选择 MCP 工具 · 任务"]],
  [
    "report",
    [
      "Review code · Read and ReportFindings",
      "代码审查 · Read 和 ReportFindings",
    ],
  ],
  ["cron", ["One UTC reminder · Isolated turn", "单次 UTC 提醒 · 独立轮次"]],
  [
    "wake",
    ["One reminder in this turn · 60–480s", "本轮单次提醒 · 60 至 480 秒"],
  ],
  ["tools", ["Select tools · names and task", "选择工具 · 名称和任务"]],
  ["style", ["Style · task", "风格 · 任务"]],
  ["autocompact", ["Context window · task", "上下文窗口 · 任务"]],
  ["agent", ["Main role · task", "主代理 · 任务"]],
  ["json", ["JSON fields · task", "JSON 字段 · 任务"]],
  ["subagent", ["Delegate · task required", "委派 · 需输入任务"]],
]);

export function describeCommand(
  name: string,
  draft: string,
  t: Copy,
  codexHas?: (feature: string) => boolean,
  provider?: string,
) {
  if (provider === "grok" && name === "tools")
    return t("Grok · one tool and task", "Grok · 单个工具和任务");
  if (codexHas) {
    const routes = codexCommands.filter(
      (e) => e.name === name && codexHas(e.feature),
    );
    if (routes.length)
      return routes.map((e) => t(e.hint.en, e.hint.zh)).join(" · ");
  }
  if (name === "tree")
    return t("Session tree and current entry", "会话树与当前位置");
  const label = labels.get(name);
  if (label) return t(...label);
  if (inspections.some((item) => item.name === name))
    return t("Inspect session", "查看会话设置");
  if (name === "compact")
    return draft.trim() === "/compact"
      ? t("Run compaction", "执行压缩")
      : t("Compact context", "压缩上下文");
  return name;
}
