import { expect, test } from "vitest";
import { delegation, prepareSlash, resolveSlash } from "./slash";

test("delegation requires an explicit bounded Unicode task", () => {
  expect(delegation("/subagent 中文 🌟")).toBe(true);
  for (const task of ["\uFEFF\u0085 ", "x\0", "读".repeat(22000)]) {
    expect(delegation("/subagent " + task)).toBe(false);
  }
});

test("unknown commands never fall through to chat", () => {
  expect(resolveSlash("/unknown", [])).toEqual({ kind: "unknown" });
});

import { slashQuery, type SlashEntry } from "./slash";
import type { NativeAction, NativeEvent } from "./nativeActions";

const native: SlashEntry = {
  id: "native",
  generation: "g",
  name: "compact",
  source: "native",
};
const skill: SlashEntry = { ...native, id: "skill", source: "skill" };
const platform: SlashEntry = { ...native, id: "platform", source: "platform" };
test("completion uses the caret and only the first command token", () => {
  expect(slashQuery("\uFEFF /计划 参数", 4)).toBe("计");
  expect(slashQuery("/🐧", 2)).toBeUndefined();
  expect(slashQuery("/🐧", 3)).toBe("🐧");
  expect(slashQuery(" /", 2)).toBe("");
  for (const draft of [
    " /compact args",
    "/tmp/hello",
    "//cmd",
    "body /compact",
    "> /compact",
  ]) {
    expect(slashQuery(draft, draft.length)).toBeUndefined();
  }
});

test("recheck the choice and preserve raw arguments and ordinary text", () => {
  const entries = [native, platform, skill];
  const suffix = '  "三 四"\n+';
  const draft = "  /compact" + suffix;
  expect(resolveSlash(draft, entries)).toEqual({ kind: "ambiguous" });
  for (const entry of entries) {
    expect(resolveSlash(draft, entries, entry)).toEqual({
      kind: "action",
      entry,
      arguments: suffix,
    });
    expect(resolveSlash(draft, [entry])).toEqual({
      kind: "action",
      entry,
      arguments: suffix,
    });
    expect(
      resolveSlash(draft, entries, { ...entry, generation: "old" }),
    ).toEqual({ kind: "stale" });
    expect(resolveSlash("edited", entries, entry)).toEqual({ kind: "stale" });
    expect(resolveSlash(draft, [entry, entry], entry)).toEqual({
      kind: "stale",
    });
  }
  expect(resolveSlash("/Compact", entries)).toEqual({ kind: "unknown" });
  expect(resolveSlash(" /", entries)).toEqual({ kind: "menu" });
  expect(resolveSlash(" //compact", entries)).toEqual({
    kind: "literal",
    text: " /compact",
  });
  expect(resolveSlash("/tmp/hello", entries)).toEqual({
    kind: "literal",
    text: "/tmp/hello",
  });
  for (const text of [
    "body /compact",
    "> /compact",
    "\x60\x60\x60\n/compact\n\x60\x60\x60",
  ]) {
    expect(resolveSlash(text, entries)).toEqual({ kind: "text", text });
  }
});

test("typed command and receipt retain a distinct invocation and scope", () => {
  const scope = {
    bindingId: "b",
    generation: "g",
    operationId: "op",
    invocationId: "req_1",
  };
  const action: NativeAction = {
    type: "native.action",
    payload: {
      ...scope,
      input: { kind: "command", arguments: '  "one two"\n三' },
    },
  };
  const event: NativeEvent = {
    type: "native.event",
    requestId: "req_1",
    payload: {
      ...scope,
      revision: 5,
      signal: { kind: "ended", outcome: { kind: "data", resultId: "result" } },
    },
  };
  expect(event.payload.invocationId).toBe(action.payload.invocationId);
  expect(event.requestId).toBe(action.payload.invocationId);
});

test("prepare exactly one advertised operation without submitting incomplete input", () => {
  const form = {
    ...native,
    kind: "command",
    required: true,
    maxBytes: 32,
  } as const;
  const route = resolveSlash("/compact", [native]);
  expect(prepareSlash(route, form)).toEqual({ kind: "complete" });
  expect(prepareSlash(route, { ...native, kind: "configure" })).toEqual({
    kind: "complete",
  });
  expect(prepareSlash(route, { ...native, kind: "activate" })).toEqual({
    kind: "ready",
    input: { kind: "activate" },
  });
  expect(prepareSlash(route, { ...form, generation: "old" })).toEqual({
    kind: "stale",
  });
  expect(prepareSlash(route, { ...form, kind: "skill" })).toEqual({
    kind: "invalid",
  });
  expect(prepareSlash(resolveSlash("/compact", [platform]))).toEqual({
    kind: "platform",
    id: "platform",
  });
  const args = '  "one two"\n三';
  const typed = resolveSlash("/compact" + args, [native]);
  expect(prepareSlash(typed, form)).toEqual({
    kind: "ready",
    input: { kind: "command", arguments: args },
  });
  expect(prepareSlash(typed, { ...form, maxBytes: args.length })).toEqual({
    kind: "invalid",
  });
  expect(prepareSlash(typed, { ...native, kind: "activate" })).toEqual({
    kind: "invalid",
  });
});
