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
  expect(result.events.map((e) => e.timestamp)).toEqual([
    first.timestamp,
    redacted.timestamp,
  ]);
  expect(result.active?.state).toBe("running");
});
test("invalid pages cannot advance the confirmed view", () => {
  for (const delta of [
    { serverId: "b" },
    { epoch: "old" },
    { items: [{ ...first, timestamp: "2026-01-01T09:00:00" }, redacted] },
    { items: [first, { ...redacted, timestamp: "invalid" }] },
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

test("queue events preserve the active turn and mixed activity history", () => {
  const queued = (seq: number, type: string, revision: number) => ({
    ...redacted,
    seq,
    type,
    payload: { revision, entryId: "e" },
    requestId: "q",
    attribution,
  });
  const items = [
    first,
    queued(46, "queue.added", 6),
    queued(47, "queue.updated", 7),
    queued(48, "queue.cancelled", 8),
    queued(49, "queue.blocked", 9),
    queued(50, "queue.claimed", 10),
    { ...queued(51, "queue.dispatched", 11), turnId: "t" },
  ];
  const mixed = { ...scope, items, throughSeq: 51, highSeq: 51 };
  const result = applyPage(base, "a", mixed);
  expect(result.active).toEqual(base.active);
  expect(result.messages[0]?.text).toEqual("hello");
  expect(result.through).toBe(51);
  expect(result.revision).toBe(11);
  const history = {
    ...scope,
    items: items.map((item, i) => ({ ...item, seq: i + 1 })),
    throughSeq: 7,
    highSeq: 7,
  };
  const idle = { ...base, active: null, through: 7, high: 7, revision: 12 };
  const loaded = applyPage(idle, "a", history, true);
  expect(loaded.events.map((e) => e.label)).toEqual(
    result.events.map((e) => e.label),
  );
  expect(loaded.revision).toBe(12);
  expect(loaded.active).toBeNull();
  for (const bad of [
    queued(46, "queue.added", 4),
    queued(46, "queue.dispatched", 6),
    { ...queued(46, "queue.added", 6), payload: { revision: 6 } },
  ]) {
    expect(() =>
      applyPage(base, "a", { ...page, items: [first, bad] }),
    ).toThrow();
  }
});
test("one-shot events advance revisions without closing the turn", () => {
  const prompt = {
    ...first,
    type: "approval.requested",
    payload: { approvalId: "p", options: ["allow", "deny"], revision: 5 },
  };
  const decision = {
    ...first,
    seq: 46,
    type: "approval.resolved",
    payload: { approvalId: "p", revision: 6 },
  };
  const expiry = {
    ...decision,
    type: "approval.expired",
    payload: { approvalId: "p", revision: 5 },
  };
  const expired = applyPage(base, "a", { ...page, items: [prompt, expiry] });
  expect(expired.revision).toBe(5);
  expect(expired.events.at(-1)?.type).toBe("approval.expired");
  const result = applyPage(base, "a", { ...page, items: [prompt, decision] });
  expect(result.revision).toBe(6);
  expect(result.active?.turnId).toBe("t");
  expect(() =>
    applyPage(base, "a", {
      ...page,
      items: [{ ...prompt, payload: { inputId: "i", revision: 5 } }, decision],
    }),
  ).toThrow();
});

test("closing a native follow-up leaves the main turn frozen", () => {
  const update = {
    ...first,
    type: "session.updated",
    payload: { revision: 6 },
  };
  const unknown = {
    ...first,
    seq: 46,
    type: "dispatch.unknown",
    payload: { operation: "turn.start", revision: 7 },
  };
  const frozen = applyPage(base, "a", { ...page, items: [update, unknown] });
  const close = {
    ...first,
    seq: 47,
    type: "dispatch.resolved",
    payload: { operation: "turn.follow_up", revision: 8 },
  };
  const child = applyPage(frozen, "a", {
    ...scope,
    highSeq: 47,
    throughSeq: 47,
    items: [close],
  });
  expect(child.revision).toBe(8);
  expect(child.active?.state).toBe("unknown");
  const main = applyPage(child, "a", {
    ...scope,
    highSeq: 48,
    throughSeq: 48,
    items: [
      { ...close, seq: 48, payload: { operation: "turn.start", revision: 9 } },
    ],
  });
  expect(main.active).toBeNull();
});

test("command controls require matching snapshot targets and explicit capabilities", () => {
  const activeTurn = { turnId: "t", state: "waiting_approval", attribution };
  const entry = {
    entryId: "e",
    bindingId: "b",
    revision: 4,
    state: "queued",
    attribution,
  };
  const approval = {
    turnId: "t",
    approvalId: "a",
    canRespond: true,
    options: ["allow", "deny"],
  };
  const input = { turnId: "t", inputId: "i", prompt: "Text" };
  const sample = {
    ...scope,
    activeTurn,
    binding: { profileId: "mock", bindingId: "b", profileRevision: 1 },
    revision: 5,
    throughSeq: 44,
    openItems: [],
    recentItems: [],
    queue: [entry],
    approvals: [approval],
    inputs: [input],
  };
  const parse = (extra: Record<string, unknown>) =>
    parseSnapshot({ ...sample, ...extra }, "a", "s").controls;
  expect(parse({})).toMatchObject({
    approval: "a",
    input: { id: "i" },
    steer: false,
    followUp: false,
  });
  for (const extra of [
    { shared: true },
    { queue: [entry, entry] },
    { queue: [{ ...entry, bindingId: "bad" }] },
    { approvals: [{ ...approval, canRespond: false }] },
    { approvals: [{ ...approval, options: ["always"] }] },
    { inputs: [{ ...input, turnId: "other" }] },
    { activeTurn: { ...activeTurn, liveActions: ["turn.steer"] } },
    { activeTurn: null },
  ]) {
    expect(() => parse(extra)).toThrow();
  }
  const blockedBy = (state: string) =>
    parse({
      activeTurn: null,
      inputs: [],
      approvals: [],
      queue: [{ ...entry, state }],
    }).blocksStart;
  expect(blockedBy("queued")).toBe(true);
  expect(blockedBy("claimed")).toBe(true);
  expect(blockedBy("blocked")).toBe(false);
  const live = (liveActions: string[]) =>
    parse({
      inputs: [],
      approvals: [],
      activeTurn: { ...activeTurn, state: "running", liveActions },
    });
  expect(live(["turn.steer"])).toMatchObject({ steer: true, followUp: false });
  expect(live(["turn.follow_up"])).toMatchObject({
    steer: false,
    followUp: true,
  });
  expect(() => live(["turn.start"])).toThrow();
});

test("unknown attempts stay scoped to the frozen owner turn and close children first", () => {
  const bindingId = "b".repeat(32);
  const turnId = "a".repeat(32);
  const root = {
    attemptId: "1".repeat(32),
    turnId,
    bindingId,
    operation: "queue.update",
    state: "unknown",
  };
  const child = {
    ...root,
    attemptId: "2".repeat(32),
    operation: "turn.follow_up",
  };
  const activeTurn = { turnId, state: "unknown", attribution };
  const candidate = (dispatches: unknown[], extra = {}) =>
    parseSnapshot(
      {
        ...scope,
        state: "active",
        throughSeq: 10,
        revision: 5,
        activeTurn,
        binding: { bindingId, profileId: "mock", profileRevision: 1 },
        dispatches,
        openItems: [],
        recentItems: [],
        ...extra,
      },
      "a",
      "s",
    ).controls.resolution;
  expect(candidate([])).toBeNull();
  expect(candidate([root], { shared: true })).toBeNull();
  expect(candidate([root], { state: "archived" })).toBeNull();
  expect(
    candidate([root], { activeTurn: { ...activeTurn, state: "running" } }),
  ).toBeNull();
  expect(candidate([root])).toMatchObject({
    attemptId: root.attemptId,
    child: false,
  });
  expect(candidate([root, child])).toMatchObject({
    attemptId: child.attemptId,
    child: true,
  });
  expect(
    candidate([{ ...child, operation: "turn.steer" }, root]),
  ).toMatchObject({ attemptId: child.attemptId });
  expect(candidate([root, { ...child, state: "completed" }])).toMatchObject({
    attemptId: root.attemptId,
  });
  for (const rows of [
    [root, root],
    [child],
    [root, { ...child, operation: "turn.start" }],
    [{ ...root, bindingId: "e".repeat(32) }],
    [{ ...root, turnId: "3".repeat(32) }],
    [{ ...root, state: "dispatched" }],
    [{ ...root, operation: "approval.respond" }],
    [{ ...root, attemptId: "bad" }],
    [root, { ...child, state: "attempting" }],
  ])
    expect(() => candidate(rows)).toThrow();
});

test.each([
  "2026-02-29T09:00:00Z",
  "2026-04-31T12:00:00Z",
  "2026-01-01T24:00:00Z",
])("invalid calendar timestamp %s cannot advance replay", (timestamp) => {
  expect(() =>
    applyPage(base, "a", {
      ...page,
      items: [{ ...first, timestamp }, redacted],
    }),
  ).toThrow();
  expect(base.through).toBe(44);
});
test("valid leap days and lowercase UTC retain their timestamp", () => {
  const timestamp = "2024-02-29t09:00:00z";
  expect(
    applyPage(base, "a", {
      ...page,
      items: [{ ...first, timestamp }, redacted],
    }).events[0]?.timestamp,
  ).toBe(timestamp);
});

test("Codex approval scope and choices come from the current binding and turn", () => {
  const binding = {
    provider: "codex",
    profileId: "codex-2",
    profileRevision: 3,
    bindingId: "b",
    host: "worker",
    root: "projects/atlas",
    model: "example",
    effort: "high",
  };
  const approval = {
    turnId: "t",
    approvalId: "a",
    canRespond: true,
    options: ["deny"],
    detail: "Run the tests\nmake test",
  };
  function read(changes = {}, target = {}) {
    return parseSnapshot(
      {
        ...scope,
        binding: { ...binding, ...target },
        revision: 6,
        throughSeq: 3,
        activeTurn: { turnId: "t", state: "waiting_approval", attribution },
        approvals: [{ ...approval, ...changes }],
        openItems: [],
        recentItems: [],
      },
      "a",
      "s",
    );
  }
  expect(read()).toMatchObject({
    native: { host: "worker", root: "projects/atlas", model: "example" },
    controls: { approval: "a", detail: approval.detail, canAllow: false },
  });
  const options = ["allow", "deny"];
  expect(read({ options }).controls).toMatchObject({ canAllow: true });
  for (const change of [
    { options: ["allow"] },
    { options: ["allow", "always"] },
    { options, detail: "" },
    { options, turnId: "old" },
    { options, canRespond: false },
  ])
    expect(() => read(change)).toThrow();
  for (const change of [
    { provider: "other" },
    { host: "wrong\nhost" },
    { root: undefined },
    { model: "" },
  ])
    expect(() => read({ options }, change)).toThrow();
});

test("only a verified private RPi profile opens a native conversation", () => {
  const binding = {
    provider: "rpi",
    profileId: "rpi",
    profileRevision: 1,
    bindingId: "b",
    host: "worker",
    root: "projects/atlas",
    model: "sample/example-model",
    effort: "off",
  };
  function read(changes = {}, shared = false) {
    return parseSnapshot(
      {
        ...scope,
        shared,
        binding: { ...binding, ...changes },
        revision: 1,
        throughSeq: 0,
        activeTurn: null,
        openItems: [],
        recentItems: [],
      },
      "a",
      "s",
    );
  }
  expect(read()).toMatchObject({
    native: { provider: "rpi", model: binding.model, effort: binding.effort },
  });
  expect(read({}, true)).toMatchObject({ native: null });
  expect(read({ profileId: "rpi-history" })).toMatchObject({ native: null });
  for (const change of [
    { provider: "codex" },
    { profileRevision: 2 },
    { host: undefined },
    { root: "wrong\npath" },
    { model: "missing-provider" },
    { model: "sample/other/model" },
    { effort: "" },
  ])
    expect(() => read(change)).toThrow();
});
