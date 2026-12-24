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

export function parseDisplay(
  raw: unknown,
  sid: string,
  binding: string,
  through: number,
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
    return { serial, items, coverage, ...(thinking && { thinking }) };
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
