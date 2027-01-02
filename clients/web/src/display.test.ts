import { translator, languages } from "./i18n";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Usage } from "./DisplayPanel";
import { readFileSync } from "node:fs";
import { approvalKind, historicalUsage, hostAccess } from "./display";
import { test, expect } from "vitest";
import {
  parseDisplay,
  composition,
  withContext,
  runMetrics,
  contextPercent,
  compactTokens,
} from "./display";

test("versioned adapter readings preserve scopes and disappear on a stale binding", () => {
  const samples: Record<string, { items: Record<string, unknown>[] }> =
    JSON.parse(readFileSync(process.env.YIWO_ADAPTER_VIEWS!, "utf8"));
  for (const { items } of Object.values(samples)) {
    const frame = {
      version: 1,
      kind: "display",
      type: "display.updated",
      sessionId: "ses_1",
      bindingId: "b_1",
      throughSeq: 44,
      serial: 1,
      items,
    };
    const result = parseDisplay(frame, "ses_1", "b_1", 44);
    expect(result?.items).toHaveLength(items.length);
    for (const [index, row] of items.entries()) {
      expect(result?.items[index]).toMatchObject(row);
    }
    expect(parseDisplay(frame, "ses_1", "b_2", 44)).toBeUndefined();
  }
});

const row = {
  key: "usage.cost",
  kind: "metric",
  scope: "turn",
  turnId: "t",
  source: "native",
  unit: "USD",
  value: 0,
};
const note = { key: "ext.review.note", kind: "widget", text: "Notes\npending" };
const frame = {
  version: 1,
  kind: "display",
  type: "display.updated",
  serial: 1,
  throughSeq: 42,
  sessionId: "s",
  bindingId: "b",
  items: [row, note],
};
const parse = (changes: object) =>
  parseDisplay({ ...frame, ...changes }, "s", "b", 42);

test("bind the projection to one snapshot and reject ambiguous identities", () => {
  expect(parse({})?.items[0]?.value).toBe(0);
  expect(parse({ items: [] })?.items).toEqual([]);
  expect(
    parse({ items: [row, { ...row, turnId: "other" }] })?.items,
  ).toHaveLength(2);
  for (const changes of [
    { version: 2 },
    { throughSeq: 43 },
    { sessionId: "x" },
    { bindingId: "z" },
    { serial: 0 },
    { serial: 2 ** 53 },
    { items: [row, { ...row, value: 1 }] },
    { items: [note, { ...note, kind: "badge" }] },
    {
      items: [
        note,
        { ...row, key: note.key, scope: "binding", turnId: undefined },
      ],
    },
    { contextCoverage: "full" },
    { extra: true },
  ]) {
    expect(parse(changes)).toBeUndefined();
  }
});
test("discard unsafe or malformed replacements, including labels, units and identifiers", () => {
  for (const item of [
    { ...row, source: "other" },
    { ...row, value: Infinity },
    { ...row, windowMs: -1 },
    { ...row, text: "\u001b[31m" },
    { ...row, unit: "\u202e" },
    { ...row, turnId: "password" },
    { ...note, text: "Bearer sample" },
    { ...note, text: "x".repeat(4097) },
    { ...note, kind: "form" },
    { ...note, key: "usage.output" },
    { ...note, scope: "turn" },
  ]) {
    expect(
      parse({
        items: [
          row,
          {
            ...item,
            key: item.key === "usage.cost" ? "usage.total" : item.key,
          },
        ],
      }),
    ).toBeUndefined();
  }
  for (const [n, size] of [
    [129, 1],
    [16, 4096],
  ] as const)
    expect(
      parse({
        items: Array.from({ length: n }, (_, i) => ({
          ...note,
          key: "ext.review." + i,
          text: "x".repeat(size),
        })),
      }),
    ).toBeUndefined();
});
test("coverage needs an explicit matching partition, including after local hiding", () => {
  const count = {
    key: "context.used",
    kind: "metric",
    scope: "binding",
    source: "estimated",
    value: 12,
    unit: "tokens",
  };
  const part = { ...count, key: "context.part.tools" };
  const state = { kind: "status", key: "context.state", text: "compressing" };
  const items = parse({ items: [count, part] })!.items;
  expect(composition(items, "complete")).toBe("complete");
  expect(composition(items, undefined)).toBe("partial");
  expect(composition(items.slice(1), "complete")).toBe("partial");
  expect(parse({ items: [state, count] })).toBeUndefined();
  expect(parse({ items: [state] })?.items).toHaveLength(1);
});

test("history only accepts counters for the original binding and turn", () => {
  const origin = { execution: { bindingId: "b" } };
  const data = { bindingId: "b", items: [row] };
  expect(historicalUsage(data, origin, "t")).toBe("cost turn 0 USD native");
  expect(historicalUsage(data, origin, "other")).toBe("");
  expect(historicalUsage(data, {}, "t")).toBe("");
  expect(historicalUsage({ ...data, bindingId: "old" }, origin, "t")).toBe("");
  for (const items of [
    [row, row],
    [row, note],
    [{ ...row, text: "extra" }],
    [{ ...row, unit: "?" }],
    [{ ...row, key: "ext.cost.value" }],
  ]) {
    expect(historicalUsage({ ...data, items }, origin, "t")).toBe("");
  }
});

test("context share hides floating point noise without reporting a tiny share as zero", () => {
  const items = [0.12639999999999998, 0.000001].map((value, i) => ({
    key: "context.percent",
    kind: "metric" as const,
    scope: "binding" as const,
    source: "estimated" as const,
    unit: "%",
    value,
    turnId: String(i),
    text: "",
    windowMs: undefined,
  }));
  const html = renderToStaticMarkup(
    createElement(Usage, { items, t: translator(languages[0]) }),
  );
  expect(html).toContain("0.1264 %");
  expect(html).toContain("&lt;0.0001 %");
});

test("thinking is optional, bounded and independent of the metric counters", () => {
  const thinking = {
    turnId: "a".repeat(32),
    revision: 7,
    status: "receiving",
    text: "sample",
    limited: false,
  };
  expect(parse({ thinking })?.thinking).toEqual(thinking);
  const joined = { ...thinking, text: "👩‍💻" };
  expect(parse({ thinking: joined })?.thinking).toEqual(joined);
  expect(parse({ thinking })?.items).toEqual(parse({})?.items);
  for (const invalid of [
    { status: "invalid" },
    { revision: 0 },
    { text: "界".repeat(22000) },
    { text: "\x1b" },
    { text: "pass" + "word=x" },
    { hidden: true },
  ]) {
    expect(parse({ thinking: { ...thinking, ...invalid } })).toBeUndefined();
  }
});

test("session metrics recover native usage without crossing bindings or double-counting totals", () => {
  const count = {
    key: "usage.output",
    kind: "metric" as const,
    scope: "turn" as const,
    turnId: "new",
    source: "native" as const,
    value: 24,
    text: "",
    unit: "tokens",
    windowMs: undefined,
  };
  const end = {
    turnId: "new",
    type: "turn.completed",
    timestamp: "2026-11-12T10:00:03Z",
    binding: "b",
    usage: [count],
  };
  const history = [
    { ...end, turnId: "other", binding: "a" },
    { ...end, turnId: "old", usage: [{ ...count, turnId: "old", value: 0 }] },
    { ...end, type: "turn.started", timestamp: "2026-11-12T10:00:00Z" },
    end,
  ];
  const { items, count: n, sums } = runMetrics(undefined, "b", history);
  expect(n).toBe(2);
  expect(sums.map((i) => i.value)).toEqual([24]);
  expect(items.find((i) => i.key === "rate.elapsed")?.value).toBe(8);
  expect(
    runMetrics(undefined, "a", history).items.some(
      (i) => i.key === "rate.elapsed",
    ),
  ).toBe(false);
  const live = {
    items: [
      count,
      { ...count, turnId: "", scope: "binding" as const, value: 71 },
    ],
    coverage: undefined,
    serial: 1,
  };
  expect(
    runMetrics(live, "b", history)
      .items.filter((i) => i.key === count.key)
      .map((i) => i.value),
  ).toEqual([24, 71]);
  expect(runMetrics(undefined, "b", [{ ...end, usage: [] }, end]).sums).toEqual(
    [],
  );
  const pending = runMetrics(undefined, "b", history, "running");
  expect(pending.turnId).toBe("new");
  expect(pending.items.find((i) => i.key === "rate.elapsed")?.value).toBe(8);
  expect(pending.items.find((i) => i.scope === "turn")?.value).toBe(24);
  expect(pending.sums).toEqual(sums);
  const gap = [...history, { ...end, turnId: "gap", usage: [] }];
  expect(runMetrics(undefined, "b", gap).turnId).toBe("new");
  expect(runMetrics(undefined, "b", gap).sums).toEqual([]);
  const zero = { ...count, turnId: "running", value: 0 };
  const updated = runMetrics({ ...live, items: [zero] }, "b", gap, "running");
  expect(updated.turnId).toBe("running");
  expect(updated.items).toEqual([zero]);
  const active = runMetrics(live, "b", history, "running");
  expect(active.items.filter((i) => i.scope === "turn")).toEqual([]);
  expect(active.items.find((i) => i.scope === "binding")?.value).toBe(71);
  expect(active.items.some((i) => i.key === "rate.elapsed")).toBe(false);
  expect(contextPercent(0.534)).toBe("0.5%");
  expect(contextPercent(0.002)).toBe("<0.1%");
  expect(contextPercent(0)).toBe("0%");
});

test("an idle capability pair fills a missing graph without combining different snapshots", () => {
  const empty = runMetrics(undefined, "b", []);
  const current = withContext(empty, { used: 0, limit: 700 });
  expect(current.items.map((i) => i.value)).toEqual([0, 700]);
  expect(withContext(current, { used: 2, limit: 5 })).toBe(current);
  expect(withContext(empty, { used: 10, limit: 5 })).toBe(empty);
});

test("approval titles use the operation, never the Pi workspace name", () => {
  for (const timeout of ["", " (120 s)"]) {
    expect(
      approvalKind(
        "Pi · read\nRun with workspace write access" +
          timeout +
          "\n$ pwd\nTool results are sent to this model.",
      ),
    ).toBe("command");
  }
  expect(approvalKind("Pi · bash\nRead notes")).toBe("read");
  expect(approvalKind("Pi · read\nCreate a\n$ x")).toBe("edit");
  expect(approvalKind("Pi · edit\nUnsupported")).toBe("tool");
  expect(approvalKind("RPi · bash\n{}")).toBe("command");
  expect(approvalKind("Codex · command\nread\npwd")).toBe("command");
});

test("host access warnings survive command and tool classification", () => {
  for (const tool of ["bash", "grep", "mcp__atlas__color"]) {
    const text =
      "RPi · " +
      tool +
      "\n{}\nHost access · Can reach files outside the project, external services and the network.";
    expect(approvalKind(text)).toBe(tool === "bash" ? "command" : "tool");
    expect(hostAccess(text)).toBe(true);
  }
  expect(hostAccess("Pi · read\nHost access · extension")).toBe(true);
  expect(hostAccess("RPi · read\n{}")).toBe(false);
});

test("ordered thinking is scoped to the matching aggregate and its event cursor", () => {
  const turnId = "a".repeat(32);
  const thinking = {
    turnId,
    revision: 7,
    status: "receiving",
    limited: false,
    text: "检查中\nnext",
  };
  const parts = [
    { offset: 0, afterSeq: 4 },
    { offset: 9, afterSeq: 16 },
  ];
  const read = (change: object) =>
    parseDisplay({ ...frame, thinking }, "s", "b", 42, {
      turnId,
      revision: 7,
      parts,
      ...change,
    });
  expect(read({})?.phases).toMatchObject([
    { afterSeq: 4, thought: { status: "ended", text: "检查中" } },
    { afterSeq: 16, thought: { status: "receiving", text: "next" } },
  ]);
  expect(parse({ thinking })?.thinking?.text).toBe(thinking.text);
  const truncated = parseDisplay(
    { ...frame, thinking: { ...thinking, limited: true } },
    "s",
    "b",
    42,
    { turnId, revision: 7, parts: [...parts, { offset: 14, afterSeq: 24 }] },
  );
  expect(truncated?.phases).toMatchObject([
    { thought: { limited: false } },
    { thought: { status: "ended", text: "next", limited: true } },
    { afterSeq: 24, thought: { status: "receiving", text: "", limited: true } },
  ]);
  for (const bad of [
    { turnId: "b".repeat(32) },
    { revision: 6 },
    { parts: [] },
    { parts: Array(129).fill(parts[0]) },
    ...[
      { offset: 0 },
      { offset: 8 },
      { offset: 10 },
      { afterSeq: 1 },
      { afterSeq: 43 },
    ].map((v) => ({ parts: [parts[0], { ...parts[1], ...v }] })),
  ])
    expect(read(bad)).toBeUndefined();
  expect(
    parseDisplay(frame, "s", "b", 42, { turnId, revision: 7, parts }),
  ).toBeUndefined();
});

test("token units promote rounded boundaries and preserve zero", () => {
  expect(
    [0, 999, 1000, 1250, 999499, 999999, 1210000, 2000000000].map(
      compactTokens,
    ),
  ).toEqual(["0", "999", "1K", "1.25K", "999K", "1M", "1.21M", "2B"]);
});
