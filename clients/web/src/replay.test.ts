import { sendCommand, content, readReceipt, validAnswer } from "./commands";
import { expect, test, vi } from "vitest";
import { advance, applyPage, hasEvidence, initial } from "./replay";
import { runMetrics } from "./display";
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
    active: {
      turnId: "t",
      source: actor,
      state: "running",
      turnModel: undefined,
    },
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
  expect(
    candidate([root, child, { ...child, attemptId: "3".repeat(32) }], {
      binding: {
        bindingId,
        provider: "pi",
        profileId: "pi",
        profileRevision: 1,
        host: "worker",
        root: "atlas",
        model: "host/model",
        effort: "low",
      },
    }),
  ).toBeNull();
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
  for (const provider of ["pi", "rpi"]) {
    const target = {
      provider,
      profileId: provider,
      profileRevision: 1,
      model: "local/demo-1",
      effort: "off",
    };
    expect(read({ options }, target).controls).toMatchObject({
      detail: approval.detail,
      canAllow: true,
    });
    expect(read({}, target).controls).toMatchObject({
      detail: approval.detail,
      canAllow: false,
    });
    expect(() => read({ options, turnId: "old" }, target)).toThrow();
  }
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
  expect(read({ profileRevision: 87 })).toMatchObject({ profileRevision: 87 });
  expect(read({}, true)).toMatchObject({ native: null });
  expect(read({ profileId: "rpi-history" })).toMatchObject({ native: null });
  expect(read({ model: "sample/other/model" })).toMatchObject({
    native: { model: "sample/other/model" },
  });
  for (const change of [
    { provider: "codex" },
    { profileRevision: 0 },
    { host: undefined },
    { root: "wrong\npath" },
    { model: "missing-provider" },
    { model: "sample//model" },
    { effort: "" },
  ])
    expect(() => read(change)).toThrow();
});

test("a recorded model retry is a notice without an exit or tool outcome", () => {
  const read = (payload: unknown) =>
    applyPage(base, "a", {
      ...page,
      items: [{ ...first, type: "tool.completed", payload }, redacted],
    }).events[0];
  expect(read({ notice: "modelRetry" })).toMatchObject({
    retryNotice: true,
    detail: "",
  });
  for (const payload of [
    { notice: true },
    { notice: "other" },
    { notice: "modelRetry", exitCode: 0 },
    { notice: "modelRetry", output: "private" },
  ])
    expect(() => read(payload)).toThrow();
});
test("a completed file tool has no invented exit status", () => {
  const result = applyPage(base, "a", {
    ...page,
    items: [{ ...first, type: "tool.completed", payload: {} }, redacted],
  });
  expect(result.events[0]?.detail).toBe("");
  for (const exitCode of [null, "0", 1.5])
    expect(() =>
      applyPage(base, "a", {
        ...page,
        items: [
          { ...first, type: "tool.completed", payload: { exitCode } },
          redacted,
        ],
      }),
    ).toThrow();
});

function nativeTimeline() {
  return initial(
    parseSnapshot(
      {
        ...scope,
        binding: {
          profileId: "codex",
          profileRevision: 1,
          bindingId: "b",
          provider: "codex",
          host: "worker",
          root: "repo",
          model: "sample",
          effort: "low",
        },
        throughSeq: 0,
        revision: 1,
        activeTurn: null,
        recentItems: [],
        openItems: [],
      },
      "a",
      "s",
    ),
  );
}

test("live message bodies survive while their activity and reading anchors are retained", () => {
  let timeline = nativeTimeline();
  for (let i = 0; i < 33; i++) {
    const turnId = "turn-" + i;
    const items: object[] = [];
    function event(
      type: string,
      payload: object = { revision: 1 },
      itemId = "",
    ) {
      items.push({
        ...first,
        seq: timeline.through + items.length + 1,
        turnId,
        itemId,
        type,
        payload,
      });
    }
    event("turn.accepted");
    event("turn.started");
    for (const role of ["user", "assistant"]) {
      const id = role + i;
      event("message.started", { role }, id);
      event("message.delta", { text: id }, id);
      event("message.completed", {}, id);
    }
    event("turn.completed");
    const highSeq = timeline.through + items.length;
    timeline = applyPage(timeline, "a", {
      ...scope,
      highSeq,
      throughSeq: highSeq,
      items,
    });
  }
  expect(timeline.activity[0]?.seq).toBe(1);
  expect(timeline.messages[0]?.text).toBe("user0");
  expect(timeline.messages).toHaveLength(66);
});

test("large tool output retains bounded text and the actual final state", () => {
  const history = [
    { type: "tool.started", payload: { name: "Command" } },
    ...Array.from({ length: 18 }, () => ({
      type: "tool.delta",
      payload: { text: "é".repeat(64 * 1024) },
    })),
    { type: "tool.completed", payload: { exitCode: 5 } },
  ].map((entry, index) => ({ ...first, ...entry, seq: index + 1 }));
  const highSeq = history.length;
  const timeline = applyPage(
    { ...nativeTimeline(), through: highSeq },
    "a",
    { ...scope, throughSeq: highSeq, highSeq, items: history },
    true,
  );
  const output = timeline.activity.filter((e) => e.type === "tool.delta");
  expect(
    output.reduce((n, e) => n + new TextEncoder().encode(e.detail).length, 0),
  ).toBeLessThanOrEqual(2 * 1024 * 1024);
  expect(output.filter((e) => e.omitted)).toHaveLength(2);
  for (const row of timeline.events.filter((e) => e.type === "tool.delta")) {
    expect(row.detail).toBe("");
    expect(row.label).toBe("tool.delta");
  }
  expect(timeline.activity.at(-1)?.detail).toBe("5");
});

test.each(["idle", "unknown"])(
  "an oversized replay retries shorter reads without publishing a partial cursor (%s)",
  async (mode) => {
    const user = {
      state: "authenticated" as const,
      serverId: "a",
      username: "reader",
      deviceId: "b",
      csrfToken: "test",
    };
    const sid = "f".repeat(32);
    const native = nativeTimeline();
    const items = Array.from({ length: 20 }, (_, i) => ({
      ...first,
      sessionId: sid,
      seq: i + 1,
      type: "tool.delta",
      payload: { text: "x".repeat(225 * 1024) },
    }));
    const through = items.length;
    const activeTurn =
      mode === "unknown" ? { turnId: "t", state: mode, attribution } : null;
    const state = {
      ...native,
      sid,
      through,
      high: through,
      active: activeTurn
        ? { turnId: "t", state: mode, source: "a/cli", turnModel: undefined }
        : null,
    };
    const requests: number[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      const path = new URL(url, "http://localhost/");
      const target = { ...scope, sessionId: sid };
      if (path.pathname.endsWith("/snapshot"))
        return Response.json({
          ...target,
          throughSeq: through,
          binding: {
            ...state.native,
            profileId: "codex",
            profileRevision: 1,
            bindingId: "b",
          },
          revision: 1,
          activeTurn,
          openItems: [],
          recentItems: [],
        });
      const after = Number(path.searchParams.get("afterSeq"));
      const limit = Number(path.searchParams.get("limit"));
      requests.push(limit);
      if (mode === "unknown" && after < through && limit > 3)
        return new Response(null, { status: 413 });
      const page = items.slice(after, after + limit);
      return Response.json({
        ...target,
        highSeq: through,
        throughSeq: after + page.length,
        items: page,
      });
    });
    try {
      let { next } = await advance(user, state);
      expect(requests.length).toBeGreaterThan(1);
      expect(requests[1]!).toBeLessThan(requests[0]!);
      if (mode === "unknown") {
        expect(hasEvidence(next)).toBe(false);
        for (let i = 0; i < 3 && !hasEvidence(next); i++) {
          const before = next.events.length;
          next = (await advance(user, next)).next;
          expect(next.events.length).toBeGreaterThan(before);
        }
      }
      expect(hasEvidence(next)).toBe(true);
      expect(next.through).toBe(through);
      expect(state.activity).toHaveLength(0);
    } finally {
      vi.unstubAllGlobals();
    }
  },
);

test("native queue text stays separate from messages and live controls are opt-in", () => {
  const binding = {
    provider: "rpi",
    profileId: "rpi",
    profileRevision: 1,
    bindingId: "b",
    host: "worker",
    root: "projects/atlas",
    model: "host/model",
    effort: "low",
  };
  const entry = {
    entryId: "e",
    state: "queued",
    text: "  unchanged\n text ",
    attribution,
    revision: 5,
    bindingId: "b",
  };
  function read(turn = {}, snapshot = {}) {
    return parseSnapshot(
      {
        ...scope,
        binding,
        revision: 6,
        throughSeq: 3,
        activeTurn: { turnId: "t", state: "running", attribution, ...turn },
        queue: [entry],
        openItems: [],
        recentItems: [],
        ...snapshot,
      },
      "a",
      "s",
    );
  }
  expect(read()).toMatchObject({
    controls: {
      platformQueue: false,
      queue: [{ text: entry.text }],
      steer: false,
      followUp: false,
    },
    messages: [],
  });
  expect(
    read({ platformQueue: true, liveActions: ["turn.steer"] }).controls,
  ).toMatchObject({ platformQueue: true, steer: true, followUp: false });
  expect(() => read({ platformQueue: "true" })).toThrow();
  expect(() => read({}, { queue: [{ ...entry, text: 456 }] })).toThrow();
  expect(() => read({}, { shared: true })).toThrow();
  expect(() =>
    read({}, { inputs: [{ turnId: "t", inputId: "q", prompt: "Test?" }] }),
  ).toThrow();
  const codex = { ...binding, provider: "codex", profileId: "codex" };
  const input = {
    turnId: "t",
    inputId: "q",
    prompt: "Test?",
    questionCount: 2,
  };
  const question = (changes = {}) =>
    read(
      { state: "waiting_input" },
      { binding: codex, inputs: [{ ...input, ...changes }] },
    );
  expect(question().controls.input).toEqual({
    id: "q",
    prompt: "Test?",
    questionCount: 2,
  });
  const selection = { kind: "select" as const, options: ["First", "Second"] };
  const reply = question({ questionCount: 1, replyFormat: selection }).controls
    .input!;
  expect(validAnswer("Second", reply.questionCount, reply.replyFormat)).toBe(
    true,
  );
  expect(validAnswer("second", 1, reply.replyFormat)).toBe(false);
  expect(validAnswer("yes", 1, { kind: "confirm" })).toBe(true);
  expect(validAnswer("allow", 1, { kind: "confirm" })).toBe(false);
  expect(validAnswer("one\ntwo", 1, { kind: "input" })).toBe(false);
  expect(validAnswer("one\ntwo", 1, { kind: "editor" })).toBe(true);
  for (const change of [
    { replyFormat: selection },
    { questionCount: 1, replyFormat: { kind: "select", options: ["x", "x"] } },
    { questionCount: 1, replyFormat: { kind: "password" } },
    { turnId: "other" },
    { questionCount: 0 },
    { questionCount: 9 },
    { questionCount: "1" },
    { prompt: " " },
  ]) {
    expect(() => question(change)).toThrow();
  }
});

test("Pi dispatches only the distinct live action offered on the current turn", async () => {
  const user = {
    state: "authenticated" as const,
    serverId: "a".repeat(32),
    username: "reader",
    deviceId: "b".repeat(32),
    csrfToken: "c".repeat(64),
  };
  const requestId = "00000000-0000-4000-8000-000000000001";
  const sent: string[] = [];
  let status = "claimed";
  let bindingId = "b";
  vi.stubGlobal("fetch", async (_url: string, opts: RequestInit) => {
    if (_url.endsWith("auth/browser")) return Response.json(user);
    const ack = {
      kind: "ack",
      version: 1,
      status: "accepted",
      requestId,
      turnId: "t",
      revision: 7,
    };
    if (_url.endsWith(requestId)) {
      const operation = sent.at(-1);
      const attempt = {
        attemptId: "entry",
        bindingId,
        turnId: "t",
        operation,
        state: status,
      };
      return Response.json({
        ack,
        operation,
        state: status,
        ...(status !== "claimed" && { attempt }),
      });
    }
    sent.push(JSON.parse(String(opts.body)).type);
    return Response.json(ack);
  });
  try {
    for (const type of ["turn.steer", "turn.follow_up"] as const) {
      const read = (liveActions: string[]) =>
        parseSnapshot(
          {
            ...scope,
            binding: {
              provider: "pi",
              profileId: "pi",
              profileRevision: 1,
              bindingId: "b",
              host: "worker",
              root: "atlas",
              model: "host/model",
              effort: "low",
            },
            revision: 6,
            throughSeq: 3,
            activeTurn: {
              turnId: "t",
              state: "running",
              attribution,
              liveActions,
            },
            openItems: [],
            recentItems: [],
          },
          "a",
          "s",
        );
      const payload = { turnId: "t", ...content("one") };
      await expect(
        sendCommand(user, read([]), requestId, { type, payload }),
      ).rejects.toThrow();
      await expect(
        sendCommand(user, read([type]), requestId, {
          type,
          payload: { ...payload, turnId: "old" },
        }),
      ).rejects.toThrow();
      await sendCommand(user, read([type]), requestId, { type, payload });
      const check = () =>
        readReceipt(user, read([]), requestId, {
          type,
          turnId: "t",
          revision: 6,
        });
      for (status of ["claimed", "attempting", "unknown", "closed"]) {
        await expect(check()).rejects.toThrow();
      }
      status = "cancelled";
      bindingId = "other";
      await expect(check()).rejects.toThrow();
      bindingId = "b";
      expect(await check()).toBeNull();
      status = type === "turn.steer" ? "completed" : "dispatched";
      expect(await check()).toMatchObject({ consumed: true, turnId: "t" });
    }
    expect(sent).toEqual(["turn.steer", "turn.follow_up"]);
  } finally {
    vi.unstubAllGlobals();
  }
});

test("Claude and Pi keep device inputs and turn choices scoped to the selected agent", async () => {
  const user = {
    state: "authenticated" as const,
    serverId: "a".repeat(32),
    username: "reader",
    deviceId: "b".repeat(32),
    csrfToken: "c".repeat(64),
  };
  const requestId = "00000000-0000-4000-8000-000000000001";
  const state = parseSnapshot(
    {
      ...scope,
      binding: {
        provider: "claude",
        profileId: "claude",
        profileRevision: 1,
        bindingId: "b",
        host: "worker",
        root: "atlas",
        model: "claude-sonnet-4-6",
        effort: "default",
      },
      revision: 6,
      throughSeq: 3,
      activeTurn: null,
      openItems: [],
      recentItems: [],
    },
    "a",
    "s",
  );
  const sent: unknown[] = [];
  vi.stubGlobal("fetch", async (url: string, opts: RequestInit) => {
    if (url.endsWith("auth/browser")) return Response.json(user);
    sent.push(JSON.parse(String(opts.body)).payload);
    return Response.json({
      kind: "ack",
      version: 1,
      status: "accepted",
      requestId,
      turnId: "t",
      revision: 7,
    });
  });
  const parts = content("explain").content;
  const payload = {
    content: [
      ...parts,
      {
        type: "line_reference" as const,
        path: "src/answer.py",
        version: "d".repeat(64),
        startLine: 2,
        endLine: 2,
      },
    ],
  };
  try {
    await expect(
      sendCommand(user, state, requestId, {
        type: "turn.start",
        payload: { content: [...parts, { type: "file", attachmentId: "f" }] },
      }),
    ).rejects.toThrow();
    await expect(
      sendCommand(user, state, requestId, {
        type: "turn.start",
        payload: { ...payload, overrides: { subagent: true } },
      }),
    ).rejects.toThrow();
    await sendCommand(user, state, requestId, { type: "turn.start", payload });
    const once = { ...payload, overrides: { reasoning: "low" } };
    await sendCommand(user, state, requestId, {
      type: "turn.start",
      payload: once,
    });
    const compact = {
      content: [{ type: "native_command" as const, name: "compact" as const }],
    };
    await sendCommand(user, state, requestId, {
      type: "turn.start",
      payload: compact,
    });
    await expect(
      sendCommand(user, state, requestId, {
        type: "turn.start",
        payload: { ...compact, overrides: { reasoning: "low" } },
      }),
    ).rejects.toThrow();
    const pi = {
      ...state,
      native: { ...state.native!, provider: "pi" as const },
    };
    await sendCommand(user, pi, requestId, {
      type: "turn.start",
      payload: compact,
    });
    await expect(
      sendCommand(user, pi, requestId, {
        type: "turn.start",
        payload: { ...compact, overrides: { subagent: true } },
      }),
    ).rejects.toThrow();
    const grok = {
      ...state,
      native: { ...state.native!, provider: "grok" as const },
    };
    await sendCommand(user, grok, requestId, {
      type: "turn.start",
      payload: compact,
    });
    await expect(
      sendCommand(user, grok, requestId, {
        type: "turn.start",
        payload: { ...compact, overrides: { reasoning: "low" } },
      }),
    ).rejects.toThrow();
    const minimal = { content: parts, overrides: { reasoning: "minimal" } };
    await sendCommand(user, pi, requestId, {
      type: "turn.start",
      payload: minimal,
    });
    await expect(
      sendCommand(user, pi, requestId, {
        type: "turn.start",
        payload: { ...payload, overrides: { reasoning: "bad level" } },
      }),
    ).rejects.toThrow();
    const mixed = {
      content: [
        ...payload.content,
        { type: "file" as const, attachmentId: "a".repeat(32) },
        { type: "image" as const, attachmentId: "b".repeat(32) },
      ],
    };
    await sendCommand(user, pi, requestId, {
      type: "turn.start",
      payload: mixed,
    });
    expect(sent).toEqual([
      payload,
      once,
      compact,
      compact,
      compact,
      minimal,
      mixed,
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

test.each([
  ["agy", "turn.completed"],
  ["grok", "turn.completed"],
  ["grok", "turn.interrupted"],
] as const)(
  "%s %s preserves a native permission refusal",
  (provider, terminal) => {
    const timeline = nativeTimeline();
    const items = ["turn.accepted", "turn.started", terminal].map(
      (type, i) => ({
        ...first,
        type,
        seq: i + 1,
        itemId: "",
        payload: { revision: 1, ...(i === 2 && { permissionDenied: true }) },
      }),
    );
    const replay = applyPage(
      { ...timeline, native: { ...timeline.native!, provider } },
      "a",
      { ...scope, highSeq: 3, throughSeq: 3, items },
    );
    expect(replay.activity.at(-1)?.permissionDenied).toBe(true);
  },
);

test.each(["rateLimited", "contextOverflow"])(
  "Pi %s survives a failed turn",
  (reason) => {
    const timeline = nativeTimeline();
    const items = ["turn.accepted", "turn.started", "turn.failed"].map(
      (type, i) => ({
        ...first,
        type,
        seq: i + 1,
        itemId: "",
        payload: { revision: 1, ...(i === 2 && { [reason]: true }) },
      }),
    );
    const replay = applyPage(
      { ...timeline, native: { ...timeline.native!, provider: "pi" } },
      "a",
      { ...scope, highSeq: 3, throughSeq: 3, items },
    );
    expect(replay.activity.at(-1)).toMatchObject({
      type: "turn.failed",
      [reason]: true,
    });
  },
);

test("Grok rate limits retain the uncertain dispatch", () => {
  const timeline = nativeTimeline();
  const items = ["turn.accepted", "turn.started", "dispatch.unknown"].map(
    (type, i) => ({
      ...first,
      type,
      seq: i + 1,
      itemId: "",
      payload: { revision: 1, ...(i === 2 && { rateLimited: true }) },
    }),
  );
  const replay = applyPage(
    { ...timeline, native: { ...timeline.native!, provider: "grok" } },
    "a",
    { ...scope, highSeq: 3, throughSeq: 3, items },
  );
  expect(replay.activity.at(-1)).toMatchObject({
    type: "dispatch.unknown",
    rateLimited: true,
  });
});

test.each(["running", "idle", "absent"])(
  "restore previous usage past a full activity window (%s)",
  async (mode) => {
    const sid = "f".repeat(32);
    const user = {
      state: "authenticated" as const,
      serverId: "a",
      username: "reader",
      deviceId: "b",
      csrfToken: "test",
    };
    const binding = {
      ...nativeTimeline().native,
      profileId: "codex",
      profileRevision: 1,
      bindingId: "b",
    };
    const from = { ...attribution, execution: binding };
    const total = {
      kind: "metric",
      key: "usage.output",
      scope: "turn",
      turnId: "old",
      value: 42,
      source: "native",
      unit: "tokens",
    };
    const events = Array.from({ length: 641 }, (_, i) => ({
      ...first,
      sessionId: sid,
      seq: i + 1,
      attribution:
        i < 2
          ? { ...from, execution: { ...binding, turnModel: "override" } }
          : from,
      turnId: i < 2 ? "old" : "running",
      timestamp: i === 0 ? "2026-12-18T09:00:00Z" : first.timestamp,
      type:
        i === 0
          ? "turn.started"
          : i === 1 || (i === 640 && mode !== "running")
            ? "turn.completed"
            : "tool.started",
      itemId: i < 2 ? "" : "tool-" + i,
      payload:
        i === 0
          ? { revision: 1 }
          : i === 1
            ? mode === "absent"
              ? { revision: 2 }
              : { revision: 2, usage: { bindingId: "b", items: [total] } }
            : i === 640 && mode !== "running"
              ? { revision: 3 }
              : { name: "Command" },
    }));
    const frame = {
      ...scope,
      sessionId: sid,
      throughSeq: events.length,
      revision: 3,
      binding,
      activeTurn:
        mode === "running"
          ? { turnId: "running", state: "running", attribution: from }
          : null,
      openItems: [],
      recentItems: [],
    };
    const seed = initial(parseSnapshot(frame, "a", sid));
    const cursors: number[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      const path = new URL(url, "http://localhost/");
      if (path.pathname.endsWith("/snapshot")) return Response.json(frame);
      const after = Number(path.searchParams.get("afterSeq"));
      const limit = Number(path.searchParams.get("limit"));
      if (after < events.length) cursors.push(after);
      const items = events.slice(after, after + limit);
      return Response.json({
        ...scope,
        sessionId: sid,
        highSeq: events.length,
        throughSeq: after + items.length,
        items,
      });
    });
    try {
      let state = seed;
      for (let i = 0; i < 8; i++) state = (await advance(user, state)).next;
      expect(cursors).toEqual([
        577, 513, 449, 385, 321, 257, 193, 129, 65, 1, 0,
      ]);
      expect(state.activity).toHaveLength(512);
      expect(state.activity.some((e) => e.usage)).toBe(false);
      const previous = runMetrics(
        undefined,
        "b",
        state.activity,
        state.active?.turnId,
        state.lastUsage,
      );
      if (mode === "absent") {
        expect(previous.previous).toBe(false);
        expect(previous.items.some((i) => i.key.startsWith("usage."))).toBe(
          false,
        );
        return;
      }
      expect(previous.previous).toBe(true);
      expect(previous.turnModel).toBe("override");
      expect(previous.items.find((e) => e.key === "rate.elapsed")?.value).toBe(
        14,
      );
      expect(previous.items.find((e) => e.key === "usage.output")?.value).toBe(
        42,
      );
      expect(previous.sums).toEqual([]);
      expect(
        runMetrics(undefined, "other", [], "running", state.lastUsage).items,
      ).toEqual([]);
    } finally {
      vi.unstubAllGlobals();
    }
  },
);
