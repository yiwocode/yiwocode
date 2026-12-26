import { expect, test } from "vitest";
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
  version: "1.11.0",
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
