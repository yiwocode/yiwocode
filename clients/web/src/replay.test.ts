import { expect, test } from "vitest";
import { applyPage, initial } from "./replay";
import { parseSnapshot } from "./sessions";

const scope = { serverId: "a", sessionId: "s", epoch: "e" };
const attribution = { actor: { actorId: "a", clientKind: "cli" } };
const base = initial(
  parseSnapshot(
    {
      ...scope,
      binding: { profileId: "mock", bindingId: "b", profileRevision: 1 },
      throughSeq: 44,
      revision: 5,
      activeTurn: { turnId: "t", state: "running", attribution },
      recentItems: [],
      openItems: [
        {
          turnId: "t",
          itemId: "m",
          kind: "message",
          text: "",
          role: "assistant",
          attribution,
        },
      ],
    },
    "a",
    "s",
  ),
);
const first = {
  version: 1,
  kind: "event",
  timestamp: "2026-12-18T09:00:03Z",
  sessionId: "s",
  seq: 45,
  turnId: "t",
  requestId: "r",
  type: "message.delta",
  itemId: "m",
  payload: { text: "hello" },
  attribution,
};
const redacted = {
  version: 1,
  kind: "event",
  timestamp: first.timestamp,
  sessionId: "s",
  seq: 46,
  type: "event.redacted",
  payload: {},
};
const page = {
  ...scope,
  items: [first, redacted],
  throughSeq: 46,
  highSeq: 46,
};
test("duplicate pages and redaction never duplicate message text", () => {
  const result = applyPage(applyPage(base, "a", page), "a", page);
  expect(result.messages[0]?.text).toEqual("hello");
  expect(result.events.map((e) => e.seq)).toEqual([45, 46]);
  expect(result.active?.state).toBe("running");
});
test("invalid pages cannot advance the confirmed view", () => {
  for (const delta of [
    { serverId: "b" },
    { epoch: "old" },
    { throughSeq: 45 },
    { highSeq: 45 },
    { items: [redacted] },
    { items: [first, { ...redacted, payload: { text: "private" } }] },
    { items: [{ ...first, turnId: "unknown" }, redacted] },
    { items: [{ ...first, payload: { text: 4 } }, redacted] },
  ]) {
    expect(() => applyPage(base, "a", { ...page, ...delta })).toThrow();
    expect(base.through).toBe(44);
    expect(base.messages[0]?.text).toBe("");
  }
});
test("completion requires a matching source and closed message", () => {
  const origin = {
    ...attribution,
    execution: {
      bindingId: "binding",
      provider: "mock",
      profileId: "local",
      profileRevision: 2,
    },
  };
  const actor = "a/cli · local@2 · mock · binding";
  const current = {
    ...base,
    active: { turnId: "t", source: actor, state: "running" },
    messages: base.messages.map((m) => ({ ...m, source: actor })),
  };
  const close = {
    ...first,
    attribution: origin,
    type: "message.completed",
    payload: {},
  };
  const finish = {
    ...first,
    attribution: origin,
    seq: 46,
    type: "turn.completed",
    payload: { revision: 6 },
  };
  const apply = (a: unknown, b: unknown) =>
    applyPage(current, "a", { ...page, items: [a, b] });
  expect(apply(close, finish).active).toBeNull();
  expect(() => apply({ ...first, attribution: origin }, finish)).toThrow();
  expect(() =>
    apply(close, {
      ...finish,
      attribution: { ...origin, actor: { ...origin.actor, actorId: "other" } },
    }),
  ).toThrow();
  for (const delta of [{ provider: "other" }, { bindingId: "other" }])
    expect(() =>
      apply(
        {
          ...close,
          attribution: {
            ...origin,
            execution: { ...origin.execution, ...delta },
          },
        },
        finish,
      ),
    ).toThrow();
});

test("only closed messages may omit attribution", () => {
  const item = {
    turnId: "t",
    itemId: "m",
    kind: "message",
    text: "Historical",
    role: "assistant",
  };
  const snapshot = {
    ...scope,
    binding: { profileId: "rpi-history", bindingId: "b", profileRevision: 1 },
    throughSeq: 0,
    revision: 1,
    activeTurn: null,
    recentItems: [item],
    openItems: [],
  };
  expect(parseSnapshot(snapshot, "a", "s").messages[0]?.source).toBeNull();
  for (const value of [null, {}, { actor: {} }]) {
    const recentItems = [{ ...item, attribution: value }];
    expect(() =>
      parseSnapshot({ ...snapshot, recentItems }, "a", "s"),
    ).toThrow();
  }
  const live = {
    ...snapshot,
    activeTurn: { turnId: "t", state: "running", attribution },
    recentItems: [],
    openItems: [item],
  };
  expect(() => parseSnapshot(live, "a", "s")).toThrow();
});
