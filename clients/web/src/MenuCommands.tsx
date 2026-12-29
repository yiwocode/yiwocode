import { msg } from "./i18n";
import { reason, type Availability } from "./Capabilities";
import { level } from "./Models";
import { agentNames, type Provider } from "./native";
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

// Older reports describe the command surface and fork semantics in the tree.
export function syntax(live?: Availability) {
  const report = live?.report;
  return (
    report?.composer?.syntax ??
    (report?.tree || report?.resources?.length
      ? "tree"
      : codexCommands.some((c) => live?.has(c.feature))
        ? "codex"
        : undefined)
  );
}
export function forkBeforeUser(live?: Availability) {
  return (
    live?.report?.composer?.forkBeforeUser ??
    live?.report?.tree?.nodes.some((n) => n.canFork)
  );
}

export function offered(agent: Provider | undefined, live?: Availability) {
  const names = new Set(["new", "files", "diff", "settings"]);
  if (agent) names.add("model");
  if (!live) return names;
  names.add("status");
  const { report, has } = live;
  if (!report || report.status !== "ready" || report.state !== "idle")
    return names;
  const claude = report.claude?.resumed;
  if (report.tree && has("session.clone")) names.add("clone");
  if (
    has("session.fork") &&
    (!report.claude || claude) &&
    (!report.tree ||
      report.tree.nodes.some((n) =>
        forkBeforeUser(live) ? n.canFork : n.kind === "assistant",
      ))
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
  if (has("agent.delegate")) names.add("subagent");
  if (syntax(live) === "tree") {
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
  if (syntax(live) === "codex") {
    for (const item of codexCommands)
      if (has(item.feature)) names.add(item.name);
  }
  if (has("permission.mode")) names.add("mode");
  if (has("output.structured")) names.add("json");
  if (has("tools.select")) names.add("tools");
  if (has("prompt.append")) names.add("append");
  const info = report.claude;
  if (info) {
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
  agent: Provider | undefined,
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
  if (syntax(live) === "codex") {
    const command = codexArgument(raw);
    if (command && live.has(command.feature))
      return {
        type: "turn.start",
        payload: {
          content: [{ type: "native_command", name: "codex", argument: raw }],
        },
      };
  } else if (syntax(live) === "tree") {
    const r = live.report?.resources?.find((v) => matchesResource(v, draft));
    if (r)
      return {
        type: "turn.start",
        payload: { ...content(draft), overrides: { resource: r } },
      };
    const part = piPart(name, draft);
    if (part) return { type: "turn.start", payload: { content: [part] } };
  }
  {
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
export function Defaults({ live }: { live: Availability }) {
  const t = useText(),
    defaults = live.report?.defaults;
  if (!defaults) return null;
  const mode = (value: string) =>
    value === "all"
      ? msg(t, "menucommands.all")
      : msg(t, "menucommands.oneAtATime");
  const on = (v: boolean) =>
    v ? msg(t, "menucommands.on") : msg(t, "menucommands.off");
  return (
    <div className="inspectBlock">
      <h3>{msg(t, "menucommands.nextTurnDefaults")}</h3>
      <p>
        {msg(t, "menucommands.retry")} · {on(defaults.retry)} ·{" "}
        {msg(t, "menucommands.autoCompact")} · {on(defaults.autoCompact)}
      </p>
      <p>
        {msg(t, "menucommands.steer")} · {mode(defaults.steer)} ·{" "}
        {msg(t, "menucommands.followUp")} · {mode(defaults.followUp)}
      </p>
      {defaults.hostTools && (
        <p>
          {msg(t, "menucommands.hostTools")} ·{" "}
          {defaults.hostTools.join(", ") || msg(t, "menucommands.none")}
        </p>
      )}
    </div>
  );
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
        {msg(t, "menucommands.recheckCapabilities")}
      </button>
    );
  const rows = [
    ...(report.claude ? claudeRows(report.claude, model, t) : []),
    ...(report.tree ? treeRows(report.tree, t, "", false) : []),
  ];
  return (
    <>
      <Defaults live={live} />
      <h3>{msg(t, "menucommands.agentAndModel")}</h3>
      <div className="card">
        {c.state.native?.host} · {c.state.native?.root}
        <p>
          {model} · {level(c.state.native?.effort ?? "", t)} ·{" "}
          {reason(
            report.status,
            t,
            c.state.native ? agentNames[c.state.native.provider] : undefined,
            undefined,
            report.agyRole?.state,
          )}
        </p>
        {report.agyRole?.name && (
          <small>
            {msg(t, "settings.role")} · {report.agyRole.name}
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
          disabled={c.readOnly}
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
          {msg(t, "menucommands.capabilities")} · {report.version}
        </summary>
        {[...report.features].map(([name, value]) => (
          <div key={name} className="between small">
            <bdi>{name}</bdi>
            {value.effective === "available"
              ? msg(t, "inspector.available")
              : value.effective === "unknown"
                ? msg(t, "menucommands.unknown")
                : msg(t, "menucommands.unavailable")}
          </div>
        ))}
      </details>
      <button className="border" onClick={live.refresh}>
        {msg(t, "actions.recheck")}
      </button>
    </>
  );
}
