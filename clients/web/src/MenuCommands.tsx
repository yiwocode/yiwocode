import type { Availability } from "./Capabilities";
import type { Provider } from "./native";
import {
  choices,
  piCommands,
  piPart,
  turn,
  codexCommands,
  codexArgument,
  textOnlyCommand,
} from "./structured";
import { content, type Action } from "./commands";
import { claudeRows, inspections } from "./claudeSession";
import { agyRows } from "./agyHost";
import { treeRows } from "./sessionTree";
import { delegation } from "./slash";
import { matchesResource } from "./promptResource";
import { useText } from "./UI";
import type { Conversation } from "./useConversation";

export function offered(agent: Provider, live?: Availability) {
  const names = new Set(["new", "model", "files", "diff", "settings"]);
  if (!live) return names;
  names.add("status");
  const { report, has } = live;
  if (!report || report.status !== "ready" || report.state !== "idle")
    return names;
  const pi = agent === "pi" || agent === "rpi";
  const claude = agent === "claude" && report.claude?.resumed;
  if (pi && report.tree && has("session.clone")) names.add("clone");
  if (
    has("session.fork") &&
    (agent === "codex" ||
      agent === "grok" ||
      claude ||
      (pi &&
        report.tree?.nodes.some((n) =>
          agent === "rpi" ? n.canFork : n.kind === "assistant",
        )))
  ) {
    names.add("fork");
    if (
      claude &&
      has("display.clear") &&
      report.claude?.sessionActions.includes("clear")
    )
      names.add("clear");
  }
  if (has("session.compact.start")) names.add("compact");
  if ((agent === "pi" || agent === "codex") && has("agent.delegate"))
    names.add("subagent");
  if (agent === "pi" || agent === "rpi") {
    for (const item of piCommands) {
      if (
        !has(item.feature) ||
        (item.kind === "tree" && !report.tree) ||
        (item.kind === "resource" &&
          !report.resources?.some((r) => r.kind === item.name))
      )
        continue;
      names.add(item.name);
    }
  }
  if (agent === "codex") {
    for (const item of codexCommands)
      if (has(item.feature)) names.add(item.name);
  }
  if (agent === "grok" || agent === "agy") {
    if (has("permission.mode")) names.add("mode");
    if (has("output.structured")) names.add("json");
    if (agent === "grok" && has("tools.select")) names.add("tools");
    if (agent === "grok" && has("prompt.append")) names.add("append");
  }
  const info = report.claude;
  if (agent === "claude" && info) {
    for (const { name, feature } of inspections)
      if (
        name === "history" || name === "records"
          ? info.historyProbe
          : has(feature)
      )
        names.add(name);
    for (const { name, feature, gate } of choices) {
      if (!has(feature)) continue;
      if (
        gate === "available" ||
        (gate === "title" && has("session.metadata.update")) ||
        (gate === "guide" && info.projectGuide) ||
        (gate === "session" && info.sessionActions.includes(name)) ||
        (gate === "resumed" && info.resumed) ||
        ((gate === "tagged" || gate === "untagged") &&
          info.listing?.kind === "history" &&
          info.listing.tagged === (gate === "tagged"))
      )
        names.add(name);
    }
  }
  return names;
}
export function nativeAction(
  agent: Provider,
  draft: string,
  live: Availability,
): Action | undefined {
  const raw = draft.trimStart().slice(1);
  const name = raw.split(/\s/, 1)[0];
  if (!name || !offered(agent, live).has(name)) return;
  if (raw === "compact")
    return {
      type: "turn.start",
      payload: { content: [{ type: "native_command", name: "compact" }] },
    };
  if (name === "subagent" && delegation(draft))
    return {
      type: "turn.start",
      payload: { ...content(draft), overrides: { subagent: true } },
    };
  if (agent === "codex") {
    const command = codexArgument(raw);
    if (command && live.has(command.feature))
      return {
        type: "turn.start",
        payload: {
          content: [{ type: "native_command", name: "codex", argument: raw }],
        },
      };
  } else if (agent === "pi" || agent === "rpi") {
    const r = live.report?.resources?.find((v) => matchesResource(v, draft));
    if (r)
      return {
        type: "turn.start",
        payload: { ...content(draft), overrides: { resource: r } },
      };
    const part = piPart(name, draft);
    if (part) return { type: "turn.start", payload: { content: [part] } };
  } else if (["claude", "agy", "grok"].includes(agent)) {
    if (textOnlyCommand(draft) && draft.includes("@")) return;
    const info = live.report?.claude;
    const result = turn(
      draft,
      info,
      live.has("tools.shell"),
      info?.listing?.kind === "mcp" ? info.listing.tools : [],
    );
    if (result)
      return {
        type: "turn.start",
        payload:
          "native" in result
            ? { content: [result.native] }
            : { ...content(result.prompt), overrides: result.choice },
      };
  }
}
export function RunDetails({
  live,
  c,
}: {
  live: Availability;
  c: Conversation;
}) {
  const t = useText(),
    report = live.report,
    model = c.state.native?.model ?? "";
  if (!report)
    return (
      <button onClick={live.refresh}>
        {t("Recheck capabilities", "重新核对会话能力")}
      </button>
    );
  const rows = [
    ...(report.claude ? claudeRows(report.claude, model, t) : []),
    ...(report.tree ? treeRows(report.tree, t, "", false) : []),
  ];
  return (
    <>
      <h3>{t("Agent and model", "Agent 与模型")}</h3>
      <div className="card">
        {c.state.native?.host} · {c.state.native?.root}
        <p>
          {model} · {c.state.native?.effort} · {report.status}
        </p>
        {report.agyRole && (
          <small>
            {report.agyRole.name} · {report.agyRole.state}
          </small>
        )}
        {report.grokContext && (
          <p>
            {report.grokContext.used} / {report.grokContext.limit}
          </p>
        )}
        {report.agyHost &&
          agyRows(report.agyHost, t).map((row, i) => <p key={i}>{row}</p>)}
        {rows.map(([key, row], i) => (
          <p key={i}>
            {key} · {row}
          </p>
        ))}
      </div>
      {report.resources?.map((r) => (
        <button
          key={r.revision + r.name}
          className="option"
          onClick={() => {
            c.edit("/" + r.kind + " " + r.name + " " + c.draft);
            c.composer.current?.focus();
          }}
        >
          /{r.kind} {r.name}
        </button>
      ))}
      <details>
        <summary>
          {t("Capabilities", "会话能力")} · {report.version}
        </summary>
        {[...report.features].map(([name, value]) => (
          <div key={name} className="between small">
            <bdi>{name}</bdi>
            {value.effective}
          </div>
        ))}
      </details>
      <button className="border" onClick={live.refresh}>
        {t("Recheck", "重新检查")}
      </button>
    </>
  );
}
