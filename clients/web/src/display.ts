import { Failure, record, text } from "./api";

function valid(value: unknown): asserts value {
  if (!value) throw new Failure(0);
}
function fields(data: Record<string, unknown>, names: string[]) {
  valid(Object.keys(data).every((k) => names.includes(k)));
}

function safe(input: unknown, max: number) {
  const value = text(input);
  valid(
    value.trim() && value.length <= max * 2 && Array.from(value).length <= max,
  );
  valid(
    !/[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]/u.test(value.replace(/[\t\n]/g, "")),
  );
  const normalized = value.replace(/[\s_"'-]/g, "").toLowerCase();
  valid(
    !/authorization|bearer|yiwo(session|refresh|pre=)|cookie[:=]|password|credential|sessionid[:=]|passwd|privatekey|apikey|accesstoken|refreshtoken|secret|token[:=]|<\||<system|\[inst\]|<tool|<function|system:/.test(
      normalized,
    ),
  );
  valid(!/[0-9a-f]{32}\.[0-9a-f]{64}/i.test(value));
  for (const word of value.match(/[a-zA-Z0-9_+/-]{24,}/g) ?? [])
    valid(
      !/^(sk-|gh|eyJ)/.test(word) &&
        !(/[A-Z]/.test(word) && /[a-z]/.test(word) && /\d/.test(word)),
    );
  return value;
}
function positive(n: unknown) {
  valid(typeof n === "number" && Number.isSafeInteger(n) && n > 0);
  return n;
}
function parseItem(raw: unknown) {
  const row = record(raw);
  const key = safe(row.key, 128);
  valid(/^[a-z][a-z0-9_.-]{0,127}$/.test(key));
  const ext = /^ext\.[^.]+\..+/.test(key);
  if (row.kind !== "metric") {
    fields(row, ["kind", "text", "key"]);
    const kind = text(row.kind);
    valid(
      [
        "status",
        "badge",
        "widget",
        "panel",
        "progress",
        "notification",
      ].includes(kind),
    );
    valid(
      ext ||
        (kind === "status" &&
          key === "context.state" &&
          row.text === "compressing"),
    );
    return {
      key,
      kind,
      scope: "binding" as const,
      turnId: "",
      text: safe(row.text, 4096),
    };
  }
  fields(row, [
    "kind",
    "text",
    "key",
    "scope",
    "turnId",
    "value",
    "unit",
    "windowMs",
    "source",
  ]);
  valid(key !== "context.state");
  valid(ext || /^(usage|context|rate|latency|turn)\..+/.test(key));
  const { scope, source, value } = row;
  valid(scope === "turn" || scope === "binding" || scope === "session");
  valid(
    source === "native" || source === "calculated" || source === "estimated",
  );
  valid(typeof value === "number" && Number.isFinite(value));
  const turnId = scope === "turn" ? safe(row.turnId, 128) : "";
  valid(turnId ? /^[a-zA-Z0-9_.-]+$/.test(turnId) : row.turnId === undefined);
  const unit = safe(row.unit, 32);
  const windowMs =
    row.windowMs === undefined ? undefined : positive(row.windowMs);
  const label = row.text === undefined ? "" : safe(row.text, 4096);
  return {
    key,
    kind: "metric",
    scope,
    turnId,
    source,
    value,
    unit,
    windowMs,
    text: label,
  };
}

export type Reading = ReturnType<typeof parseItem>;
export function identity(item: Reading) {
  return [item.key, item.scope, item.turnId].join("/");
}

function parseThinking(raw: unknown) {
  const value = record(raw);
  fields(value, ["turnId", "revision", "status", "limited", "text"]);
  const { turnId, status, limited, text } = value;
  valid(typeof turnId === "string" && /^[0-9a-f]{32}$/.test(turnId));
  valid(
    status === "active" ||
      status === "ended" ||
      status === "receiving" ||
      status === "idle",
  );
  valid(typeof limited === "boolean");
  valid(
    typeof text === "string" && new TextEncoder().encode(text).length <= 65536,
  );
  // Permit joiners in visible text, excluding them from credential checks.
  if (text) safe(text.replace(/\u200d/gu, ""), 65536);
  return {
    turnId,
    status,
    limited,
    text,
    revision: positive(value.revision),
  } as const;
}

export type Thought = ReturnType<typeof parseThinking>;

// Offsets describe the same authorized replacement, never previous snapshots.
// An offset precedes the separator that preserves the v1 aggregate text.
function splitThought(data: Thought, raw: unknown, through: number) {
  const index = record(raw);
  fields(index, ["turnId", "revision", "parts"]);
  const parts = index.parts;
  valid(
    index.turnId === data.turnId &&
      index.revision === data.revision &&
      Array.isArray(parts) &&
      parts.length > 0 &&
      parts.length <= 128,
  );
  const bytes = new TextEncoder().encode(data.text);
  let prior = -1,
    seq = 0;
  const markers = parts.map((item) => {
    const v = record(item);
    fields(v, ["offset", "afterSeq"]);
    const { offset, afterSeq } = v;
    valid(
      typeof afterSeq === "number" &&
        Number.isSafeInteger(afterSeq) &&
        afterSeq >= seq &&
        afterSeq <= through,
    );
    valid(
      typeof offset === "number" &&
        Number.isSafeInteger(offset) &&
        offset > prior &&
        offset <= bytes.length,
    );
    valid(
      prior < 0
        ? offset === 0
        : offset === bytes.length || bytes[offset] === 10,
    );
    prior = offset;
    seq = afterSeq;
    return { offset, afterSeq };
  });
  const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
  return markers.map(({ offset, afterSeq }, i) => {
    const end = markers[i + 1]?.offset;
    const text = decoder.decode(bytes.subarray(offset ? offset + 1 : 0, end));
    return {
      afterSeq,
      thought: {
        ...data,
        text,
        status: end === undefined ? data.status : ("ended" as const),
        // An empty activity marker after truncation can disappear on settle.
        // Keep the warning on the last visible excerpt as well.
        limited: data.limited && (end === undefined || end === bytes.length),
      },
    };
  });
}

export function parseDisplay(
  raw: unknown,
  sid: string,
  binding: string,
  through: number,
  blocks?: unknown,
) {
  if (raw === undefined) return;
  try {
    const data = record(raw);
    fields(data, [
      "version",
      "kind",
      "type",
      "sessionId",
      "bindingId",
      "serial",
      "throughSeq",
      "items",
      "contextCoverage",
      "thinking",
    ]);
    valid(
      data.version === 1 &&
        data.kind === "display" &&
        data.type === "display.updated",
    );
    valid(
      data.sessionId === sid &&
        sid.length <= 128 &&
        data.bindingId === binding &&
        binding.length <= 128 &&
        data.throughSeq === through,
    );
    const serial = positive(data.serial);
    const coverage = data.contextCoverage;
    valid(
      coverage === undefined ||
        coverage === "partial" ||
        coverage === "complete",
    );
    valid(Array.isArray(data.items) && data.items.length <= 128);
    const items = data.items.map(parseItem);
    valid(new Set(items.map(identity)).size === items.length);
    const encoder = new TextEncoder();
    let bytes = 0;
    for (const item of items) {
      bytes += encoder.encode(
        item.key + item.text + item.turnId + (item.unit ?? ""),
      ).length;
      valid(bytes <= 65536);
    }
    const context = items.filter((item) => item.key.startsWith("context."));
    valid(
      !context.some((item) => item.key === "context.state") ||
        context.length === 1,
    );
    const thinking =
      data.thinking === undefined ? undefined : parseThinking(data.thinking);
    valid(blocks === undefined || thinking);
    const phases =
      thinking && blocks !== undefined
        ? splitThought(thinking, blocks, through)
        : undefined;
    return {
      serial,
      items,
      coverage,
      ...(thinking && { thinking }),
      ...(phases && { phases }),
    };
  } catch (error) {
    if (!(error instanceof Failure)) throw error;
    // Reject the full projection without interrupting the conversation.
    return;
  }
}
export type Display = NonNullable<ReturnType<typeof parseDisplay>>;

export function composition(items: Reading[], coverage: Display["coverage"]) {
  const parts = items.filter((item) => item.key.startsWith("context.part."));
  if (!parts.length) return;
  const used = items.filter((item) => item.key === "context.used");
  const counts = [...parts, ...used];
  return coverage === "complete" &&
    used.length === 1 &&
    counts.every(
      (i) =>
        i.scope === "binding" &&
        i.unit === "tokens" &&
        Number.isSafeInteger(i.value) &&
        i.value !== undefined &&
        i.value >= 0,
    ) &&
    parts.reduce((sum, i) => sum + (i.value ?? 0), 0) === used[0]?.value
    ? "complete"
    : "partial";
}

// Only authorized completion counters may become activity text. Never
// infer an execution profile from the current binding after a switch.
export function historicalReadings(
  raw: unknown,
  origin: unknown,
  turn: string,
): Reading[] {
  if (raw === undefined) return [];
  try {
    const data = record(raw);
    fields(data, ["bindingId", "items"]);
    const binding = record(record(origin).execution).bindingId;
    valid(
      typeof binding === "string" &&
        binding.length > 0 &&
        data.bindingId === binding,
    );
    valid(Array.isArray(data.items) && data.items.length <= 32);
    const items = data.items.map(parseItem);
    valid(new Set(items.map(identity)).size === items.length);
    for (const item of items) {
      valid(
        item.kind === "metric" &&
          item.key.startsWith("usage.") &&
          !item.text &&
          item.windowMs === undefined &&
          item.value !== undefined &&
          item.value >= 0,
      );
      valid(
        item.scope === "binding" ||
          (item.scope === "turn" && item.turnId === turn),
      );
      valid(
        item.key === "usage.cost"
          ? /^[A-Z]{3}$/.test(item.unit ?? "")
          : item.unit === "tokens" && Number.isSafeInteger(item.value),
      );
    }
    return items;
  } catch (error) {
    if (!(error instanceof Failure)) throw error;
    return [];
  }
}

export function usageText(items: Reading[]) {
  return items
    .map((item) =>
      [item.key.slice(6), item.scope, item.value, item.unit, item.source].join(
        " ",
      ),
    )
    .join(" · ");
}

export function historicalUsage(raw: unknown, origin: unknown, turn: string) {
  return usageText(historicalReadings(raw, origin, turn));
}

export function hasTokenCount(i: Reading) {
  return (
    i.kind === "metric" &&
    i.value !== undefined &&
    ["usage.input", "usage.output", "usage.total"].includes(i.key)
  );
}

type UsageEvent = {
  turnModel?: string | undefined;
  type: string;
  turnId: string;
  binding?: string;
  timestamp: string;
  usage?: Reading[];
};

export type LastUsage = {
  end: UsageEvent & { seq: number };
  started?: string;
};

// Merge only verified completion facts from this binding. A binding counter
// is already cumulative. Never add it to per-turn samples.
export function runMetrics(
  display: Display | undefined,
  binding: string,
  events: readonly UsageEvent[],
  activeTurn?: string,
  retained?: LastUsage,
) {
  let items = (display?.items ?? []).filter(
    (i) => !activeTurn || i.scope !== "turn" || i.turnId === activeTurn,
  );
  const completions = events.filter(
    (e) => e.type === "turn.completed" && e.binding === binding,
  );
  const latest = completions.at(-1);
  // Keep a completed sample together, under its own turn ID. A new count
  // (including zero) replaces it as a unit, never inheriting an old rate.
  const cached = retained?.end.binding === binding ? retained : undefined;
  const prior = !items.some(hasTokenCount)
    ? (completions.findLast((e) => e.usage?.some(hasTokenCount)) ?? cached?.end)
    : undefined;
  const previous = !!prior && (!!activeTurn || prior.turnId !== latest?.turnId);
  if (previous) {
    items = items.filter(
      (i) =>
        i.kind !== "metric" ||
        i.key.startsWith("context.") ||
        i.key.startsWith("ext."),
    );
  }
  const last = prior ?? latest;
  const liveTurn = items.find(
    (i) => i.scope === "turn" && i.kind === "metric",
  )?.turnId;
  const turnId = prior?.turnId ?? activeTurn ?? liveTurn ?? last?.turnId;
  if ((!activeTurn || previous) && last && last.turnId === turnId) {
    for (const item of last.usage ?? []) {
      if (!items.some((i) => identity(i) === identity(item))) items.push(item);
    }
    const start =
      events.find((e) => e.type === "turn.started" && e.turnId === turnId)
        ?.timestamp ??
      (cached?.end.turnId === turnId ? cached?.started : undefined);
    const ms = start ? Date.parse(last.timestamp) - Date.parse(start) : 0;
    if (ms > 0 && Number.isSafeInteger(ms)) {
      const output = items.find(
        (i) =>
          i.key === "usage.output" &&
          i.scope === "turn" &&
          i.turnId === last.turnId,
      );
      const timing = {
        scope: "turn",
        turnId: last.turnId,
        text: "",
        kind: "metric",
        source: "calculated",
        windowMs: undefined,
      } as const;
      if (!items.some((i) => i.key === "turn.duration"))
        items.push({ ...timing, key: "turn.duration", value: ms, unit: "ms" });
      if (
        output?.value !== undefined &&
        output.unit === "tokens" &&
        !items.some((i) => i.key.startsWith("rate."))
      )
        items.push({
          ...timing,
          key: "rate.elapsed",
          value: (1000 * output.value) / ms,
          unit: "tok/s",
          windowMs: ms,
        });
    }
  }
  const sums: Reading[] = [];
  for (const sample of latest?.usage ?? []) {
    if (
      sample.scope !== "turn" ||
      sample.unit !== "tokens" ||
      items.some((i) => i.key === sample.key && i.scope !== "turn")
    )
      continue;
    let sum = 0;
    for (const e of completions) {
      const row = e.usage?.find(
        (i) =>
          i.scope === "turn" && i.key === sample.key && i.unit === sample.unit,
      );
      if (row?.value === undefined || row.source === "estimated") {
        sum = NaN;
        break;
      }
      sum += row.value;
    }
    if (Number.isSafeInteger(sum))
      sums.push({
        ...sample,
        scope: "session",
        turnId: "",
        source: "calculated",
        value: sum,
      });
  }
  return {
    items: [...items, ...sums],
    sums,
    count: completions.length,
    previous,
    turnId,
    turnModel: last?.turnId === turnId ? last?.turnModel : undefined,
  };
}

export function compactTokens(tokens: number) {
  if (tokens < 1000) return String(tokens);
  const units = ["K", "M", "B", "T", "Q"];
  let value = tokens / 1000;
  let index = 0;
  while (Number(value.toPrecision(3)) >= 1000 && index < units.length - 1) {
    value /= 1000;
    index++;
  }
  return Number(value.toPrecision(3)) + units[index]!;
}

export function contextPercent(percent: number) {
  if (percent > 0 && percent < 0.1) return "<0.1%";
  if (percent < 100 && percent > 99.9) return ">99.9%";
  return Number(percent.toFixed(1)) + "%";
}

// An idle capability report can carry an aligned native context pair,
// independently from the live display stream.
export function withContext(
  metrics: ReturnType<typeof runMetrics>,
  pair?: { used: number; limit: number },
) {
  if (
    !pair ||
    pair.used > pair.limit ||
    metrics.items.some((i) => i.key.startsWith("context."))
  )
    return metrics;
  const item = (key: string, value: number): Reading => ({
    key,
    kind: "metric",
    scope: "binding",
    source: "native",
    unit: "tokens",
    turnId: "",
    text: "",
    windowMs: undefined,
    value,
  });
  return {
    ...metrics,
    items: [
      ...metrics.items,
      item("context.used", pair.used),
      item("context.limit", pair.limit),
    ],
  };
}

// Presentation only. The server independently determines allowed decisions.
export function approvalKind(preview: string) {
  const [header = "", operation = "", line = ""] = preview
    .replace(/^Declining also stops this turn\.\n/u, "")
    .split("\n", 3);
  if (header.startsWith("Pi · ")) {
    // The remainder of the first line is a workspace name.
    if (
      /^Run with workspace write access(?: \(\d+ s\))?$/u.test(operation) &&
      line.startsWith("$ ")
    )
      return "command";
    if (operation.startsWith("Host access · ")) return "host";
    if (operation.startsWith("Read ")) return "read";
    if (/^(Edit|Create|Replace) /u.test(operation)) return "edit";
    return "tool";
  }
  const tool = /^(?:Claude Code|RPi|Codex) · (\w+)(?: · |$)/u
    .exec(header)?.[1]
    ?.toLowerCase();
  if (tool === "read") return "read";
  if (tool === "command" || tool === "bash") return "command";
  if (tool === "write" || tool === "edit" || tool === "patch") return "edit";
  return "tool";
}

// A command or search can also have host access. Show the warning
// independently of the action title and icon.
export function hostAccess(preview: string) {
  return preview.includes("\nHost access · ");
}
