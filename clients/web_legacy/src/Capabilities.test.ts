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
  expect(() => parseReport(data, state)).toThrow();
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
    expect(plainMessage(draft, true, "pi")).toBe(false);
  for (const provider of ["grok", "acp"])
    expect(plainMessage(" !cmd", false, provider)).toBe(false);
  expect(plainMessage("//literal", false, "rpi")).toBe(false);
  expect(plainMessage("//literal", true, "pi")).toBe(true);
  expect(plainMessage("Explain /model", false, "rpi")).toBe(true);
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
