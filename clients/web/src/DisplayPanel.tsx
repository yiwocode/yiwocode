import { msg, type Copy } from "./i18n";
import { useState } from "react";
import { Glyph, Icon } from "./Symbols";
import { agentNames } from "./native";
import { Popup, useLook } from "./UI";
import type { Conversation } from "./useConversation";
import { contextPercent, composition, identity, type Reading } from "./display";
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
    ["rate.elapsed", msg(t, "pane.elapsedRate")],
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
    { items, sums, count, turnId } = c.metrics;
  const [customize, settings] = useState(false);
  const target = c.state.native;
  const [turn, single] = useState<boolean>();
  const hidden = look.value.hiddenMetrics ?? [],
    saved = look.value.metricOrder ?? [];
  const keys = [
    ...new Set(
      items
        .filter((i) => i.kind === "metric" && !i.key.startsWith("context."))
        .map((i) => i.key),
    ),
  ];
  const order = [
    ...saved.filter((k) => keys.includes(k)),
    ...keys
      .filter((k) => !saved.includes(k))
      .sort((a, b) => {
        const preferred = [
          "usage.input",
          "usage.output",
          "rate.output",
          "rate.average",
          "rate.elapsed",
          "usage.cost",
          "usage.total",
          "usage.cache_read",
          "usage.cache_write",
          "latency.ttft",
          "turn.duration",
        ];
        const rank = (k: string) =>
          preferred.includes(k) ? preferred.indexOf(k) : preferred.length;
        return rank(a) - rank(b);
      }),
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
  const onlyCumulativeUsage =
    readings.some((i) => i.scope !== "turn" && i.key.startsWith("usage.")) &&
    !readings.some((i) => i.scope === "turn" && i.key.startsWith("usage."));
  const selectedTurn = hasTurn && (!hasTotal || (turn ?? !onlyCumulativeUsage));
  const visible = readings
    .filter(
      (i) => !hidden.includes(i.key) && selectedTurn === (i.scope === "turn"),
    )
    .sort((a, b) => order.indexOf(a.key) - order.indexOf(b.key));
  const common =
    visible.every((i) => i.source === visible[0]?.source) && visible[0];
  const remaining =
    metric("context.remaining") ??
    (limit !== undefined && used !== undefined && limit >= used
      ? limit - used
      : undefined);
  const context = items.filter(
    (i) => i.kind === "metric" && i.key.startsWith("context."),
  );
  const legend = context.filter(
    (i) =>
      !["context.percent", "context.limit", "context.remaining"].includes(
        i.key,
      ) && !(complete && i.key === "context.used"),
  );
  const source = (i: Reading) =>
    msg(
      t,
      i.source === "native"
        ? "displaypanel.native"
        : i.source === "estimated"
          ? "displaypanel.estimated"
          : "displaypanel.calculated",
    );
  const current = !!turnId && turnId === c.state.active?.turnId;
  function insert(value: string) {
    if (c.readOnly || c.saved.data.composition.draft) return;
    c.edit(value);
    c.composer.current?.focus();
  }
  return (
    <div className="inspectBlock runtime">
      <div className="between">
        <div className="row runtimeModel">
          {target && <Glyph provider={target.provider} tiny />}
          <b>{target ? agentNames[target.provider] : c.state.profile}</b>
          <small>
            {(current
              ? c.state.active?.turnModel
              : (c.metrics.turnModel ??
                c.state.activity.findLast(
                  (e) => e.turnId === turnId && e.turnModel,
                )?.turnModel)) ?? target?.model}
          </small>
        </div>
        {!!keys.length && (
          <button
            className="ic"
            aria-label={msg(t, "displaypanel.customizeMetrics")}
            onClick={() => settings(true)}
          >
            <Icon name="settings" />
          </button>
        )}
      </div>
      {c.metrics.previous && (
        <p className="info">{msg(t, "pane.previousUsageHint")}</p>
      )}
      {c.progress && (
        <p className="info">
          {c.progress} · {msg(t, "pane.usagePending")}
        </p>
      )}
      {(hasTurn || hasTotal) && (
        <div className="between mt runtimeScope">
          <div className="segments">
            {[true, false].map((v) => (
              <button
                key={String(v)}
                className={v === selectedTurn ? "chosenMode" : ""}
                aria-pressed={v === selectedTurn}
                disabled={v ? !hasTurn : !hasTotal}
                onClick={() => single(v)}
              >
                {v
                  ? current
                    ? msg(t, "displaypanel.currentTurn")
                    : msg(t, "pane.usageLast")
                  : msg(t, "displaypanel.totals")}
              </button>
            ))}
          </div>
          {selectedTurn && common && <small>{source(common)}</small>}
          {!selectedTurn && sums.length > 0 && (
            <small>
              {msg(t, "pane.usageLoaded")} · {count}
            </small>
          )}
        </div>
      )}
      {readings.length ? (
        <div className="readout">
          {visible.map((i) => {
            const seconds =
              i.unit === "ms" && i.value !== undefined && i.value >= 1000;
            const label = title(i.key, t);
            const details = [
              scope(i, t, c.state.active?.turnId ?? null),
              reading(i, t),
            ].join(" · ");
            return (
              <section
                data-metric={i.key}
                className={
                  [
                    "usage.cache_read",
                    "usage.cache_write",
                    "latency.ttft",
                    "turn.duration",
                    "usage.reasoning",
                  ].includes(i.key)
                    ? "miniReadout"
                    : ""
                }
                key={identity(i)}
                title={details}
                aria-label={label + " · " + details}
              >
                <small>
                  {label}
                  {selectedTurn &&
                    !common &&
                    i.source !== "native" &&
                    i.key !== "rate.elapsed" && (
                      <span className="metricSource"> · {source(i)}</span>
                    )}
                </small>
                <strong>
                  {i.value === undefined
                    ? "—"
                    : seconds
                      ? i.value / 1000
                      : i.key.startsWith("rate.")
                        ? Number(i.value.toFixed(2))
                        : i.value}{" "}
                  <small>
                    {seconds ? msg(t, "displaypanel.secondUnit") : i.unit}
                  </small>
                </strong>
                {!selectedTurn && !sums.includes(i) && (
                  <small className="sourceNote">
                    {source(i)} · {scope(i, t, c.state.active?.turnId ?? null)}
                  </small>
                )}
              </section>
            );
          })}
          {!visible.length && (
            <button className="border" onClick={() => settings(true)}>
              {msg(t, "displaypanel.customizeMetrics")}
            </button>
          )}
        </div>
      ) : (
        !c.progress && (
          <p className="banner mute">{msg(t, "pane.usageEmpty")}</p>
        )
      )}
      {!!context.length && (
        <>
          <h3>
            {msg(t, "displaypanel.context")}{" "}
            <small>
              · {used ?? "—"} / {limit ?? "—"} tokens
            </small>
          </h3>
          <div className="row legend">
            {percent !== undefined && (
              <div
                className="donut"
                style={
                  {
                    "--graph":
                      "conic-gradient(" +
                      graph +
                      ",var(--line) " +
                      pct +
                      "% 100%)",
                  } as React.CSSProperties
                }
              >
                {contextPercent(percent)}
              </div>
            )}
            <div className="grow">
              {legend.map((i, index) => (
                <div
                  className="between"
                  data-context={i.key}
                  key={identity(i)}
                  title={reading(i, t)}
                >
                  <span className="row">
                    <i
                      className="dot"
                      style={{
                        background: complete
                          ? color(index)
                          : i.key === "context.used"
                            ? "var(--orange)"
                            : "var(--edge)",
                      }}
                    />
                    {title(i.key, t)}
                  </span>
                  <b>
                    {i.value} {i.unit}
                  </b>
                </div>
              ))}
              {remaining !== undefined && (
                <div className="between">
                  <span className="row">
                    <i className="dot" style={{ background: "var(--edge)" }} />
                    {msg(t, "displaypanel.remaining")}
                  </span>
                  <b>{remaining} tokens</b>
                </div>
              )}
            </div>
          </div>
          {parts.length > 0 && (
            <p className="info">
              {complete
                ? msg(t, "inspector.completeComposition")
                : msg(t, "inspector.partialComposition")}
            </p>
          )}
        </>
      )}
      {!context.length && !items.some((i) => i.key === "context.state") && (
        <p className="info">{msg(t, "displaypanel.missingContext")}</p>
      )}
      {!items.length && !c.progress && (
        <p className="info">{msg(t, "inspector.unknownAwaitingReadings")}</p>
      )}
      {customize && (
        <Popup
          title={msg(t, "displaypanel.customizeMetrics")}
          close={() => settings(false)}
        >
          {order.map((key, n) => (
            <div className="between metricOption" key={key}>
              <label className="row">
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
          <div className="actions">
            <button className="primary" onClick={() => settings(false)}>
              {msg(t, "pane.done")}
            </button>
          </div>
        </Popup>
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
