import shortcuts from "../../../crates/protocol/src/native/shortcuts.json";
import { builtins } from "./claudeBuiltins";
import { guide } from "./claudeGuide";
import { settings } from "./claudeSettings";
import { fetchPage, skills, styles, validMcp } from "./structured";
import { record, text } from "./api";
import { check, nativeModel } from "./sessions";
import type { Copy } from "./Access";

function count(value: unknown, maximum: number) {
  check(
    typeof value === "number" &&
      Number.isInteger(value) &&
      value >= 0 &&
      value <= maximum,
  );
  return value;
}
function names(value: unknown, max: number, valid: (s: string) => boolean) {
  check(
    Array.isArray(value) &&
      value.length <= max &&
      value.every((v) => typeof v === "string" && valid(v)) &&
      new Set(value).size === value.length,
  );
  return value as string[];
}

export function claudeSession(value: unknown) {
  const data = record(value);
  const ctx = data.context === undefined ? undefined : record(data.context);
  if (ctx)
    check(
      Object.keys(ctx).length === 3 && typeof ctx.autoCompact === "boolean",
    );
  check(
    (data.projectGuide === undefined ||
      typeof data.projectGuide === "boolean") &&
      (data.fetchPage === undefined || fetchPage(data.fetchPage)) &&
      (data.thinkingOff === undefined ||
        typeof data.thinkingOff === "boolean") &&
      (data.historyProbe === undefined ||
        (data.historyProbe === true && data.resumed === true)) &&
      !(ctx && data.listing !== undefined) &&
      Object.keys(data).length ===
        (ctx || data.listing !== undefined ? 10 : 9) +
          (data.fetchPage === undefined ? 0 : 1) +
          (data.historyProbe === undefined ? 0 : 1) +
          (data.thinkingOff === undefined ? 0 : 1) +
          (data.projectGuide === undefined ? 0 : 1) +
          (data.sessionActions === undefined ? 0 : 1) +
          (data.builtinSkills === undefined ? 0 : 1) &&
      typeof data.forkPending === "boolean" &&
      !(data.resumed && data.forkPending) &&
      typeof data.resumed === "boolean",
  );
  const style = text(data.style);
  const available = names(data.styles, 5, (s) => styles.includes(s));
  check(available.includes(style));
  const level = text(data.appliedEffort);
  check(["low", "medium", "high", "xhigh", "max"].includes(level));
  const limit = ctx ? count(ctx.limit, 4294967295) : 1000000;
  check(limit > 0);
  const result = data.listing === undefined ? undefined : listing(data.listing);
  if (
    result?.kind === "history" ||
    result?.kind === "historyUnavailable" ||
    result?.kind === "records" ||
    result?.kind === "recordsUnavailable"
  )
    check(data.historyProbe === true);
  if (result?.kind === "config")
    check(
      Array.isArray(data.settings) &&
        result.groups.length === data.settings.length + 1,
    );
  return {
    listing: result,
    style,
    styles: available,
    projectGuide: data.projectGuide === true,
    builtinSkills:
      data.builtinSkills === undefined
        ? []
        : names(data.builtinSkills, skills.length, (s) => skills.includes(s)),
    sessionActions:
      data.sessionActions === undefined
        ? []
        : names(data.sessionActions, data.resumed ? 7 : 0, (s) =>
            [
              "rename",
              "goal",
              "color",
              "code-review",
              "recap",
              "list-agents",
              "clear",
            ].includes(s),
          ),
    thinkingOff: data.thinkingOff === true,
    level,
    limit,
    ...(fetchPage(data.fetchPage) ? { fetchPage: data.fetchPage } : {}),
    historyProbe: data.historyProbe === true,
    resumed: data.resumed,
    pending: data.forkPending,
    auto: ctx ? ctx.autoCompact === true : true,
    used: ctx ? count(ctx.used, 4294967295) : undefined,
    agents: names(data.agents, 64, (s) =>
      /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/.test(s),
    ),
    sources: names(data.settings, 5, (s) =>
      [
        "userSettings",
        "projectSettings",
        "localSettings",
        "policySettings",
        "flagSettings",
      ].includes(s),
    ),
    servers: count(data.mcpServers, 256),
    commands: count(data.commands, 2048),
  };
}

export function claudeRows(
  data: ReturnType<typeof claudeSession>,
  model: string,
  t: Copy,
  query = "",
) {
  const search = query.trim().toLowerCase();
  const notice =
    data.listing?.kind === "mcpDisabled" ||
    (data.listing?.kind === "mcp" && !data.listing.tools.length) ||
    ((data.listing?.kind === "cli" ||
      data.listing?.kind === "builtins" ||
      data.listing?.kind === "sdk") &&
      data.listing.state !== "verified")
      ? data.listing.kind
      : undefined;
  const rows = [
    ...listingRows(data.listing, t, data.sources),
    [
      "model",
      model + " · " + t("Session effort", "会话推理强度") + " " + data.level,
    ],
    [
      "context",
      (data.pending
        ? t("Branch prepared · send to save", "分支已准备 · 发送后保存")
        : data.resumed
          ? t("Resumed", "已恢复")
          : t("New session", "新会话")) +
        " · " +
        (data.used === undefined
          ? t("Use /context for token counts", "输入 /context 查看令牌数")
          : data.used + " / " + data.limit + " tokens"),
    ],
    [
      "context",
      data.used === undefined
        ? t(
            "Claude Code counts tokens at the configured endpoint.",
            "Claude Code 通过已配置的节点统计令牌。",
          )
        : t("Auto-compact", "自动压缩") +
          " · " +
          (data.auto ? t("On", "开") : t("Off", "关")),
    ],
    [
      "agents",
      t("Reported by Claude Code", "Claude Code 报告") +
        " · " +
        (data.agents.join(", ") || "0"),
    ],
    [
      "mcp",
      t("Servers in this connection", "当前连接的服务数") +
        " · " +
        data.servers,
    ],
    [
      "config",
      t("Style", "风格") + " · " + data.style + " · " + data.styles.join(", "),
    ],
    ...(
      [
        ["policySettings", t("Managed policy", "托管策略")],
        ["flagSettings", t("Launch", "本次启动")],
        ["localSettings", t("Project local", "项目本地")],
        ["projectSettings", t("Project", "项目")],
        ["userSettings", t("User", "用户")],
      ] as const
    ).map(
      ([name, title]) =>
        [
          "config",
          title +
            " · " +
            name +
            " · " +
            (data.sources.includes(name)
              ? t("reported", "已报告")
              : t("not reported", "未报告")),
        ] as const,
    ),
    [
      "config",
      t(
        "/language and /style apply once. Manage persistent settings on the host. Restricted mode can ignore them.",
        "/language 和 /style 只作用于本轮。持久设置由主机管理，受限模式可能忽略。",
      ),
    ],
    [
      "config",
      t("Native text commands", "原生文本命令") + " · " + data.commands,
    ],
    [
      "config",
      t(
        "Restricted mode. Use /host to check sign-in and /model to check the model.",
        "受限模式。用 /host 核对登录方式，用 /model 查看模型。",
      ),
    ],
    [
      "plugins",
      t(
        "Refresh plugins and check workspace manifests when enabled by the host.",
        "刷新插件，主机启用时检查工作区清单。",
      ),
    ],
  ] as const;
  const shown = rows.filter(
    ([name, value]) =>
      name === notice ||
      name.includes(search) ||
      value.toLowerCase().includes(search),
  );
  if (
    data.listing?.kind === "config" &&
    data.listing.layers?.state === "unavailable"
  ) {
    shown.unshift([
      "config",
      t(
        "File check unavailable · Check the files and SDK on the host, then retry.",
        "文件检查不可用 · 请在主机检查文件和 SDK 后重试。",
      ),
    ]);
  }
  return shown;
}

export const inspections = shortcuts.inspections;

export function lookupQuery(name: string) {
  return inspections.find((item) => item.name === name)?.query ?? "";
}

function versionLabel(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length <= 64 &&
    /^v?[0-9][0-9A-Za-z.+_-]*$/.test(value)
  );
}

function listing(value: unknown) {
  const row = record(value);
  const kind = text(row.kind);
  const size = Object.keys(row).length;
  const list = (v: unknown) =>
    names(v, 256, (s) => /^[A-Za-z0-9][A-Za-z0-9._:-]{0,95}$/.test(s));
  const n = (v: unknown) => count(v, 4294967295);
  switch (kind) {
    case "config": {
      check(
        size === (row.layers === undefined ? 2 : 3) &&
          Array.isArray(row.groups) &&
          row.groups.length >= 1 &&
          row.groups.length <= 6,
      );
      const projectGroup = (v: unknown) => {
        const group = record(v);
        check(Object.keys(group).length === 2);
        const fields = names(group.fields, settings.size, (key) =>
          settings.has(key),
        );
        check(fields.every((key, i) => !i || key > (fields[i - 1] ?? "")));
        return { fields, hidden: n(group.hidden) };
      };
      const groups = row.groups.map(projectGroup);
      if (row.layers === undefined)
        return { kind, groups, layers: undefined } as const;
      const layer = record(row.layers);
      if (layer.state === "unavailable") {
        check(Object.keys(layer).length === 1);
        return { kind, groups, layers: { state: "unavailable" } } as const;
      }
      check(
        layer.state === "read" &&
          Object.keys(layer).length === ("notReturned" in layer ? 7 : 6) &&
          Array.isArray(layer.groups) &&
          layer.groups.length === 4 &&
          typeof layer.filtered === "boolean" &&
          typeof layer.denied === "boolean",
      );
      const sources = layer.groups.map((v: unknown) =>
        v === null ? null : projectGroup(v),
      );
      let notReturned: string[][] | undefined;
      if ("notReturned" in layer) {
        check(
          Array.isArray(layer.notReturned) && layer.notReturned.length === 4,
        );
        notReturned = layer.notReturned.map((value: unknown, i: number) => {
          const { fields } = projectGroup({ fields: value, hidden: 0 });
          const source = sources[i];
          check(
            fields.every((name) => source && !source.fields.includes(name)),
          );
          return fields;
        });
      }
      return {
        kind,
        groups,
        layers: {
          state: "read",
          groups: sources,
          notReturned,
          effective: projectGroup(layer.effective),
          filtered: layer.filtered,
          denied: layer.denied,
          warnings: count(layer.warnings, 1024),
        },
      } as const;
    }
    case "permissions":
      check(size === 5 && typeof row.managed === "boolean");
      return {
        kind,
        ask: n(row.ask),
        deny: n(row.deny),
        allow: n(row.allow),
        managed: row.managed,
      } as const;
    case "hooks":
      check(size === 4 && typeof row.disabled === "boolean");
      return {
        kind,
        events: list(row.events),
        disabled: row.disabled,
        configured: n(row.configured),
      } as const;
    case "plugins": {
      const manifests = "manifests" in row ? record(row.manifests) : undefined;
      check(size === (manifests ? 5 : 4) && typeof row.held === "boolean");
      const status = (
        s: unknown,
      ): "passed" | "refused" | "absent" | "unavailable" => {
        check(
          s === "absent" ||
            s === "unavailable" ||
            s === "passed" ||
            s === "refused",
        );
        return s;
      };
      if (manifests) check(Object.keys(manifests).length === 2);
      return {
        kind,
        names: list(row.names),
        held: row.held,
        manifests: manifests
          ? {
              plugin: status(manifests.plugin),
              marketplace: status(manifests.marketplace),
            }
          : undefined,
        errors: n(row.errors),
      } as const;
    }
    case "mcpDisabled":
      check(size === 1);
      return { kind } as const;
    case "mcp": {
      const tools = row.tools;
      check(
        size === 2 &&
          Array.isArray(tools) &&
          tools.length <= 32 &&
          tools.every(validMcp) &&
          new Set(tools.map((t) => t.name)).size === tools.length,
      );
      return { kind, tools } as const;
    }
    case "usage": {
      const usd = text(row.usd);
      check(
        size === 6 &&
          typeof row.limits === "boolean" &&
          /^(0|[1-9][0-9]{0,11})([.][0-9]{1,12})?$/.test(usd),
      );
      return {
        kind,
        usd,
        apiMs: n(row.apiMs),
        added: n(row.added),
        removed: n(row.removed),
        limits: row.limits,
      } as const;
    }
    case "records": {
      const messages = count(row.messages, 4096),
        agents = count(row.agents, 32),
        children = count(row.children, 4096),
        replies = count(row.replies, 4096);
      check(
        ((size === 5 && !("branchPreview" in row)) ||
          (size === 6 &&
            (row.branchPreview === "verified" ||
              row.branchPreview === "unavailable"))) &&
          messages > 0 &&
          agents <= children &&
          (agents === 0) === (children === 0) &&
          replies <= children,
      );
      return {
        kind,
        messages,
        agents,
        children,
        replies,
        branchPreview: row.branchPreview,
      } as const;
    }
    case "recordsUnavailable":
      check(size === 1);
      return { kind } as const;
    case "history": {
      const users = count(row.users, 4096);
      const assistants = count(row.assistants, 4096);
      check(
        ((size === 5 && !("tagged" in row)) ||
          (size === 6 && typeof row.tagged === "boolean")) &&
          users + assistants > 0 &&
          users + assistants <= 4096 &&
          typeof row.archived === "boolean",
      );
      return {
        kind,
        users,
        assistants,
        agents: count(row.agents, 256),
        archived: row.archived,
        ...(typeof row.tagged === "boolean" ? { tagged: row.tagged } : {}),
      } as const;
    }
    case "historyUnavailable":
      check(size === 1);
      return { kind } as const;
    case "cost": {
      const usd = text(row.usd);
      check(
        size === 3 &&
          typeof row.uncertain === "boolean" &&
          /^(0|[1-9][0-9]{0,11})([.][0-9]{1,12})?$/.test(usd),
      );
      return { kind, usd, uncertain: row.uncertain } as const;
    }
    case "cli":
    case "builtins":
    case "sdk":
      if (kind === "sdk" && row.state === "verified" && row.controls === true) {
        if (size === 4 && row.launch === true)
          return {
            kind,
            state: row.state,
            controls: true,
            launch: true,
          } as const;
        check(size === 3);
        return { kind, state: row.state, controls: true } as const;
      }
      check(
        size === 2 &&
          (row.state === "verified" ||
            row.state === "disabled" ||
            row.state === "unavailable"),
      );
      return { kind, state: row.state } as const;
    case "host":
      check(
        ((size === 4 && !("help" in row)) ||
          (size === 5 &&
            (row.help === "verified" || row.help === "unavailable"))) &&
          (row.login === "environmentKey" || row.login === "token") &&
          row.restricted === true &&
          (row.version === null || versionLabel(row.version)),
      );
      return {
        kind,
        version: row.version,
        help: row.help,
        login: row.login,
      } as const;
    case "version":
      check(size === 2 && versionLabel(row.version));
      return { kind, version: row.version } as const;
    case "commands":
      check(size === 3);
      return {
        kind,
        names: list(row.names),
        hidden: count(row.hidden, 2048),
      } as const;
    case "models":
      check(size === 2);
      return {
        kind,
        names: names(row.names, 256, (name) => {
          const separator = name.includes(" → ") ? " → " : ":";
          const split = name.indexOf(separator);
          return (
            split > 0 &&
            nativeModel(name.slice(0, split)) &&
            nativeModel(name.slice(split + separator.length))
          );
        }),
      } as const;
    case "styles":
    case "skills":
      check(size === 2);
      return { kind, names: list(row.names) } as const;
    default:
      throw new Error("Unexpected inspection");
  }
}

function listingRows(
  data: ReturnType<typeof listing> | undefined,
  t: Copy,
  sources: string[],
) {
  const rows: [string, string][] = [];
  if (!data) return rows;
  const add = (s: string) => rows.push([data.kind, s]);
  switch (data.kind) {
    case "config":
      add(t("Inspection only · Values hidden", "本次检查 · 已隐藏设置值"));
      data.groups.forEach(({ fields, hidden }, i) => {
        const source = i ? sources[i - 1] : t("Effective", "生效");
        add(
          source +
            t(" · Fields ", " · 字段数 ") +
            fields.length +
            t(" · Omitted ", " · 已省略 ") +
            hidden,
        );
        for (const field of fields) add(source + " · " + field);
      });
      if (data.layers?.state === "read") {
        const layers = data.layers;
        add(
          t(
            "SDK file preview · Separate from active CLI permissions",
            "SDK 文件预览 · 与运行中的 CLI 权限分开显示",
          ),
        );
        add(
          layers.filtered
            ? t(
                "Escalating default mode filtered",
                "已过滤会放宽权限的默认模式",
              )
            : t("No default mode filtered", "默认模式未被过滤"),
        );
        add(
          layers.denied
            ? t(
                "Model name matches a denial · Check host policy",
                "模型名匹配禁止规则 · 请核对主机策略",
              )
            : t(
                "No model name match · Access unconfirmed",
                "模型名未匹配禁止规则 · 未确认访问权限",
              ),
        );
        add(t("Model check warnings · ", "模型检查警告 · ") + layers.warnings);
        const labels = [
          t("User", "用户"),
          t("Project", "项目"),
          t("Local", "项目本地"),
          t("Managed", "托管"),
          t("Merged", "合并"),
        ];
        [...layers.groups, layers.effective].forEach((group, i) => {
          const source = "SDK " + labels[i];
          if (group === null) {
            add(source + t(" · File absent", " · 文件不存在"));
            return;
          }
          add(
            source +
              t(" · Fields ", " · 字段数 ") +
              group.fields.length +
              t(" · Omitted ", " · 已省略 ") +
              group.hidden,
          );
          for (const field of group.fields) add(source + " · " + field);
          for (const field of layers.notReturned?.[i] ?? [])
            add(
              source +
                t(
                  " · Not returned under this name · ",
                  " · 未按此名称返回 · ",
                ) +
                field,
            );
        });
        if (layers.notReturned?.some((fields) => fields.length))
          add(
            t(
              "Check aliases and source restrictions on the host. Recheck after changes.",
              "请在主机核对别名和来源限制，更改后复查。",
            ),
          );
      }
      break;
    case "records":
      add(
        t(
          "Import verified in memory · No saved copy",
          "内存导入核对通过，未保存副本",
        ),
      );
      add(
        t("Conversation records ", "主会话记录 ") +
          data.messages +
          t(" · Subagents ", " · 子代理 ") +
          data.agents,
      );
      add(
        t("Subagent records ", "子代理记录 ") +
          data.children +
          t(" · Text replies ", " · 文字回复 ") +
          data.replies,
      );
      if (data.branchPreview === "verified")
        add(
          t(
            "Full and first-message copies verified and discarded in memory",
            "完整副本和首条消息副本均已在内存中核对并清除",
          ),
        );
      if (data.branchPreview === "unavailable")
        add(
          t(
            "Branch preview unavailable. Check the SDK and history on the host, then retry.",
            "无法预览分支。请在主机核对 SDK 和历史后重试。",
          ),
        );
      return rows;
    case "recordsUnavailable":
      return [
        [
          "records",
          t(
            "Check the SDK, history size and files on the host, then retry.",
            "请在主机核对 SDK、历史大小和文件后重试。",
          ),
        ],
      ];
    case "history":
      add(data.archived ? t("Archived", "已归档") : t("Active", "未归档"));
      add(
        t("User records ", "用户记录 ") +
          data.users +
          t(" · Assistant records ", " · 助手记录 ") +
          data.assistants,
      );
      add(t("Subagent histories ", "子代理历史 ") + data.agents);
      add(
        t(
          "/records verifies copies in memory without saving them",
          "/records 在内存中核对副本，不保存副本",
        ),
      );
      if (data.tagged !== undefined) {
        add(
          t(
            "/native-title title to rename via SDK",
            "/native-title 标题 通过 SDK 更改原生历史标题",
          ),
        );
        add(
          data.archived
            ? t("/native-unarchive to reopen", "/native-unarchive 取消原生归档")
            : t(
                "/native-archive marks this history until the next message",
                "/native-archive 归档原生历史，发消息后自动取消",
              ),
        );
        add(
          data.tagged
            ? t(
                "Tagged · /native-untag to remove",
                "已有标签 · /native-untag 清除",
              )
            : t(
                "No tag · /native-tag label to add",
                "无标签 · /native-tag 标签名 添加",
              ),
        );
      }
      return rows;
    case "historyUnavailable":
      return [
        [
          "history",
          t(
            "Check SDK and the bound history on the host, then retry.",
            "请在主机核对 SDK 和绑定的历史后重试。",
          ),
        ],
      ];
    case "cost":
      add(
        t("Native estimate USD ", "原生估算 USD ") +
          data.usd +
          t(" · May exclude earlier processes", " · 可能不含先前进程"),
      );
      if (data.uncertain)
        add(
          t(
            "Unknown model pricing · Estimate may be inaccurate",
            "模型定价未知 · 估算可能不准",
          ),
        );
      break;
    case "cli":
      if (data.state === "disabled")
        add(
          t(
            "Disabled · Ask the host to enable offline SDK checks",
            "未开启 · 请主机管理员开启离线 SDK 检查",
          ),
        );
      else if (data.state === "unavailable")
        add(
          t(
            "Unavailable · Check CLI, SDK and Linux isolation, then recheck",
            "未能核实 · 核对 CLI、SDK 和 Linux 隔离环境后重查",
          ),
        );
      else {
        add(
          t(
            "Claude Code · Offline samples only · No host changes",
            "Claude Code · 仅检查离线样例 · 未改动主机",
          ),
        );
        add(
          t(
            "auth status · Temporary account signed out · agents list empty",
            "auth status · 临时环境未登录 · agents 列表为空",
          ),
        );
        add(
          t(
            "auto-mode config matches defaults in this blank profile",
            "空白配置中 auto-mode config 与 defaults 一致",
          ),
        );
        add(
          t(
            "mcp add · Local test connected · Duplicate refused",
            "mcp add · 本地样例已连接 · 拒绝重复添加",
          ),
        );
        add(
          t(
            "mcp add-json · Project pending approval · User trust needed",
            "mcp add-json · 项目等待审批 · 用户配置需信任目录",
          ),
        );
        add(
          t(
            "mcp get and list checked · mcp remove verified for all three",
            "已核对 mcp get 和 list · 三种作用域均核实 mcp remove",
          ),
        );
        add(
          t(
            "Local marketplace added, listed and refreshed",
            "本地 marketplace 已添加、列出并刷新",
          ),
        );
        add(
          t(
            "Plugin installed · Details read · Disabled and re-enabled",
            "样例插件已安装、读取详情、停用并重新启用",
          ),
        );
        add(
          t(
            "Version 1.0.0 → 1.0.1 · Verified uninstall and registry removal",
            "版本 1.0.0 → 1.0.1 · 确认已卸载并移除市场",
          ),
        );
        add(
          t(
            "plugin init · Manifest validated · plugin eval files created",
            "plugin init · 已校验清单 · 已创建 plugin eval 文件",
          ),
        );
      }
      return rows;
    case "builtins":
      for (const row of builtins(data.state, t)) add(row);
      return rows;
    case "sdk":
      if (data.state === "disabled")
        add(
          t(
            "Disabled · Ask the host operator to enable the offline SDK check",
            "未开启 · 请联系主机管理员开启离线 SDK 检查",
          ),
        );
      else if (data.state === "unavailable")
        add(
          t(
            "Check SDK, Node and Linux isolation on the host, then retry",
            "请核对主机的 SDK、Node 和 Linux 隔离环境后重试",
          ),
        );
      else {
        add(
          t(
            "Verified offline · SDK and Claude Code",
            "离线核对通过 · SDK 和 Claude Code",
          ),
        );
        add(
          t(
            "Temporary files only · No host changes or model request",
            "仅用临时文件 · 未更改主机或请求模型",
          ),
        );
        if ("controls" in data && data.controls) {
          add(
            t(
              "Restricted CLI · set_has_subscribers acknowledged on and off",
              "受限 CLI · set_has_subscribers 已确认开启与关闭",
            ),
          );
          add(
            t(
              "cancel_async_message · No match for an absent message",
              "cancel_async_message · 未找到指定的消息，未取消任何内容",
            ),
          );
          add(
            t(
              "rename_session · Temporary title changed, other session refused",
              "rename_session · 临时标题已更改，其他会话请求被拒绝",
            ),
          );
          add(
            t(
              "set_color · Control unsupported here, use /color after a reply if listed",
              "set_color · 当前模式不支持该控制，收到回复后若有 /color 可使用",
            ),
          );
        }
        if ("launch" in data && data.launch) {
          add(
            t(
              "argv and initialize · Temporary plugin and style verified",
              "argv 和 initialize · 已核实临时插件与样式",
            ),
          );
          add(
            t(
              "Local agent listed · No model call",
              "已列出本地代理 · 未调用模型",
            ),
          );
          add(
            t(
              "External MCP ignored in safe mode on both launches",
              "两种启动方式下安全模式都忽略了外部 MCP 配置",
            ),
          );
          add(
            t(
              "supportedDialogKinds rejected without a handler",
              "缺少处理器时拒绝 supportedDialogKinds",
            ),
          );
          add(
            t(
              "abortController · Both idle processes exited",
              "abortController · 两个空闲进程均已退出",
            ),
          );
        }
        add(
          t(
            "Started a query and claimed a prewarmed process",
            "已启动查询并接管预热进程",
          ),
        );
        add(
          t(
            "Read models, commands and agents without account credentials",
            "未使用账号凭据，已读取模型、命令和角色",
          ),
        );
        add(t("Reloaded styles, plugins and skills", "已刷新样式、插件和技能"));
        add(
          t(
            "Switched to Sonnet and plan mode · Checked context usage",
            "已切换到 Sonnet 和计划模式，并检查上下文用量",
          ),
        );
        add(
          t(
            "Read a temporary file and submitted its read state",
            "已读取临时文件并提交读取状态",
          ),
        );
        add(
          t(
            "MCP · Registered one SDK tool without calling it",
            "MCP · 已注册一个 SDK 工具，未调用",
          ),
        );
        add(
          t(
            "MCP · Disabled, restored and removed the temporary server",
            "MCP · 已停用、恢复并移除临时服务",
          ),
        );
        add(
          t(
            "Local · Saved Concise and verified it at the next startup",
            "本地 · 已保存 Concise 并在下次启动时核对",
          ),
        );
        add(
          t(
            "Local · Refused a language write and kept the style",
            "本地 · 已拒绝语言写入，样式保持不变",
          ),
        );
        add(
          t(
            "User · Saved medium effort for the selected model",
            "用户 · 已为所选模型保存中等推理强度",
          ),
        );
        add(
          t(
            "Project · Recorded refusal to load outside instructions",
            "项目 · 已记录拒绝加载外部指令",
          ),
        );
        add(
          t(
            "No model usage · No matching task or queued input",
            "无模型用量 · 无匹配任务或排队输入",
          ),
        );
        add(
          t(
            "File rewind disabled in this temporary query",
            "临时查询未启用文件回退",
          ),
        );
        add(
          t(
            "SDK server · Resource reads and reconnect refused",
            "SDK 服务 · 已拒绝资源读取和重连",
          ),
        );
        add(
          t(
            "Inspect the actual host settings separately with /config",
            "请用 /config 单独检查主机实际设置",
          ),
        );
      }
      return rows;
    case "host":
      add(data.version ? "Claude Code " + data.version : "Claude Code");
      add(
        t(
          data.login === "token"
            ? "Restricted · Token login detected. Model access untested."
            : "Restricted · Environment key detected. Model access untested.",
          data.login === "token"
            ? "受限模式 · 已检测到令牌登录，未测试模型访问。"
            : "受限模式 · 已检测到环境密钥，未测试模型访问。",
        ),
      );
      add(
        t(
          "On the server host, check claude auth status and claude --version.",
          "在服务主机检查 claude auth status 和 claude --version。",
        ),
      );
      add(
        t(
          "Keep credentials on the host. After a service restart, start a new session.",
          "凭据留在主机。服务重启后请新建会话。",
        ),
      );
      add(
        t(
          "Installation and program trust need host approval. See claude install --help.",
          "安装与程序信任需要主机授权。请查看 claude install --help。",
        ),
      );
      add(
        t(
          "For settings, check /config, /permissions and /hooks. Host policy applies.",
          "通过 /config、/permissions、/hooks 核对设置。主机策略始终生效。",
        ),
      );
      add(
        t(
          "Use claude plugin list on the host. /plugins checks the restricted process and enrolled manifests.",
          "在主机运行 claude plugin list。/plugins 检查受限进程和获准的清单。",
        ),
      );
      add(
        t(
          "Use claude mcp --help on the host. Only enrolled services appear in /mcp.",
          "在主机查看 claude mcp --help。/mcp 仅检查已登记服务。",
        ),
      );
      add(
        t(
          "Host background sessions and logs stay separate. See claude agents --help.",
          "主机后台会话及日志独立管理。请查看 claude agents --help。",
        ),
      );
      add(
        t(
          "Check /host again for version and sign-in. Verify host-only changes there.",
          "再次用 /host 核对版本与登录。主机专属变更请在主机复核。",
        ),
      );
      if (data.help === "verified") {
        add(
          t(
            "Verified help · On the host, inspect a topic with --help. Flags are references only. Use a trusted directory and obtain authorization before making changes.",
            "帮助已核实 · 在主机用 --help 查看用法。选项仅供查阅，变更前请确认目录可信并取得授权。",
          ),
        );
        for (const row of guide) add(row);
      } else if (data.help === "unavailable")
        add(
          t(
            "Help could not be verified. Check the CLI and host isolation, then retry.",
            "无法核实帮助。请检查 CLI 和主机隔离环境后重试。",
          ),
        );
      break;
    case "version":
      add(
        "Claude Code " +
          data.version +
          t(" · Native control verified", " · 原生控制接口已核实"),
      );
      break;
    case "commands":
      add(
        t("Built-ins", "内置命令") +
          " · " +
          data.names.length +
          t(" · Hidden ", " · 隐藏 ") +
          data.hidden,
      );
      add(
        t(
          "Inspection only. Use the composer menu for integrated actions.",
          "仅供查看。已接入的操作见输入菜单。",
        ),
      );
      for (const name of data.names) {
        const notice = shortcuts.notices.find((entry) => entry.name === name);
        add(notice ? name + " · " + t(notice.en, notice.zh) : name);
      }
      break;
    case "mcpDisabled":
      add(
        t(
          "Disabled by Claude Code. Ask the host operator to enable the service and check /mcp again.",
          "Claude Code 已停用服务。请主机管理员启用后用 /mcp 复查。",
        ),
      );
      break;
    case "mcp":
      add(
        data.tools.length
          ? t(
              "/mcp-tool name task · /mcp-call name {} after chat · Each call requires approval",
              "/mcp-tool 名称 任务 · 对话后可用 /mcp-call 名称 {} · 每次调用均需审批",
            )
          : t(
              "No tools. Ask the server operator to check YIWOCODE_CLAUDE_MCP.",
              "无工具。请服务管理员核对 YIWOCODE_CLAUDE_MCP。",
            ),
      );
      for (const tool of data.tools) {
        add(tool.name);
        if (tool.resource)
          add("/mcp-read " + tool.name + " · " + tool.resource);
      }
      break;
    case "usage":
      add(
        t(
          "Native check · May exclude earlier processes",
          "原生检查 · 可能不含先前进程",
        ),
      );
      add(
        t("Estimate USD ", "估算 USD ") +
          data.usd +
          " · API " +
          data.apiMs +
          " ms · " +
          t("Lines", "行数") +
          " +" +
          data.added +
          " −" +
          data.removed,
      );
      add(
        data.limits
          ? t("Check limits on host", "请在主机查看限额")
          : t("Rate limits unavailable", "限额不可用"),
      );
      break;
    case "models":
    case "styles":
      add(
        data.kind === "models"
          ? t(
              "Native aliases · /model shows the authorized binding",
              "原生别名 · 用 /model 查看已授权的绑定",
            )
          : t(
              "Restricted refresh · /style selects for one turn",
              "受限刷新 · 用 /style 选择本轮风格",
            ),
      );
      for (const name of data.names) add(name);
      break;
    case "permissions":
      add(
        t("Ask", "询问") +
          " " +
          data.ask +
          " · " +
          t("Deny", "拒绝") +
          " " +
          data.deny +
          " · " +
          t("Allow", "允许") +
          " " +
          data.allow,
      );
      if (data.managed) add(t("Managed rules only", "仅托管规则"));
      add(
        t(
          "Counts describe host rules. Each tool still needs permission.",
          "以上为主机规则数量。每次工具调用仍需授权。",
        ),
      );
      break;
    case "hooks":
      add(t("Configured hooks", "已配置钩子") + " · " + data.configured);
      if (data.disabled) add(t("All hooks disabled", "钩子全部禁用"));
      add(t("Known events", "已知事件") + " · " + data.events.length);
      for (const event of data.events) add(event);
      break;
    case "plugins":
      add(
        data.held
          ? t(
              "Refresh held to protect the prompt cache",
              "为保护提示缓存暂缓刷新",
            )
          : t(
              "Restricted check only · no session change",
              "仅限受限检查 · 会话未改变",
            ),
      );
      add(
        t("Reported plugins", "报告的插件") +
          " · " +
          data.names.length +
          " · " +
          t("Errors", "错误") +
          " " +
          data.errors,
      );
      if (data.manifests) {
        add(
          t(
            "Isolated copies · Referenced files omitted, which can cause errors. No installation or activation.",
            "隔离副本 · 未包含引用文件，可能因此报错。不安装或启用。",
          ),
        );
        const labels = {
          absent: t("File absent", "文件不存在"),
          unavailable: t("Check unavailable", "检查不可用"),
          passed: t("Passed", "通过"),
          refused: t("Copy has errors or warnings", "副本有错误或警告"),
        };
        add("plugin.json · " + labels[data.manifests.plugin]);
        add("marketplace.json · " + labels[data.manifests.marketplace]);
        add(
          t(
            "On the host use claude plugin validate --strict <path> for the .claude-plugin file. Then check here again.",
            "在主机对 .claude-plugin 下的文件运行 claude plugin validate --strict <路径>。然后在此复查。",
          ),
        );
      }
      for (const name of data.names) add(name);
      break;
    case "skills":
      add(
        t("Skills in this restricted check", "本次受限检查中的技能") +
          " · " +
          data.names.length,
      );
      for (const name of data.names) add(name);
  }
  rows.unshift([
    data.kind,
    t(
      "Check settings and policy in Claude Code on the host, then check again here.",
      "请在主机上的 Claude Code 核对设置和策略，然后在此复查。",
    ),
  ]);
  return rows;
}
