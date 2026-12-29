import { translator, languages } from "./i18n";
import { checkAcpTarget } from "./sessions";
import { describeCommand } from "./commandCopy";
import { codexCommands, codexArgument, textOnlyCommand } from "./structured";
import {
  commandHint,
  reviewUnavailable,
  fetchUnavailable,
} from "./commandHint";
import { expect, test } from "vitest";
import { available, parseNative, validProfile } from "./native";

test("Claude text commands keep typed @ for correction", () => {
  for (const name of ["init", "skill", "code-review"]) {
    expect(textOnlyCommand("  /" + name + " task @")).toBe(name);
    expect(textOnlyCommand("/" + name + "s task @")).toBeUndefined();
    expect(textOnlyCommand("explain /" + name + " task @")).toBeUndefined();
  }
});
test("review guidance never suggests another call on a resumed or unknown binding", () => {
  for (const resumed of [undefined, true, false])
    for (const idle of [false, true]) {
      const hint = reviewUnavailable(resumed, idle, translator(languages[0]));
      expect(hint).toContain("/status");
      expect(hint.includes("Claude message")).toBe(resumed === false && idle);
    }
});

test("Claude unregistered fetch offers recovery only on a ready idle session", () => {
  const hint = (draft: string, idle = true, page?: string) =>
    fetchUnavailable(draft, idle, page, translator(languages[0]));
  for (const draft of [
    "/fetch",
    " /fetch ",
    "/fetch https://example.com/ title",
  ]) {
    expect(hint(draft)).toContain("Ask the host");
    expect(hint(draft)).toContain("/status");
    expect(hint(draft, false)).toBeUndefined();
    expect(hint(draft, true, "https://example.com/")).toBeUndefined();
  }
  for (const draft of ["/fetching", "make /fetch", "//fetch", "/other"])
    expect(hint(draft)).toBeUndefined();
});

const workspaceId = "b".repeat(32);
const model = {
  id: "test-model",
  efforts: ["low", "high"],
  inputs: ["text", "image"],
  defaultEffort: "low",
};
const profile = {
  slot: 1,
  name: "Morning",
  revision: 1,
  model: model.id,
  effort: "high",
};
const report = {
  workspaceId,
  status: "ready",
  host: "development-host",
  root: "atlas",
  git: true,
  canManage: true,
  version: "1.0",
  models: [model],
  profiles: [profile],
};

test("restored launch profiles must still match the slot and revision", () => {
  expect(validProfile(parseNative(report, workspaceId), profile)).toBe(true);
  for (const profiles of [
    [],
    [{ ...profile, revision: 2 }],
    [{ ...profile, effort: "low" }],
    [{ ...profile, slot: 2 }],
  ]) {
    expect(
      validProfile(parseNative({ ...report, profiles }, workspaceId), profile),
    ).toBe(false);
  }
});

test("only current host capabilities enable a saved profile", () => {
  const native = parseNative(report, workspaceId);
  expect(available(native, profile)).toBe(true);
  expect(available(native, { ...profile, model: "unknown" })).toBe(false);
  expect(available(native, { ...profile, effort: "unknown" })).toBe(false);
  for (const status of [
    "missing",
    "signedOut",
    "unsupportedLogin",
    "unavailable",
    "unsupported",
  ]) {
    expect(
      available(parseNative({ ...report, status }, workspaceId), profile),
    ).toBe(false);
  }
});

test("discard a mismatched workspace or ambiguous model and slot information", () => {
  for (const changes of [
    { workspaceId: "c".repeat(32) },
    { canManage: "true" },
    { host: "unsafe\nname" },
    { status: "other" },
    { models: [] },
    { models: [model, model] },
    { models: [{ ...model, inputs: undefined }] },
    { models: [{ ...model, inputs: ["tools"] }] },
    { models: [{ ...model, inputs: ["text", "text"] }] },
    { models: [{ ...model, defaultEffort: "unsupported" }] },
    { profiles: [profile, profile] },
    { profiles: [{ ...profile, slot: 0 }] },
    { profiles: [{ ...profile, revision: 0 }] },
  ]) {
    expect(() => parseNative({ ...report, ...changes }, workspaceId)).toThrow();
  }
});

test("RPi accepts verified models, levels and images after missing-model recovery", () => {
  const target = {
    id: "sample/example-model",
    efforts: ["off"],
    inputs: ["text"],
    defaultEffort: "off",
  };
  const read = (changes = {}) =>
    parseNative(
      { ...report, profiles: [], models: [target], ...changes },
      workspaceId,
      "rpi",
    );
  expect(read({ status: "missingModel", models: [] }).status).toBe(
    "missingModel",
  );
  expect(read().models).toEqual([target]);
  const custom = { ...target, id: "sample/other/id:latest" };
  expect(read({ models: [custom] }).models).toEqual([custom]);
  const vision = {
    ...custom,
    inputs: ["text", "image"],
    efforts: ["off", "high"],
    serviceRevision: 17,
  };
  expect(read({ models: [target, vision] }).models).toEqual([target, vision]);
  for (const change of [
    { profiles: [profile] },
    { status: "signedOut" },
    { status: "missingModel" },
    { models: [target, target] },
    { models: [{ ...target, id: "sample//id" }] },
    { models: [{ ...target, id: "missing-provider" }] },
    { models: [{ ...target, id: "-a/b" }] },
    { models: [{ ...target, id: "a/-b" }] },
    { models: [{ ...target, efforts: ["-off"], defaultEffort: "-off" }] },
    { models: [{ ...target, id: "sample/" + "a".repeat(122) }] },
    { models: [{ ...target, inputs: ["text", "audio"] }] },
    { models: [{ ...target, efforts: ["off", "off"] }] },
    { models: [{ ...target, efforts: ["low"], defaultEffort: "off" }] },
  ])
    expect(() => read(change)).toThrow();
});

test("Claude Code binds just the verified text model and supports login recovery", () => {
  const target = {
    id: "claude-sonnet-4-6",
    inputs: ["text"],
    efforts: ["default"],
    defaultEffort: "default",
  };
  const claude = {
    ...report,
    version: "2.1.353",
    models: [target],
    profiles: [],
  };
  const decode = (data: Record<string, unknown>) =>
    parseNative(data, workspaceId, "claude");
  for (const version of ["1.0", "9.9.9-beta", null]) {
    expect(decode({ ...claude, version }).models).toEqual([target]);
  }
  expect(decode(claude).provider).toBe("claude");
  for (const id of ["glm-5.4", "custom/model:latest"]) {
    expect(
      decode({ ...claude, models: [{ ...target, id }] }).models[0]?.id,
    ).toBe(id);
  }
  const local = { ...target, id: "deepseek-v4.1-flash-1214" };
  const selected = {
    ...local,
    efforts: ["default", "low", "medium", "high", "xhigh", "max"],
  };
  expect(decode({ ...claude, models: [selected] }).models).toEqual([selected]);
  expect(() =>
    decode({
      ...claude,
      models: [{ ...local, efforts: ["default", "unknown"] }],
    }),
  ).toThrow();
  expect(decode({ ...claude, models: [local] }).models).toEqual([local]);
  expect(decode({ ...claude, status: "signedOut", models: [] }).models).toEqual(
    [],
  );
  for (const changes of [
    { models: [{ ...target, id: "--option" }] },
    { profiles: [profile] },
    { models: [model] },
  ]) {
    expect(() => decode({ ...claude, ...changes })).toThrow();
  }
});

test("Grok validates every model reported by its host", () => {
  const target = {
    id: "grok-4.7",
    inputs: ["text"],
    efforts: ["default"],
    defaultEffort: "default",
  };
  const read = (changes: Record<string, unknown>) =>
    parseNative(
      {
        ...report,
        version: "1.0.116",
        models: [target],
        profiles: [],
        ...changes,
      },
      workspaceId,
      "grok",
    );
  expect(read({ status: "missingModel", models: [] }).models).toEqual([]);
  const grokHost = {
    projectTrusted: false,
    agents: 3,
    plugins: 0,
    mcp: 1,
    hooks: 0,
    skills: 0,
    instructions: 0,
  };
  expect(read({ canManage: true, grokHost }).grokHost).toEqual(grokHost);
  expect(() => read({ canManage: false, grokHost })).toThrow();
  expect(() =>
    read({ canManage: true, grokHost: { ...grokHost, mcp: 65536 } }),
  ).toThrow();
  expect(() =>
    read({ canManage: true, grokHost: { ...grokHost, env: "private" } }),
  ).toThrow();
  const alternative = { ...target, id: "local/v2" };
  expect(read({ models: [target, alternative] }).models).toEqual([
    target,
    alternative,
  ]);
  expect(() => read({ models: [target, target] })).toThrow();
  expect(
    read({ models: [{ ...target, efforts: ["default", "low"] }] }).models[0]
      ?.efforts,
  ).toEqual(["default", "low"]);
  expect(() =>
    read({
      models: [target, { ...alternative, efforts: ["default", "invalid"] }],
    }),
  ).toThrow();
  expect(read({}).models).toEqual([target]);
  expect(
    read({ models: [{ ...target, id: "next/model:1" }] }).models[0]?.id,
  ).toBe("next/model:1");
  expect(read({ version: null }).models).toHaveLength(1);
  expect(read({ version: "0.0.1" }).models).toHaveLength(1);
  expect(read({ status: "signedOut", models: [] }).models).toEqual([]);
  for (const changes of [
    { models: [{ ...target, id: "-option" }] },
    { models: [{ ...target, inputs: ["text", "image"] }] },
    { profiles: [profile] },
  ])
    expect(() => read(changes)).toThrow();
});

test("AGY checks every discovered text model and effort", () => {
  const target = {
    id: "gemini-4-neon-low",
    inputs: ["text"],
    efforts: ["default"],
    defaultEffort: "default",
  };
  const read = (changes: Record<string, unknown>) =>
    parseNative(
      {
        ...report,
        version: "1.5.30",
        models: [target],
        profiles: [],
        ...changes,
      },
      workspaceId,
      "agy",
    );
  const alternative = {
    ...target,
    id: "alternate-medium",
    efforts: ["default", "medium"],
    defaultEffort: "medium",
  };
  const role = { name: "atlas-reader", revision: 2 ** 52 + 5 };
  expect(read({ agyAgents: [role] }).agyAgents).toEqual([role]);
  for (const agyAgents of [
    [role, role],
    [{ ...role, name: "--mode" }],
    [{ ...role, revision: 1 }],
  ])
    expect(() => read({ agyAgents })).toThrow();
  expect(read({ models: [target, alternative] }).models).toEqual([
    target,
    alternative,
  ]);
  for (const bad of [
    target,
    { ...alternative, efforts: ["medium", "unsafe"] },
    { ...alternative, efforts: ["medium"] },
    { ...alternative, efforts: ["default", "medium", "high"] },
    { ...alternative, inputs: ["text", "audio"] },
  ]) {
    expect(() => read({ models: [target, bad] })).toThrow();
  }
  expect(read({}).models).toEqual([target]);
  expect(
    read({ models: [{ ...target, id: "next/model:1" }] }).models[0]?.id,
  ).toBe("next/model:1");
  expect(read({ version: null }).models).toHaveLength(1);
  expect(read({ version: "0.0.1" }).models).toHaveLength(1);
  expect(read({ status: "signedOut", models: [] }).models).toEqual([]);
  for (const changes of [
    { models: [{ ...target, id: "-option" }] },
    { models: [{ ...target, inputs: ["text", "image"] }] },
    { profiles: [profile] },
  ])
    expect(() => read(changes)).toThrow();
});

test("ACP only accepts its host-bound text target", () => {
  const target = {
    id: "local/model",
    inputs: ["text"],
    efforts: ["default"],
    defaultEffort: "default",
  };
  const read = (changes: Record<string, unknown>) =>
    parseNative(
      {
        ...report,
        version: "peer@1.0",
        profileRevision: 18,
        models: [target],
        profiles: [],
        ...changes,
      },
      workspaceId,
      "acp",
    );
  expect(read({}).models).toEqual([target]);
  const bare = { ...target, id: "other" };
  expect(read({ models: [bare] }).models).toEqual([bare]);
  expect(
    available(read({}), {
      ...profile,
      slot: 0,
      model: target.id,
      effort: "default",
      revision: 17,
    }),
  ).toBe(false);
  expect(read({ version: null }).models).toHaveLength(1);
  expect(read({ version: "0.0.1" }).models).toHaveLength(1);
  expect(read({ status: "signedOut", models: [] }).models).toEqual([]);
  for (const changes of [
    { profileRevision: 0 },
    { profileRevision: undefined },
    { models: [{ ...target, id: "bad//id" }] },
    { models: [{ ...target, inputs: ["text", "image"] }] },
    { profiles: [profile] },
  ])
    expect(() => read(changes)).toThrow();
});

test("Pi SDK validates each available text target and thinking level", () => {
  const target = {
    ...report,
    version: "1.11.0",
    profiles: [],
    models: [
      {
        id: "host/alpha",
        serviceRevision: 9,
        inputs: ["text"],
        efforts: ["medium"],
        defaultEffort: "medium",
      },
    ],
  };
  const alternative = {
    ...target.models[0],
    id: "local/org/id:1",
    serviceRevision: 10,
    inputs: ["text", "image"],
    efforts: ["medium", "low"],
  };
  const models = [...target.models, alternative];
  for (const version of [undefined, null, "1.10.0", "preview-unknown"]) {
    expect(
      parseNative({ ...target, version, models }, workspaceId, "pi").models,
    ).toEqual(models);
  }
  expect(parseNative({ ...target, models }, workspaceId, "pi").models).toEqual(
    models,
  );
  for (const change of [
    { models: [...models, alternative] },
    {
      models: [
        ...target.models,
        { ...alternative, efforts: ["medium", "-bad"] },
      ],
    },
    {
      models: [...target.models, { ...alternative, inputs: ["text", "audio"] }],
    },
    { models: [model] },
    { profiles: [profile] },
  ]) {
    expect(() =>
      parseNative({ ...target, ...change }, workspaceId, "pi"),
    ).toThrow();
  }
});

import { claudeRows, claudeSession } from "./claudeSession";

test("Claude controls project only bounded public metadata", () => {
  const sample = {
    resumed: false,
    forkPending: true,
    style: "default",
    styles: ["default"],
    appliedEffort: "low",
    agents: ["Plan", "Explore"],
    commands: 0,
    mcpServers: 0,
    settings: ["flagSettings"],
    context: { used: 24, limit: 1000, autoCompact: true },
  };
  expect(claudeSession(sample).pending).toBe(true);
  for (const delta of [
    { resumed: true },
    { agents: ["/path"] },
    { agents: ["Plan", "Plan"] },
    { account: {} },
    { settings: ["unknown"] },
    { used: 1.5 },
    { limit: 0 },
  ])
    expect(() => claudeSession({ ...sample, ...delta })).toThrow();
});

import { structured, turn } from "./structured";
test("structured output preserves task spacing and rejects ambiguous fields", () => {
  expect(structured(" /json n:integer,ok:boolean  结果\n  β")).toEqual({
    fields: { n: "integer", ok: "boolean" },
    prompt: " 结果\n  β",
  });
  for (const command of [
    "/json n:string,n:boolean x",
    "/json n:string:integer x",
    "/json n:string ",
    "/json ../name:string x",
    "/json n:array x",
  ])
    expect(structured(command)).toBeUndefined();
});
test("selected tools can narrow a turn without enabling shell access", () => {
  const scope = { agents: [], styles: [], limit: 0, auto: false };
  expect(turn("/tools Workflow task", scope, true)?.choice).toEqual({
    toolSet: ["Workflow"],
  });
  expect(turn("/tools Workflow task", scope, false)).toBeUndefined();
  expect(turn("/tools Workflow,Read task", scope, true)).toBeUndefined();
  expect(turn("/tools WebSearch task", scope)?.choice).toEqual({
    toolSet: ["WebSearch"],
  });
  expect(turn("/tools WebSearch,Read task", scope)).toBeUndefined();
  expect(
    turn("/tools Glob,Grep,ListAgents,ToolSearch,TaskList task", scope)?.choice,
  ).toEqual({
    toolSet: ["Glob", "Grep", "ListAgents", "ToolSearch", "TaskList"],
  });
  expect(turn("/tools Read,NotebookEdit task", scope)?.choice).toEqual({
    toolSet: ["Read", "NotebookEdit"],
  });
  expect(turn("/tools NotebookEdit task", scope)).toBeUndefined();
  expect(turn("/tools NotebookEdit,Read,Write task", scope)).toBeUndefined();
  expect(turn("/deny-tools NotebookEdit task", scope)).toBeUndefined();
  expect(turn("/tools Read,ReportFindings task", scope)?.choice).toEqual({
    toolSet: ["Read", "ReportFindings"],
  });
  expect(turn("/deny-tools ReportFindings task", scope)).toBeUndefined();
  expect(turn("/report  check \n line 2", scope)).toEqual({
    prompt: " check \n line 2",
    choice: { toolSet: ["Read", "ReportFindings"] },
  });
  expect(turn("/cron one timer", scope)).toBeUndefined();
  expect(turn("/cron one timer", { ...scope, resumed: true })).toEqual({
    prompt: "one timer",
    choice: { toolSet: ["CronCreate", "CronDelete", "CronList"] },
  });
  expect(
    turn("/tools CronCreate task", { ...scope, resumed: true }),
  ).toBeUndefined();
  expect(turn("/wake  ask again", scope)).toEqual({
    prompt: " ask again",
    choice: { toolSet: ["ScheduleWakeup"] },
  });
  expect(turn("/wake ", scope)).toBeUndefined();
  expect(turn("/report ", scope)).toBeUndefined();
  const page = "https://example.com/";
  const text = page + " test";
  expect(turn("/fetch " + text, { ...scope, fetchPage: page })).toEqual({
    prompt: text,
    choice: { webFetch: page },
  });
  expect(turn("/fetch " + text, scope)).toBeUndefined();
  expect(
    turn("/fetch " + text, { ...scope, fetchPage: "https://other.com/" }),
  ).toBeUndefined();
  for (const fetchPage of [
    "https://a/",
    "https://127.0.0.1/",
    "http://example.com/",
    "https://user@example.com/",
    "https://example.com/?id=1",
    "https://example.com/../x",
  ]) {
    expect(
      turn("/fetch " + fetchPage + " test", { ...scope, fetchPage }),
    ).toBeUndefined();
  }
  expect(turn("/monitor shell task", scope, true)?.choice).toEqual({
    monitorShell: true,
  });
  expect(turn("/monitor shell task", scope, false)).toBeUndefined();
  expect(turn("/monitor ws task", scope, true)).toBeUndefined();
  expect(turn("/tools ScheduleWakeup task", scope)?.choice).toEqual({
    toolSet: ["ScheduleWakeup"],
  });
  expect(turn("/tools EnterPlanMode,ExitPlanMode task", scope)?.choice).toEqual(
    {
      toolSet: ["EnterPlanMode", "ExitPlanMode"],
    },
  );
  expect(turn("/deny-tools Glob task", scope)).toBeUndefined();
  expect(turn("/tools none task", scope)?.choice).toEqual({ toolSet: [] });
  expect(turn("/tools Bash task", scope)).toBeUndefined();
  expect(turn("/tools Write,Bash task", scope, true)?.choice).toEqual({
    toolSet: ["Write", "Bash"],
  });
  for (const tools of [
    "ToolSearch",
    "Read,ToolSearch",
    "EnterPlanMode",
    "ExitPlanMode",
    "ScheduleWakeup,Read",
    "ScheduleWakeup,ScheduleWakeup",
    "EnterPlanMode,ExitPlanMode,Write",
    "none,Read",
    "Read,Read",
    "read",
    "Read,",
    "Unknown",
  ])
    expect(turn("/tools " + tools + " task", scope, true)).toBeUndefined();
});
test("local actions need an explicit resumed selection and cannot become text", () => {
  const scope = {
    agents: [],
    styles: [],
    limit: 1,
    auto: false,
    resumed: true,
    sessionActions: [
      "color",
      "goal",
      "rename",
      "recap",
      "list-agents",
      "code-review",
    ],
  };
  for (const [draft, part] of [
    [
      "/code-review text Python: n = 3 - 1",
      { name: "code-review", argument: "text Python: n = 3 - 1" },
    ],
    ["/recap", { name: "recap" }],
    ["/list-agents", { name: "list-agents" }],
    ["/goal status", { name: "goal" }],
    ["/goal run Reply OK", { name: "goal", argument: "run Reply OK" }],
    ["/goal clear", { name: "goal", argument: "clear" }],
    ["/rename Atlas 1", { name: "rename", argument: "Atlas 1" }],
    ["/color pink", { name: "color", argument: "pink" }],
  ] as const) {
    expect(turn(draft, scope)).toEqual({
      native: { type: "native_command", ...part },
    });
    expect(turn(draft, { ...scope, resumed: false })).toBeUndefined();
    expect(turn(draft, { ...scope, sessionActions: [] })).toBeUndefined();
  }
  for (const draft of [
    "/code-review text ",
    "/code-review other",
    "/code-review text  two",
    "/code-review text /goal",
    "/code-review text a @example.txt",
    "/code-review text a  b",
    "/code-review text a`b",
    "/code-review text a\nb",
    "/code-review text a ",
    "/recap extra",
    "/list-agents extra",
    "/goal",
    "/goal run",
    "/goal run CLEAR",
    "/goal run /clear",
    "/goal run  test",
    "/rename ",
    "/rename /edit",
    "/color white",
    "/color red\nextra",
  ])
    expect(turn(draft, scope)).toBeUndefined();
});
test("Claude launch options preserve the task and validate scope and units", () => {
  const scope = {
    agents: ["general-purpose"],
    styles: [],
    limit: 0,
    auto: false,
  };
  for (const [command, choice] of [
    ["/system outline", { systemPreset: "outline" }],
    ["/append outline", { appendPreset: "outline" }],
    ["/bare on", { bare: true }],
    ["/dynamic off", { excludeDynamic: true }],
    ["/budget 1", { budgetMicros: 1 }],
    ["/budget 1000000", { budgetMicros: 1000000 }],
    ["/prompts host", { permissionPrompts: "host" }],
    ["/receipt on", { replayUser: true }],
    ["/language Chinese", { language: "Chinese" }],
    ["/delegate general-purpose", { delegate: "general-purpose" }],
  ] as const)
    expect(turn(command + "  a\nb", scope)).toEqual({
      prompt: " a\nb",
      choice,
    });
  expect(
    turn("/delegate general-purpose task", { ...scope, agents: [] }),
  ).toBeUndefined();
  for (const cmd of [
    "/bare off",
    "/dynamic on",
    "/budget 01",
    "/budget 1.2",
    "/budget +1",
    "/budget 0",
    "/budget 1000001",
    "/system raw",
    "/append raw",
    "/receipt off",
    "/prompts none",
    "/delegate Plan",
  ])
    expect(turn(cmd + " task", scope)).toBeUndefined();
});

test("file restores and direct MCP controls require a specific live selection", () => {
  const scope = {
    agents: [],
    styles: [],
    limit: 1,
    auto: false,
    resumed: true,
  };
  const item = {
    name: "mcp__atlas__ping",
    generation: "1".repeat(64),
    resource: "ui://atlas/receipt",
  };
  expect(turn("/read-state latest task more", scope)).toEqual({
    prompt: "task more",
    choice: { readState: "latest" },
  });
  expect(
    turn("/read-state latest task", { ...scope, resumed: false }),
  ).toBeUndefined();
  expect(turn("/read-state file task", scope)).toBeUndefined();
  expect(turn("/checkpoint on write", scope)?.choice).toEqual({
    fileCheckpoint: true,
  });
  for (const [draft, choice] of [
    ["/rewind latest", { rewindFiles: "latest" }],
    ["/mcp-read " + item.name, { mcpRead: item }],
    ["/mcp-reconnect " + item.name, { mcpReconnect: item }],
    ["/mcp-call " + item.name + " {}", { mcpCall: item }],
  ] as const) {
    expect(turn(draft, scope, false, [item])?.choice).toEqual(choice);
    expect(
      turn(draft, { ...scope, resumed: false }, false, [item]),
    ).toBeUndefined();
    expect(turn(draft + " more", scope, false, [item])).toBeUndefined();
  }
  expect(
    turn("/mcp-read " + item.name, scope, false, [
      { ...item, resource: "ui://other/receipt" },
    ]),
  ).toBeUndefined();
});

test("skills require a live built-in and preserve unambiguous arguments", () => {
  const scope = {
    agents: [],
    styles: [],
    limit: 1,
    auto: false,
    resumed: true,
    builtinSkills: ["dataviz", "custom"],
  };
  expect(turn("/root libs/src task", scope)?.choice).toEqual({
    repoRoot: "libs/src",
  });
  for (const path of [
    "/src",
    "../src",
    "a//b",
    ".git",
    "a/./b",
    "a.".repeat(150),
  ])
    expect(turn("/root " + path + " task", scope)).toBeUndefined();
  expect(turn("/init project task", scope)).toBeUndefined();
  expect(turn("/init project task", { ...scope, projectGuide: true })).toEqual({
    prompt: "task",
    choice: { projectGuide: true },
  });
  for (const skill of ["doctor", "update-config", "loop", "run"]) {
    const entry = "/skill " + skill + " task";
    expect(turn(entry, { ...scope, builtinSkills: [skill] })).toEqual({
      prompt: "task",
      choice: { skill },
    });
    expect(turn(entry, scope)).toBeUndefined();
  }
  for (const skill of ["debug", "code-review"]) {
    expect(
      turn("/skill " + skill + " task", { ...scope, builtinSkills: [skill] }),
    ).toBeUndefined();
  }
  expect(
    turn("/init project inspect @example.txt", {
      ...scope,
      projectGuide: true,
    }),
  ).toBeUndefined();
  expect(turn("/skill dataviz inspect @example.txt", scope)).toBeUndefined();
  const prefix = "/skill dataviz ";
  const prompt = 'A  "line"\nsecond';
  expect(turn(prefix + prompt, scope)).toEqual({
    prompt,
    choice: { skill: "dataviz" },
  });
  expect(
    turn(prefix + prompt, { ...scope, builtinSkills: [] }),
  ).toBeUndefined();
  expect(turn("/skill custom task", scope)).toBeUndefined();
  for (const bad of [
    " x",
    "x ",
    "/x",
    "x\0y",
    "x\ry",
    "x</command-name>",
    "字".repeat(5500),
  ])
    expect(turn(prefix + bad, scope)).toBeUndefined();
});

test("Config ties public fields to their reported sources without values", () => {
  const sample = {
    resumed: false,
    forkPending: false,
    style: "default",
    styles: ["default"],
    appliedEffort: "low",
    agents: [],
    commands: 0,
    mcpServers: 0,
    settings: ["flagSettings"],
  };
  const group = { fields: ["env", "permissions"], hidden: 1 };
  const read = (groups: unknown[]) =>
    claudeSession({ ...sample, listing: { kind: "config", groups } });
  expect(read([group, group]).listing?.kind).toBe("config");
  expect(read([{ fields: ["$schema"], hidden: 0 }, group]).listing?.kind).toBe(
    "config",
  );
  const withLayers = (layers: unknown) =>
    claudeSession({
      ...sample,
      listing: { kind: "config", groups: [group, group], layers },
    });
  const valid = {
    state: "read",
    groups: [group, null, group, group],
    effective: group,
    filtered: true,
    denied: false,
    warnings: 0,
  };
  expect(withLayers(valid).listing).toMatchObject({ layers: valid });
  const notReturned = [["deniedModels"], [], [], []];
  const report = withLayers({ ...valid, notReturned });
  expect(report.listing).toMatchObject({ layers: { notReturned } });
  expect(
    claudeRows(report, "model", translator(languages[0]), "deniedmodels").map(
      ([, row]) => row,
    ),
  ).toContain("SDK User · Not returned under this name · deniedModels");
  expect(withLayers({ state: "unavailable" }).listing).toMatchObject({
    layers: { state: "unavailable" },
  });
  for (const query of ["sdk local", "config", ""]) {
    const rows = claudeRows(
      withLayers({ state: "unavailable" }),
      "model",
      translator(languages[0]),
      query,
    );
    expect(
      rows.filter(([, s]) => s.includes("File check unavailable")),
    ).toHaveLength(1);
    expect(rows[0]?.[1]).toContain("File check unavailable");
  }
  for (const bad of [
    null,
    { ...valid, state: "unavailable" },
    { ...valid, value: "private" },
    { ...valid, groups: [group, null] },
    { ...valid, effective: { fields: ["private"], hidden: 0 } },
    { ...valid, denied: 1 },
    ...[
      null,
      [[]],
      [["env"], [], [], []],
      [[], ["model"], [], []],
      [["private"], [], [], []],
      [["model", "model"], [], [], []],
      [["model", "agent"], [], [], []],
    ].map((notReturned) => ({ ...valid, notReturned })),
    { ...valid, warnings: 1025 },
  ])
    expect(() => withLayers(bad)).toThrow();
  for (const bad of [
    [group],
    [group, { ...group, value: "secret" }],
    [group, { ...group, fields: ["private"] }],
    [group, { ...group, fields: ["model", "model"] }],
  ])
    expect(() => read(bad)).toThrow();
});
test("Native command inspection explains scope without introducing actions", () => {
  const listing = {
    kind: "commands",
    names: ["insights", "fast", "heapdump", "new-command"],
    hidden: 2,
  };
  const report = claudeSession({
    resumed: false,
    forkPending: false,
    style: "default",
    styles: ["default"],
    appliedEffort: "low",
    agents: [],
    commands: 4,
    mcpServers: 0,
    settings: [],
    listing,
  });
  const rows = claudeRows(
    report,
    "model",
    translator(languages[0]),
    "commands",
  ).map(([, row]) => row);
  expect(
    rows.some((row) => row.includes("insights") && row.includes("history")),
  ).toBe(true);
  expect(
    rows.some((row) => row.includes("fast") && row.includes("Unavailable")),
  ).toBe(true);
  expect(
    rows.some((row) => row.includes("heapdump") && row.includes("secrets")),
  ).toBe(true);
  expect(rows.some((row) => row.includes("new-command"))).toBe(true);
  expect(rows.join(" ")).not.toContain("team-onboarding");
});
test("Host inspection cannot forward credentials or assert unrestricted access", () => {
  const sample = {
    resumed: false,
    forkPending: false,
    style: "default",
    styles: ["default"],
    appliedEffort: "low",
    agents: [],
    commands: 0,
    mcpServers: 0,
    settings: [],
  };
  const listing = {
    kind: "host",
    login: "environmentKey",
    restricted: true,
    version: "2.1.353",
  };
  const check = (row: unknown) =>
    claudeSession({ ...sample, listing: row }).listing;
  for (const state of ["verified", "disabled", "unavailable"]) {
    const rows = claudeRows(
      claudeSession({ ...sample, listing: { kind: "sdk", state } }),
      "model",
      translator(languages[0]),
      "sdk",
    ).map(([, row]) => row);
    expect(rows.join(" ")).not.toContain("Check settings and policy");
    expect(rows.some((row) => row.includes("No model usage"))).toBe(
      state === "verified",
    );
    expect(check({ kind: "sdk", state })).toEqual({ kind: "sdk", state });
    expect(() => check({ kind: "sdk", state, account: "private" })).toThrow();
    expect(() => check({ kind: "sdk", state: { [state]: null } })).toThrow();
  }
  for (const state of ["verified", "disabled", "unavailable"]) {
    const value = { kind: "builtins", state };
    expect(check(value)).toEqual(value);
    expect(() => check({ ...value, tools: [] })).toThrow();
    const report = claudeSession({ ...sample, listing: value });
    const rows = claudeRows(
      report,
      "model",
      translator(languages[0]),
      "builtins",
    ).map(([, row]) => row);
    expect(
      rows.some((row) => row.includes("Tool · Missing · PowerShell")),
    ).toBe(state === "verified");
    expect(
      rows.some((row) => row.includes("Tool · Listed · Agent (Task)")),
    ).toBe(state === "verified");
    expect(
      rows.some((row) =>
        row.includes("Startup · Listed · interrupt_receipt_v1"),
      ),
    ).toBe(state === "verified");
    expect(
      rows.some((row) => row.includes("Handshake · Missing · quick_reply_v1")),
    ).toBe(state === "verified");
  }
  for (const listing of [{ kind: "mcp", tools: [] }, { kind: "mcpDisabled" }]) {
    const report = claudeSession({ ...sample, listing });
    const shown = claudeRows(
      report,
      "model",
      translator(languages[0]),
      "mcp__atlas__ping",
    );
    expect(shown[0]?.[0]).toBe(listing.kind);
    expect(shown.some(([, value]) => value.includes("operator"))).toBe(true);
  }
  for (const kind of ["sdk", "builtins", "cli"]) {
    for (const state of ["unavailable", "disabled"]) {
      const report = claudeSession({ ...sample, listing: { kind, state } });
      for (const query of ["quick_reply_v1", "prewarm", kind, ""]) {
        const shown = claudeRows(
          report,
          "model",
          translator(languages[0]),
          query,
        );
        expect(shown[0]?.[0]).toBe(kind);
        expect(shown.filter(([k]) => k === kind)).toHaveLength(1);
      }
    }
  }
  const isolated = claudeSession({
    ...sample,
    listing: { kind: "cli", state: "verified" },
  });
  const shown = claudeRows(isolated, "model", translator(languages[0]), "cli")
    .filter(([k]) => k === "cli")
    .map(([, s]) => s);
  for (const action of [
    "auth status",
    "auto-mode",
    "mcp add",
    "mcp remove",
    "marketplace",
    "plugin init",
    "plugin eval",
    "uninstall",
  ])
    expect(shown.some((s) => s.includes(action))).toBe(true);
  expect(() =>
    claudeSession({
      ...sample,
      listing: { kind: "cli", state: "verified", tools: [] },
    }),
  ).toThrow();
  const controls = { kind: "sdk", state: "verified", controls: true };
  const showControls = (listing: unknown) =>
    claudeRows(
      claudeSession({ ...sample, listing }),
      "model",
      translator(languages[0]),
      "sdk",
    )
      .map(([, row]) => row)
      .join(" ");
  expect(showControls({ kind: "sdk", state: "verified" })).not.toContain(
    "set_color",
  );
  for (const key of [
    "set_color",
    "cancel_async_message",
    "rename_session",
    "set_has_subscribers",
  ])
    expect(showControls(controls)).toContain(key);
  for (const change of [
    { state: "disabled" },
    { state: "unavailable" },
    { kind: "builtins" },
    { controls: false },
    { controls: null },
    { controls: 1 },
    { controls: "true" },
  ]) {
    expect(() => check({ ...controls, ...change })).toThrow();
  }
  expect(showControls(controls)).not.toContain("argv");
  const launch = { ...controls, launch: true };
  for (const key of [
    "argv",
    "initialize",
    "safe mode",
    "abortController",
    "supportedDialogKinds",
  ])
    expect(showControls(launch)).toContain(key);
  for (const change of [
    { state: "disabled" },
    { state: "unavailable" },
    { kind: "builtins" },
    { controls: false },
    { launch: null },
    { launch: 1 },
    { launch: "true" },
    { launch: false },
    { extra: true },
  ]) {
    expect(() => check({ ...launch, ...change })).toThrow();
  }
  expect(() =>
    check({ kind: "sdk", state: "verified", launch: true }),
  ).toThrow();
  expect(() => check({ kind: "sdk", state: "unknown" })).toThrow();
  expect(check({ ...listing, help: "verified" })).toMatchObject({
    help: "verified",
  });
  const report = claudeSession({
    ...sample,
    listing: { ...listing, help: "verified" },
  });
  const results = (query: string) =>
    claudeRows(report, "model", translator(languages[0]), query).map(
      ([, label]) => label,
    );
  expect(results("AUTH STATUS")).toContain("claude auth status --help");
  expect(results("claude plugin list").join(" ")).toContain(
    "enrolled manifests",
  );
  expect(
    results("auth status").every((label) => label.includes("auth status")),
  ).toBe(true);
  expect(
    results("--marketplace").every((label) => label.includes("plugin")),
  ).toBe(true);
  expect(results("xyz123xyz")).toEqual([]);
  for (const help of [null, "other", {}, false])
    expect(() => check({ ...listing, help })).toThrow();
  const plugins = { kind: "plugins", held: false, names: [], errors: 0 };
  const pair = { plugin: "passed", marketplace: "refused" };
  expect(check({ ...plugins, manifests: pair })).toMatchObject({
    manifests: pair,
  });
  for (const manifests of [
    null,
    {},
    { ...pair, plugin: "yes" },
    { ...pair, error: "private" },
  ])
    expect(() => check({ ...plugins, manifests })).toThrow();
  expect(claudeSession({ ...sample, listing }).listing?.kind).toBe("host");
  const aliases = {
    kind: "models",
    names: ["default:selected", "custom/model:1 → custom/model:1"],
  };
  expect(check(aliases)).toEqual(aliases);
  expect(() => check({ kind: "models", names: ["missing"] })).toThrow();
  expect(() => check({ kind: "styles", names: aliases.names })).toThrow();
  const withoutVersion = { ...listing, version: null, help: "verified" };
  expect(check(withoutVersion)).toMatchObject({
    version: null,
    help: "verified",
    login: "environmentKey",
  });
  expect(check({ ...listing, version: "2.1.354" })).toMatchObject({
    version: "2.1.354",
  });
  expect(check({ ...listing, login: "token" })).toMatchObject({
    kind: "host",
    login: "token",
  });
  for (const patch of [
    { account: "private" },
    { restricted: false },
    { version: "2.1.354\nprivate" },
    { login: "other" },
  ])
    expect(() =>
      claudeSession({ ...sample, listing: { ...listing, ...patch } }),
    ).toThrow();
});

test("history is limited to native aggregate records on a resumed binding", () => {
  const session = {
    resumed: true,
    historyProbe: true,
    forkPending: false,
    style: "default",
    styles: ["default"],
    appliedEffort: "low",
    agents: [],
    commands: 0,
    mcpServers: 0,
    settings: [],
  };
  const skillHint = (name: string, builtinSkills: string[] = []) =>
    commandHint(
      "skill",
      claudeSession({ ...session, builtinSkills }),
      undefined,
      false,
      translator(languages[0]),
      "/skill " + name + " task",
    );
  for (const name of ["update-config", "doctor", "loop", "run"]) {
    expect(skillHint(name, ["dataviz"])).toContain("/status");
    expect(skillHint(name)).toContain("Unavailable");
  }
  expect(skillHint("debug")).toContain("logs on the host");
  expect(skillHint("code-review")).toContain("separate review agent");
  expect(skillHint("update-config", ["update-config"])).toContain(
    "large settings schema",
  );
  expect(skillHint("loop", ["loop"])).toContain("No repeat");
  expect(skillHint("run", ["run"])).toContain("No shell command");
  expect(skillHint("doctor", ["doctor"])).toContain("No tools");
  const titleHint = (locale: "en" | "zh") =>
    commandHint(
      "native-title",
      claudeSession(session),
      undefined,
      false,
      translator(languages[locale === "en" ? 0 : 1]),
    );
  expect(titleHint("en")).toContain("Start with");
  expect(titleHint("zh")).toContain("首字符");
  const legacy: Partial<typeof session> = { ...session };
  const records = {
    kind: "records",
    messages: 3,
    agents: 1,
    children: 2,
    replies: 1,
  };
  expect(claudeSession({ ...session, listing: records }).listing).toEqual(
    records,
  );
  for (const listing of [
    { ...records, branchPreview: null },
    { ...records, branchPreview: "saved" },
    { ...records, children: 0 },
    { ...records, agents: 0 },
    { ...records, replies: 3 },
    { ...records, users: 1 },
    { ...records, messages: 4097 },
  ])
    expect(() => claudeSession({ ...session, listing })).toThrow();
  expect(() =>
    claudeSession({ ...legacy, historyProbe: false, listing: records }),
  ).toThrow();
  for (const branchPreview of ["verified", "unavailable"]) {
    const listing = { ...records, branchPreview };
    expect(claudeSession({ ...session, listing }).listing).toEqual(listing);
  }
  delete legacy.historyProbe;
  expect(claudeSession(legacy).resumed).toBe(true);
  const fetchPage = "https://example.com/guide/index.html";
  expect(claudeSession({ ...legacy, fetchPage }).fetchPage).toBe(fetchPage);
  for (const bad of [
    null,
    false,
    "https://127.0.0.1/",
    "http://example.com/",
    "https://example.com/?secret",
  ])
    expect(() => claudeSession({ ...legacy, fetchPage: bad })).toThrow();
  expect(claudeSession(legacy).historyProbe).toBe(false);
  const listing = {
    kind: "history",
    users: 1,
    assistants: 2,
    agents: 1,
    archived: false,
  };
  expect(() =>
    claudeSession({ ...session, historyProbe: undefined, listing }),
  ).toThrow();
  expect(() =>
    claudeSession({
      ...session,
      listing: { kind: "historyUnavailable", message: "private" },
    }),
  ).toThrow();
  const details = claudeRows(
    claudeSession({ ...session, listing }),
    "model",
    translator(languages[0]),
  ).filter(([key]) => key === "history");
  expect(details.map(([, text]) => text)).toEqual([
    "Active",
    "User records 1 · Assistant records 2",
    "Subagent histories 1",
    "/records verifies copies in memory without saving them",
  ]);
  expect(claudeSession({ ...session, listing }).listing).toEqual(listing);
  expect(() =>
    claudeSession({ ...session, resumed: false, listing }),
  ).toThrow();
  for (const patch of [
    { agents: 257 },
    { users: 4096 },
    { summary: "private" },
    { users: 0, assistants: 0 },
    { archived: 1 },
  ])
    expect(() =>
      claudeSession({ ...session, listing: { ...listing, ...patch } }),
    ).toThrow();
});

test("native history edits require an explicit writable observation", () => {
  const scope = {
    resumed: true,
    agents: [],
    styles: [],
    limit: 1,
    auto: false,
  };
  const writable = {
    ...scope,
    listing: { kind: "history", archived: false, tagged: false },
  };
  const changed = {
    ...scope,
    listing: { kind: "history", archived: true, tagged: true },
  };
  expect(turn("/native-title Atlas 2", scope)).toBeUndefined();
  for (const title of [
    "_Title",
    "-Title",
    "Title ",
    "Title?",
    "a".repeat(81),
  ]) {
    expect(turn("/native-title " + title, writable)).toBeUndefined();
  }
  expect(turn("/native-title 测试_2", writable)).toHaveProperty("native");
  for (const info of [changed, writable]) {
    expect(turn("/native-title Atlas 2", info)).toEqual({
      native: {
        type: "native_command",
        name: "native-title",
        argument: "Atlas 2",
      },
    });
    expect(turn("/native-title  extra", info)).toBeUndefined();
  }
  for (const draft of ["/native-tag Atlas 1", "/native-archive"]) {
    expect(turn(draft, scope)).toBeUndefined();
    expect(turn(draft, changed)).toBeUndefined();
    expect(turn(draft, writable)).toHaveProperty("native");
  }
  for (const draft of ["/native-untag", "/native-unarchive"]) {
    expect(turn(draft, writable)).toBeUndefined();
    expect(turn(draft, changed)).toHaveProperty("native");
  }
  for (const draft of [
    "/native-tag",
    "/native-tag x\ny",
    "/native-archive other",
    "/native-delete",
  ])
    expect(turn(draft, writable)).toBeUndefined();
});

import { historyTarget, reason, recheckInspection } from "./Capabilities";
test("shows history recheck guidance without hiding an authorization failure", () => {
  for (const entry of ["records", "history"]) {
    expect(
      reason("unavailable", translator(languages[0]), "Claude Code", entry),
    ).toContain("history");
    expect(
      reason("denied", translator(languages[0]), "Claude Code", entry),
    ).toContain("Access denied");
  }
  expect(
    reason("unavailable", translator(languages[0]), "Claude Code", "host"),
  ).not.toContain("history");
});

test("Claude checks keep the selected operation regardless of the filter", () => {
  expect(
    reason("unavailable", translator(languages[0]), "Claude Code", ""),
  ).toContain("history");
  for (const current of ["", ...inspections.map((item) => item.name)]) {
    expect(recheckInspection("Claude Code", current, true)).toBe(current);
    expect(historyTarget("Claude Code", current, "mcp", true)).toBeUndefined();
  }
  for (const name of ["history", "records"]) {
    expect(recheckInspection("Claude Code", name, false)).toBe("");
    expect(historyTarget("Claude Code", "", name, false)).toBeUndefined();
    expect(historyTarget("Claude Code", "", name.toUpperCase(), true)).toBe(
      name,
    );
    expect(historyTarget("Claude Code", "version", name, true)).toBeUndefined();
    for (const item of inspections.filter(({ query }) => !query)) {
      expect(historyTarget("Claude Code", item.name, name, true)).toBe(name);
    }
    expect(historyTarget("Codex", "", name, true)).toBeUndefined();
  }
  expect(historyTarget("Claude Code", "history", "records", true)).toBe(
    "records",
  );
  expect(historyTarget("Claude Code", "records", "history", true)).toBe(
    "history",
  );
});

import { choices, piCommands, piPart } from "./structured";

test("Pi routes share one entry and preserve exact local arguments", () => {
  expect(new Set(piCommands.map((row) => row.name)).size).toBe(10);
  for (const entry of piCommands) {
    const arg = entry.kind === "tree" ? "3 summary" : "list";
    expect(piPart(entry.name, "/" + entry.name + " " + arg)).toEqual(
      entry.action
        ? { type: "native_command", name: entry.name, argument: arg }
        : undefined,
    );
    for (const suffix of ["", " ", "  list", " list\nmore"])
      expect(piPart(entry.name, "/" + entry.name + suffix)).toBeUndefined();
  }
});
import { inspections, lookupQuery } from "./claudeSession";

test("bundled selectors preserve prompts and bind only exact arguments", () => {
  const scope = { agents: [], styles: [], limit: 0, auto: false };
  const names = [...inspections, ...choices].map((item) => item.name);
  expect(new Set(names).size).toBe(names.length);
  for (const item of inspections) {
    expect(lookupQuery(item.name)).toBe(item.query);
    expect(lookupQuery(item.name + "&extra")).toBe("");
  }
  for (const { name, presets } of choices) {
    if (!presets) continue;
    for (const { argument, choice } of presets) {
      expect(turn(`/${name} ${argument}  text`, scope)).toEqual({
        choice,
        prompt: " text",
      });
    }
    expect(turn(`/${name} invalid text`, scope)).toBeUndefined();
    expect(turn(`/${name} ${presets[0]?.argument} `, scope)).toBeUndefined();
  }
  expect(turn("/language English  text", scope)).toEqual({
    choice: { language: "English" },
    prompt: " text",
  });
});

test("Codex keeps inspections separate from explicit mutations", () => {
  for (const [query, action] of [
    ["goal", "goal set example"],
    ["goal", "goal clear"],
    ["memory", "memory off"],
  ]) {
    expect(codexArgument(query!)?.syntax).toBe("none");
    expect(codexArgument(action!)?.method).toBeDefined();
    expect(codexArgument(action!)?.method).not.toBe(
      codexArgument(query!)?.method,
    );
  }
  for (const invalid of [
    "thread/delete",
    "goal set  two",
    "goal clear now",
    "history other",
    "review\nrename bad",
  ])
    expect(codexArgument(invalid)).toBeUndefined();
});

test("Codex completions describe the enabled native route", () => {
  for (const route of codexCommands)
    expect(
      describeCommand(
        route.name,
        "/",
        translator(languages[0]),
        (id) => id === route.feature,
      ),
    ).toBe(route.hint.en);
});

test("AGY accepts one planning task or closed JSON request without a Claude session", () => {
  expect(turn("/mode plan  task", undefined)).toEqual({
    prompt: " task",
    choice: { permissionMode: "plan" },
  });
  expect(turn("/json n:integer task", undefined)).toEqual({
    prompt: "task",
    choice: { outputFields: { n: "integer" } },
  });
  for (const draft of [
    "/mode auto test",
    "/mode plan   ",
    "/json n:object task",
    "/agent Plan task",
  ]) {
    expect(turn(draft, undefined)).toBeUndefined();
  }
});

test("ACP preserves opaque model IDs with or without a provider", () => {
  for (const id of ["one", "provider/model", "peer/org/test:1"])
    expect(() => checkAcpTarget(id, "default")).not.toThrow();
  for (const id of ["", "-flag", "bad id", "/missing", "peer//model"])
    expect(() => checkAcpTarget(id, "default")).toThrow();
  expect(() => checkAcpTarget("one", "high")).toThrow();
});

test("explains ACP recovery only after an authorized reply", () => {
  expect(reason("unavailable", translator(languages[0]), "ACP")).toContain(
    "original history",
  );
  expect(reason("denied", translator(languages[0]), "ACP")).toContain(
    "Access denied",
  );
});

test("Tool suggestions distinguish Grok from Claude before completion", () => {
  const hint = (provider: string, zh = false) =>
    describeCommand(
      "tools",
      "/too",
      translator(languages[zh ? 1 : 0]),
      undefined,
      provider,
    );
  expect(hint("grok")).toBe("Grok · one tool and task");
  expect(hint("grok", true)).toBe("Grok · 单个工具和任务");
  expect(hint("claude")).toBe("Select tools · names and task");
});

test("Grok accepts a single named operation and no arbitrary tool flags", () => {
  for (const name of [
    "grep",
    "list_dir",
    "todo_write",
    "web_fetch",
    "ask_user_question",
  ]) {
    expect(turn("/tools " + name + " public task", undefined)).toEqual({
      prompt: "public task",
      choice: { toolSet: [name] },
    });
  }
  for (const draft of [
    "/tools grep,Read test",
    "/tools --allow test",
    "/tools web_fetch  ",
    "/tools Read test",
  ])
    expect(turn(draft, undefined)).toBeUndefined();
});
