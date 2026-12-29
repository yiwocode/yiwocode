import { msg } from "./i18n";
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
  const unknown = msg(t, "menucommands.unknown");
  const count = (v: ReturnType<typeof inventory>) =>
    v
      ? msg(t, "agyhost.enabledoftotalenabled", {
          enabled: v.enabled,
          total: v.total,
        })
      : unknown;
  return [
    ...(host.quota?.map((v) =>
      msg(t, "agyhost.Quotaremaininggroupwindowpercent", {
        group: v.group,
        window: v.window,
        percent: v.remaining / 100,
      }),
    ) ?? [msg(t, "agyhost.quotaUnknownCheckAgyUsage")]),
    msg(t, "agyhost.thisConversationFirst100Entries") +
      " · " +
      (host.conversationListed === null
        ? unknown
        : host.conversationListed
          ? msg(t, "agyhost.listed")
          : msg(t, "agyhost.notListed")),
    msg(t, "agyhost.remoteControlDaemon") +
      " · " +
      (host.daemonActive === null
        ? unknown
        : host.daemonActive
          ? msg(t, "agyhost.active")
          : msg(t, "agyhost.inactive")),
    "MCP · " + count(host.mcp),
    msg(t, "models.plugins") + " · " + count(host.plugins),
    ...(host.selectedAgent
      ? [msg(t, "models.agyAgent") + " · " + host.selectedAgent]
      : []),
    msg(t, "agyhost.agentChoices") +
      " · " +
      (host.hasAgents === null
        ? unknown
        : host.hasAgents
          ? msg(t, "agyhost.listed")
          : msg(t, "agyhost.noneListed")),
    msg(t, "agyhost.onTheServiceHostCheckAgyConversations"),
    msg(t, "agyhost.theHostManagesAgyServerStatusPlugins"),
  ];
}
