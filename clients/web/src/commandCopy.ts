import { msg } from "./i18n";
import { codexCommands } from "./structured";
import type { Copy } from "./Access";
import { inspections } from "./claudeSession";

const labels = new Map<
  string,
  Extract<import("./i18n").Message, `command.${string}`>
>([
  ["cli", "command.cli"] as const,
  ["builtins", "command.builtins"] as const,
  ["sdk", "command.sdk"] as const,
  ["host", "command.host"] as const,
  ["status", "command.status"] as const,
  ["mcp", "command.mcp"] as const,
  ["plugins", "command.plugins"] as const,
  ["skills", "command.skills"] as const,
  ["clear", "command.clear"] as const,
  ["clone", "command.clone"] as const,
  ["fork", "command.fork"] as const,
  ["model", "command.model"] as const,
  ["effort", "command.effort"] as const,
  ["read-state", "command.read-state"] as const,
  ["root", "command.root"] as const,
  ["recap", "command.recap"] as const,
  ["list-agents", "command.list-agents"] as const,
  ["init", "command.init"] as const,
  ["skill", "command.skill"] as const,
  ["suggest", "command.suggest"] as const,
  ["deny-tools", "command.deny-tools"] as const,
  ["checkpoint", "command.checkpoint"] as const,
  ["rewind", "command.rewind"] as const,
  ["budget", "command.budget"] as const,
  ["bare", "command.bare"] as const,
  ["dynamic", "command.dynamic"] as const,
  ["system", "command.system"] as const,
  ["append", "command.append"] as const,
  ["prompts", "command.prompts"] as const,
  ["delegate", "command.delegate"] as const,
  ["language", "command.language"] as const,
  ["receipt", "command.receipt"] as const,
  ["use-model", "command.use-model"] as const,
  ["mode", "command.mode"] as const,
  ["native-archive", "command.native-archive"] as const,
  ["native-unarchive", "command.native-unarchive"] as const,
  ["native-title", "command.native-title"] as const,
  ["native-tag", "command.native-tag"] as const,
  ["records", "command.records"] as const,
  ["native-untag", "command.native-untag"] as const,
  ["code-review", "command.code-review"] as const,
  ["export", "command.export"] as const,
  ["bug-summary", "command.bug-summary"] as const,
  ["extension", "command.extension"] as const,
  ["bash", "command.bash"] as const,
  ["rename", "command.rename"] as const,
  ["color", "command.color"] as const,
  ["goal", "command.goal"] as const,
  ["thinking", "command.thinking"] as const,
  ["fetch", "command.fetch"] as const,
  ["monitor", "command.monitor"] as const,
  ["job", "command.job"] as const,
  ["watch", "command.watch"] as const,
  ["mcp-read", "command.mcp-read"] as const,
  ["mcp-reconnect", "command.mcp-reconnect"] as const,
  ["mcp-call", "command.mcp-call"] as const,
  ["mcp-tool", "command.mcp-tool"] as const,
  ["report", "command.report"] as const,
  ["cron", "command.cron"] as const,
  ["wake", "command.wake"] as const,
  ["tools", "command.tools"] as const,
  ["style", "command.style"] as const,
  ["autocompact", "command.autocompact"] as const,
  ["agent", "command.agent"] as const,
  ["json", "command.json"] as const,
  ["subagent", "command.subagent"] as const,
]);

export function describeCommand(
  name: string,
  draft: string,
  t: Copy,
  codexHas?: (feature: string) => boolean,
  provider?: string,
) {
  if (provider === "grok" && name === "tools")
    return msg(t, "commandcopy.grokOneToolAndTask");
  if (codexHas) {
    const routes = codexCommands.filter(
      (e) => e.name === name && codexHas(e.feature),
    );
    if (routes.length)
      return routes.map((e) => t(e.hint.en, e.hint.zh)).join(" · ");
  }
  if (name === "tree") return msg(t, "commandcopy.sessionTreeAndCurrentEntry");
  const label = labels.get(name);
  if (label) return msg(t, label);
  if (inspections.some((item) => item.name === name))
    return msg(t, "commandcopy.inspectSession");
  if (name === "compact")
    return draft.trim() === "/compact"
      ? msg(t, "commandcopy.runCompaction")
      : msg(t, "pane.compactContext");
  return name;
}
