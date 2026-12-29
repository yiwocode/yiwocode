import { msg } from "./i18n";
import { useState } from "react";
import { useLook } from "./UI";
import type { Conversation } from "./useConversation";
import type { Copy } from "./Access";
import { composition, identity, type Reading } from "./display";
function title(key: string, t: Copy) {
  const names = new Map([
    ["ext.rpi.status", msg(t, "displaypanel.rpiStatus")],
    ["ext.rpi.widget", msg(t, "displaypanel.rpiWidget")],
    ["ext.rpi.title", msg(t, "displaypanel.rpiTitle")],
    ["ext.rpi.notification", msg(t, "displaypanel.rpiNotice")],
    ["ext.rpi.editor.0", msg(t, "displaypanel.rpiDraftSuggestion")],
    ["ext.pi.status", msg(t, "displaypanel.piStatus")],
    ["ext.pi.widget", msg(t, "displaypanel.piWidget")],
    ["ext.pi.title", msg(t, "displaypanel.piTitle")],
    ["ext.pi.notification", msg(t, "displaypanel.piNotice")],
    ["ext.pi.retry", msg(t, "displaypanel.piRetry")],
    ["ext.pi.queue.steering", msg(t, "displaypanel.piSteering")],
    ["ext.pi.queue.follow_up", msg(t, "displaypanel.piFollowUp")],
    ["ext.pi.editor.0", msg(t, "displaypanel.piDraftSuggestion")],
    ["ext.agy.step_index", msg(t, "displaypanel.agyStep")],
    ["usage.reasoning", msg(t, "displaypanel.reasoning")],
    ["usage.cache_read", msg(t, "displaypanel.cacheRead")],
    ["usage.cache_write", msg(t, "displaypanel.cacheWrite")],
    ["usage.total", msg(t, "displaypanel.total")],
    ["latency.ttft", msg(t, "displaypanel.firstToken")],
    ["turn.duration", msg(t, "displaypanel.duration")],
    ["usage.output", msg(t, "displaypanel.output")],
    ["usage.input", msg(t, "displaypanel.input")],
    ["usage.cost", msg(t, "displaypanel.cost")],
    ["rate.output", msg(t, "displaypanel.speed")],
    ["rate.average", msg(t, "displaypanel.averageSpeed")],
    ["context.used", msg(t, "displaypanel.contextUsed")],
    ["context.limit", msg(t, "displaypanel.capacity")],
    ["context.remaining", msg(t, "displaypanel.remaining")],
    ["context.percent", msg(t, "displaypanel.contextShare")],
    ["context.part.system", msg(t, "displaypanel.system")],
    ["context.part.user", msg(t, "displaypanel.user")],
    ["context.part.assistant", msg(t, "displaypanel.assistant")],
    ["context.part.skills", msg(t, "displaypanel.skills")],
    ["context.part.attachments", msg(t, "displaypanel.attachments")],
    ["context.part.results", msg(t, "displaypanel.results")],
    ["context.part.tools", msg(t, "displaypanel.contextTools")],
    ["context.state", msg(t, "displaypanel.context")],
  ]);
  const slot = /^(ext\.r?pi\.(?:status|widget|title|notification))\.\d+$/u.exec(
    key,
  );
  return names.get(slot?.[1] ?? key) ?? key;
}
function scope(item: Reading, t: Copy, active?: string | null) {
  if (active !== undefined) {
    if (item.scope === "turn")
      return item.turnId === active
        ? msg(t, "displaypanel.currentTurn")
        : msg(t, "displaypanel.previousTurn");
    if (item.scope === "binding" && item.key.startsWith("usage."))
      return msg(t, "displaypanel.bindingTotal");
  }
  return item.scope === "turn"
    ? msg(t, "displaypanel.turn")
    : item.scope === "binding"
      ? msg(t, "displaypanel.binding")
      : msg(t, "displaypanel.session");
}
function reading(item: Reading, t: Copy) {
  if (item.value === undefined)
    return item.key === "context.state"
      ? msg(t, "displaypanel.compressing")
      : item.text;
  const source =
    item.source === "estimated"
      ? msg(t, "displaypanel.estimated")
      : item.source === "native"
        ? msg(t, "displaypanel.native")
        : msg(t, "displaypanel.calculated");
  const value =
    item.key !== "context.percent"
      ? item.value
      : item.value > 0 && item.value < 0.0001
        ? "<0.0001"
        : Number(item.value.toFixed(4));
  return (
    source +
    " · " +
    value +
    " " +
    item.unit +
    (item.windowMs ? " · " + item.windowMs + " ms" : "")
  );
}
export function Usage({ items, t }: { items: Reading[]; t: Copy }) {
  return (
    <div className="card readingCard">
      {items.map((item) => (
        <div className="row" key={identity(item)}>
          <span className="grow">
            {title(item.key, t)} <small>{scope(item, t)}</small>
          </span>
          <bdi>{reading(item, t)}</bdi>
        </div>
      ))}
    </div>
  );
}

export function Metrics({
  c,
  t,
  literal,
}: {
  c: Conversation;
  t: Copy;
  literal: boolean;
}) {
  const look = useLook(),
    items = c.display?.items ?? [];
  const [turn, single] = useState(items.some((i) => i.scope === "turn"));
  const hidden = look.value.hiddenMetrics ?? [],
    saved = look.value.metricOrder ?? [];
  const keys = [
    ...new Set(items.filter((i) => i.kind === "metric").map((i) => i.key)),
  ];
  const order = [
    ...saved.filter((k) => keys.includes(k)),
    ...keys.filter((k) => !saved.includes(k)),
  ];
  function save(metricOrder: string[], hiddenMetrics: string[]) {
    const next = { ...look.value, metricOrder, hiddenMetrics };
    if (!look.save(next)) look.choose(next);
  }
  const metric = (key: string) => items.find((i) => i.key === key)?.value;
  const used = metric("context.used"),
    limit = metric("context.limit");
  const percent =
    metric("context.percent") ??
    (used !== undefined && limit ? (used / limit) * 100 : undefined);
  const parts = items.filter((i) => i.key.startsWith("context.part."));
  const complete = composition(items, c.display?.coverage) === "complete";
  const pct = Math.max(0, Math.min(100, percent ?? 0));
  const color = (i: number) => "hsl(" + ((24 + i * 137) % 360) + " 66% 50%)";
  let end = 0;
  const graph =
    complete && used
      ? parts
          .map((p, i) => {
            const start = end;
            end += (pct * (p.value ?? 0)) / used;
            return color(i) + " " + start + "% " + end + "%";
          })
          .join(",")
      : "var(--orange) " + pct + "%";
  const widgets = items.filter((i) => i.kind !== "metric");
  const readings = items.filter(
    (i) => i.kind === "metric" && !i.key.startsWith("context."),
  );
  const hasTurn = readings.some((i) => i.scope === "turn");
  const hasTotal = readings.some((i) => i.scope !== "turn");
  const selectedTurn = hasTurn && (!hasTotal || turn);
  const scoped = hasTurn || hasTotal;
  const visible = items
    .filter(
      (i) =>
        i.kind === "metric" &&
        !hidden.includes(i.key) &&
        (!scoped ||
          i.key.startsWith("context.") ||
          selectedTurn === (i.scope === "turn")),
    )
    .sort((a, b) => order.indexOf(a.key) - order.indexOf(b.key));
  function insert(value: string) {
    if (c.readOnly || c.saved.data.composition.draft) return;
    c.edit(value);
    c.composer.current?.focus();
  }
  return (
    <div className="inspectBlock">
      {percent !== undefined && (
        <div className="row legend">
          <div
            className="donut"
            style={
              {
                "--graph":
                  "conic-gradient(" + graph + ",var(--line) " + pct + "% 100%)",
              } as React.CSSProperties
            }
          >
            {Number(percent.toFixed(1))}%
          </div>
          <div className="grow">
            <b>
              {msg(t, "displaypanel.contextUsed")} · {used ?? "—"} /{" "}
              {limit ?? "—"}
            </b>
            {parts.map((i, index) => (
              <div className="between" key={identity(i)}>
                <span>
                  {complete && (
                    <span aria-hidden="true" style={{ color: color(index) }}>
                      ●{" "}
                    </span>
                  )}
                  {title(i.key, t)}
                </span>
                <b>
                  {i.value} {i.unit}
                </b>
              </div>
            ))}
          </div>
        </div>
      )}
      {percent === undefined && (
        <p className="small mute">{msg(t, "displaypanel.missingContext")}</p>
      )}
      {metric("rate.output") === undefined &&
        metric("rate.average") === undefined && (
          <p className="small mute">{msg(t, "displaypanel.missingRate")}</p>
        )}
      {scoped && (
        <div className="segments">
          {[true, false].map((v) => (
            <button
              key={String(v)}
              aria-pressed={selectedTurn === v}
              disabled={v ? !hasTurn : !hasTotal}
              title={
                (v ? hasTurn : hasTotal)
                  ? undefined
                  : msg(t, "pane.notReported")
              }
              onClick={() => single(v)}
            >
              {v ? msg(t, "displaypanel.turn2") : msg(t, "displaypanel.totals")}
            </button>
          ))}
        </div>
      )}
      <div className="readout">
        {visible.map((i) => (
          <section className="miniReadout" key={identity(i)}>
            <small>
              {title(i.key, t)} · {scope(i, t, c.state.active?.turnId ?? null)}
            </small>
            <strong>
              {i.value} <small>{i.unit}</small>
            </strong>
            <small>{reading(i, t)}</small>
          </section>
        ))}
      </div>
      {!!keys.length && (
        <details>
          <summary>{msg(t, "displaypanel.customizeMetrics")}</summary>
          {order.map((key, n) => (
            <div className="between" key={key}>
              <label>
                <input
                  type="checkbox"
                  checked={!hidden.includes(key)}
                  onChange={(e) =>
                    save(
                      order,
                      e.target.checked
                        ? hidden.filter((k) => k !== key)
                        : [...hidden, key],
                    )
                  }
                />
                {title(key, t)}
              </label>
              <button
                disabled={!n}
                aria-label={msg(t, "displaypanel.moveUp") + " " + title(key, t)}
                onClick={() => {
                  const next = order.slice();
                  next.splice(n, 1);
                  next.splice(n - 1, 0, key);
                  save(next, hidden);
                }}
              >
                ↑
              </button>
            </div>
          ))}
        </details>
      )}
      {widgets.map((item) => (
        <section key={identity(item)}>
          <Usage items={[item]} t={t} />
          {/^ext\.[^.]+\.editor\.0$/.test(item.key) && !c.readOnly && (
            <>
              <button disabled={!!c.draft} onClick={() => insert(item.text)}>
                {msg(t, "displaypanel.copyToDraft")}
              </button>
              {literal && (
                <button
                  disabled={!!c.draft}
                  onClick={() => insert("//" + item.text.replace(/^\//, ""))}
                >
                  {msg(t, "displaypanel.copyAsLiteral")}
                </button>
              )}
              {c.draft && (
                <p>
                  {msg(t, "displaypanel.keepOrClearYourExistingDraftFirst")}
                </p>
              )}
            </>
          )}
        </section>
      ))}
    </div>
  );
}
