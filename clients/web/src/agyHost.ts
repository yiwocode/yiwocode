import { record, text } from "./api";
import { check } from "./sessions";
import type { Copy } from "./Access";

function inventory(value: unknown) {
  if (value === null) return null;
  const { enabled, total } = record(value);
  check(
    typeof total === "number" &&
      Number.isInteger(total) &&
      total >= 0 &&
      total <= 65535 &&
      typeof enabled === "number" &&
      Number.isInteger(enabled) &&
      enabled >= 0 &&
      enabled <= total,
  );
  return { total, enabled };
}

export function agyHost(value: unknown) {
  const {
    daemonActive,
    plugins,
    mcp,
    hasAgents,
    quota,
    conversationListed,
    selectedAgent,
  } = record(value);
  check(
    (selectedAgent === undefined ||
      (hasAgents === true &&
        typeof selectedAgent === "string" &&
        /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(selectedAgent))) &&
      (conversationListed === null ||
        typeof conversationListed === "boolean") &&
      (daemonActive === null || typeof daemonActive === "boolean") &&
      (hasAgents === null || typeof hasAgents === "boolean"),
  );
  check(
    quota === null ||
      (Array.isArray(quota) && quota.length > 0 && quota.length <= 32),
  );
  const seen = new Set<string>();
  return {
    daemonActive,
    conversationListed,
    hasAgents,
    selectedAgent,
    plugins: inventory(plugins),
    mcp: inventory(mcp),
    quota: quota?.map((raw: unknown) => {
      const row = record(raw);
      const group = text(row.group),
        window = text(row.window),
        remaining = row.remaining;
      const key = group + "/" + window;
      check(
        group.trim() &&
          /^[a-zA-Z0-9 +.-]{1,64}$/u.test(group) &&
          /^[a-zA-Z0-9]{1,16}$/u.test(window) &&
          typeof remaining === "number" &&
          Number.isInteger(remaining) &&
          remaining >= 0 &&
          remaining <= 10000 &&
          !seen.has(key),
      );
      seen.add(key);
      return { group, window, remaining };
    }),
  };
}

export function agyRows(host: ReturnType<typeof agyHost>, t: Copy) {
  const unknown = t("Unknown", "未知");
  const count = (v: ReturnType<typeof inventory>) =>
    v
      ? t(
          `${v.enabled} of ${v.total} enabled`,
          `已启用 ${v.enabled}/${v.total}`,
        )
      : unknown;
  return [
    ...(host.quota?.map((v) =>
      t(
        `Quota remaining · ${v.group} · ${v.window} · ${v.remaining / 100}%`,
        `剩余额度 · ${v.group} · ${v.window} · ${v.remaining / 100}%`,
      ),
    ) ?? [t("Quota unknown · Check agy usage", "额度未知 · 请检查 agy usage")]),
    t("This conversation · First 100 entries", "当前会话 · 前 100 条") +
      " · " +
      (host.conversationListed === null
        ? unknown
        : host.conversationListed
          ? t("Listed", "已列出")
          : t("Not listed", "未列出")),
    t("Remote control daemon", "远程控制服务") +
      " · " +
      (host.daemonActive === null
        ? unknown
        : host.daemonActive
          ? t("Active", "运行中")
          : t("Inactive", "未运行")),
    "MCP · " + count(host.mcp),
    t("Plugins", "插件") + " · " + count(host.plugins),
    ...(host.selectedAgent
      ? [t("AGY agent", "AGY 角色") + " · " + host.selectedAgent]
      : []),
    t("Agent choices", "Agent 选项") +
      " · " +
      (host.hasAgents === null
        ? unknown
        : host.hasAgents
          ? t("Listed", "已列出")
          : t("None listed", "未列出")),
    t(
      "On the service host, check agy conversations list, agy agent, agy plugin list, agy mcp list or agy remote-control status. Check again here.",
      "在服务主机核对 agy conversations list、agy agent、agy plugin list、agy mcp list 或 agy remote-control status 后重新检查。",
    ),
    t(
      "The host manages agy server status, plugins, remote pairing and history maintenance. Check the exact conversation before changing it. This session uses a separate process.",
      "共享服务、插件、远程配对和历史维护由主机管理。用 agy server status 查看共享服务。修改历史前请核对会话。本会话使用独立进程。",
    ),
  ];
}
