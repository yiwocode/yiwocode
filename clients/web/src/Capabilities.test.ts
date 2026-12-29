import { availableModel } from "./Capabilities";
import { expect, test } from "vitest";
import { validLocal } from "./structured";
import { parseReport } from "./Capabilities";
import { plainMessage } from "./commands";
import { parseSnapshot } from "./sessions";

const binding = {
  provider: "pi",
  bindingId: "current",
  profileId: "pi",
  profileRevision: 1,
  host: "worker",
  root: "project",
  model: "host/model",
  effort: "low",
};
const state = parseSnapshot(
  {
    serverId: "server",
    sessionId: "session",
    epoch: "epoch",
    binding,
    revision: 1,
    throughSeq: 0,
    activeTurn: null,
    recentItems: [],
    openItems: [],
  },
  "server",
  "session",
);
const yes = { state: "available" };
const row = { reported: yes, integration: yes, effective: yes };
const valid = {
  ...binding,
  sessionId: "session",
  revision: 1,
  state: "idle",
  version: null,
  generation: "a".repeat(64),
  status: "ready",
  literal: true,
  capabilityCatalog: { mode: "native", features: { "agent.delegate": row } },
};

test("observed MCP names are scoped data, never command entries", () => {
  const room = {
    ...state,
    native: { ...state.native!, provider: "rpi" as const },
  };
  const data = {
    ...valid,
    literal: false,
    observedMcpTools: ["mcp__fixture__receipt"],
  };
  const result = parseReport(data, room);
  expect(result.observed).toEqual(data.observedMcpTools);
  expect(result.features.has(data.observedMcpTools[0]!)).toBe(false);
  expect(parseReport(data, state).observed).toEqual(data.observedMcpTools);
  expect(() =>
    parseReport({ ...data, observedMcpTools: ["mcp__bad\nname"] }, room),
  ).toThrow();
});

test("discovery cannot grant from another binding, revision, model or probe", () => {
  expect(
    parseReport(valid, state).features.get("agent.delegate")?.effective,
  ).toBe("available");
  for (const field of [
    "sessionId",
    "revision",
    "bindingId",
    "profileId",
    "profileRevision",
    "model",
    "effort",
    "generation",
    "state",
    "status",
  ]) {
    expect(() =>
      parseReport({ ...valid, [field]: "changed" }, state),
    ).toThrow();
  }
  for (const field of ["integration", "reported"]) {
    expect(() =>
      parseReport(
        {
          ...valid,
          capabilityCatalog: {
            mode: "native",
            features: {
              "agent.delegate": { ...row, [field]: { state: "unknown" } },
            },
          },
        },
        state,
      ),
    ).toThrow();
  }
  expect(() =>
    parseReport(
      { ...valid, capabilityCatalog: { mode: "acp", features: {} } },
      state,
    ),
  ).toThrow();
});

test("queue text rejects control tokens, unverified literals and embedded NULs", () => {
  for (const draft of [
    "/unknown 苹果",
    " /compact",
    "/subagent hello",
    "a\0b",
    "\uFEFF/model",
  ])
    expect(plainMessage(draft)).toBe(false);
  expect(plainMessage(" !cmd", false, false)).toBe(false);
  expect(plainMessage(" !cmd", false, true)).toBe(true);
  expect(plainMessage("//literal", false)).toBe(false);
  expect(plainMessage("//literal", true)).toBe(true);
  expect(plainMessage("Explain /model", false)).toBe(true);
});

test("session tree checks binding, ancestry and capability before showing positions", () => {
  const sessionTree = {
    stats: {
      messages: 1,
      users: 1,
      assistants: 0,
      calls: 0,
      results: 0,
      tokens: 0,
    },
    total: 1,
    current: 1,
    nodes: [{ kind: "user", parent: 0 }],
  };
  const data = {
    ...valid,
    sessionTree,
    capabilityCatalog: {
      mode: "native",
      features: { "session.tree": row, "session.stats": row },
    },
  };
  for (const version of [undefined, null, "old", "future-preview"])
    expect(
      parseReport({ ...data, version }, state).tree?.nodes[0]?.position,
    ).toBe(1);
  for (const entry of [
    { ...valid, sessionTree },
    {
      ...data,
      sessionTree: {
        ...sessionTree,
        stats: { ...sessionTree.stats, users: 2 },
      },
    },
    { ...data, sessionTree: { ...sessionTree, current: 2 } },
    {
      ...data,
      sessionTree: { ...sessionTree, nodes: [{ parent: 1, kind: "user" }] },
    },
    {
      ...data,
      sessionTree: { ...sessionTree, nodes: [{ parent: 0, kind: "file" }] },
    },
  ])
    expect(() => parseReport(entry, state)).toThrow();
});

test("tree navigation requires an exact answer number and an explicit summary flag", () => {
  const valid = (argument: string) =>
    validLocal({ type: "native_command", name: "tree", argument });
  for (const arg of ["1", "4294967295 summary"]) expect(valid(arg)).toBe(true);
  for (const arg of [
    "0",
    "+2",
    "01",
    "2 ",
    "2  summary",
    "3 summarize",
    "4294967296",
    "2\n",
  ])
    expect(valid(arg)).toBe(false);
});

test("turn cycles are scoped to the model and verified capability", () => {
  const current = { id: "host/model", efforts: ["low"] };
  const peer = { ...current, id: "host/second" };
  const data = {
    ...valid,
    turnCycle: [current, peer],
    capabilityCatalog: {
      mode: "native",
      features: { "model.set": row, "model.cycle": row },
    },
  };
  expect(parseReport(data, state).turnCycle).toEqual(data.turnCycle);
  for (const turnCycle of [
    [peer, current],
    [current, current],
    [current, { ...peer, id: "other/second" }],
    [{ ...current, efforts: ["high"] }],
    [{ ...current, efforts: ["low", "low"] }],
    [{ ...current, efforts: ["low", "high"] }],
  ]) {
    expect(() => parseReport({ ...data, turnCycle }, state)).toThrow();
  }
  expect(() =>
    parseReport({ ...valid, turnCycle: data.turnCycle }, state),
  ).toThrow();
});

test("Pi resources require the right scope, names and enabled features", () => {
  const template = {
    kind: "template",
    name: "atlas",
    revision: "1".repeat(64),
  };
  const skill = { ...template, kind: "skill" };
  const data = {
    ...valid,
    promptResources: [template, skill],
    capabilityCatalog: {
      mode: "native",
      features: { "prompt.template": row, "skills.invoke": row },
    },
  };
  expect(parseReport(data, state).resources).toEqual([template, skill]);
  expect(() =>
    parseReport({ ...valid, promptResources: [template] }, state),
  ).toThrow();
  for (const promptResources of [
    [template, template],
    [{ ...skill, name: "../bad" }],
    [{ ...template, revision: "a" }],
  ]) {
    expect(() => parseReport({ ...data, promptResources }, state)).toThrow();
  }
});

test("next-turn defaults never carry unrecognized host data", () => {
  const turnDefaults = {
    retry: true,
    autoCompact: false,
    steer: "all",
    followUp: "one-at-a-time",
  };
  expect(parseReport({ ...valid, turnDefaults }, state).defaults).toEqual(
    turnDefaults,
  );
  for (const patch of [
    { retry: 1 },
    { steer: "other" },
    { path: "hidden" },
    { hostTools: ["/tmp/private"] },
    { hostTools: ["a", "a"] },
  ]) {
    expect(() =>
      parseReport(
        { ...valid, turnDefaults: { ...turnDefaults, ...patch } },
        state,
      ),
    ).toThrow();
  }
});

test("adapter transport and live capability decisions follow the current report", () => {
  const composer = {
    optionalReads: true,
    project: true,
    device: false,
    catalogModels: true,
    profileSlots: false,
    plan: true,
    syntax: "structured",
    handoffTargets: ["claude"],
    handoffEffort: "default",
  };
  const defaults = {
    retry: true,
    autoCompact: false,
    steer: "all",
    followUp: "one-at-a-time",
    hostTools: ["read"],
  };
  for (const provider of [
    "codex",
    "pi",
    "rpi",
    "grok",
    "agy",
    "claude",
  ] as const) {
    const room = { ...state, native: { ...state.native!, provider } };
    const result = parseReport(
      { ...valid, composer, turnDefaults: defaults },
      room,
    );
    expect(result.composer).toMatchObject(composer);
    expect(result.defaults).toEqual(defaults);
    expect(
      parseReport(
        { ...valid, composer: { ...composer, optionalReads: false } },
        room,
      ).composer?.optionalReads,
    ).toBe(false);
    expect(() =>
      parseReport({ ...valid, composer: { ...composer, plan: "false" } }, room),
    ).toThrow();
  }
});

test("turn model catalogs can report standalone IDs without a provider prefix", () => {
  const model = "example-v2";
  const room = { ...state, native: { ...state.native!, model } };
  const report = {
    ...valid,
    model,
    capabilityCatalog: {
      mode: "native",
      features: { "model.set": row, "model.cycle": row },
    },
    turnCycle: [
      { id: model, efforts: ["low"] },
      { id: "example-v3", efforts: ["high"] },
    ],
  };
  expect(parseReport(report, room).turnCycle).toEqual(report.turnCycle);
  expect(() =>
    parseReport(
      {
        ...report,
        turnCycle: [report.turnCycle[0], { id: "bad id", efforts: ["high"] }],
      },
      room,
    ),
  ).toThrow();
});

test("a startup effort stays visible without granting a turn override", () => {
  const report = parseReport(
    { ...valid, capabilityCatalog: { mode: "native", features: {} } },
    state,
  );
  expect(
    availableModel(report, binding.model, binding.model, binding.effort),
  ).toBe(true);
  expect(availableModel(report, binding.model, binding.model, "high")).toBe(
    false,
  );
  expect(
    availableModel(
      parseReport(
        {
          ...valid,
          capabilityCatalog: { mode: "native", features: { reasoning: row } },
        },
        state,
      ),
      binding.model,
      binding.model,
      "high",
    ),
  ).toBe(true);
});
