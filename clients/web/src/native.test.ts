import { expect, test } from "vitest";
import { available, parseNative } from "./native";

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

test("RPi accepts one fixed text-only target after missing-model recovery", () => {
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
  for (const change of [
    { profiles: [profile] },
    { status: "signedOut" },
    { status: "missingModel" },
    { models: [target, { ...target, id: "sample/other" }] },
    { models: [{ ...target, id: "sample/other/id" }] },
    { models: [{ ...target, id: "missing-provider" }] },
    { models: [{ ...target, id: "-a/b" }] },
    { models: [{ ...target, id: "a/-b" }] },
    { models: [{ ...target, efforts: ["-off"], defaultEffort: "-off" }] },
    { models: [{ ...target, id: "sample/" + "a".repeat(122) }] },
    { models: [{ ...target, inputs: ["text", "image"] }] },
    { models: [{ ...target, efforts: ["off", "high"] }] },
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
  expect(decode(claude).provider).toBe("claude");
  const local = { ...target, id: "deepseek-v4.1-flash-1214" };
  expect(decode({ ...claude, models: [local] }).models).toEqual([local]);
  expect(decode({ ...claude, status: "signedOut", models: [] }).models).toEqual(
    [],
  );
  for (const changes of [
    { version: "other" },
    { models: [{ ...target, id: "different" }] },
    { profiles: [profile] },
    { models: [model] },
  ]) {
    expect(() => decode({ ...claude, ...changes })).toThrow();
  }
});

test("Grok only accepts its host-bound text target", () => {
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
  expect(read({}).models).toEqual([target]);
  expect(read({ status: "signedOut", models: [] }).models).toEqual([]);
  for (const changes of [
    { version: "other" },
    { models: [{ ...target, id: "other" }] },
    { models: [{ ...target, inputs: ["text", "image"] }] },
    { profiles: [profile] },
  ])
    expect(() => read(changes)).toThrow();
});

test("AGY only accepts its host-bound text target", () => {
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
  expect(read({}).models).toEqual([target]);
  expect(read({ status: "signedOut", models: [] }).models).toEqual([]);
  for (const changes of [
    { version: "other" },
    { models: [{ ...target, id: "other" }] },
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
  expect(
    available(read({}), {
      ...profile,
      slot: 0,
      model: target.id,
      effort: "default",
      revision: 17,
    }),
  ).toBe(false);
  expect(read({ status: "signedOut", models: [] }).models).toEqual([]);
  for (const changes of [
    { profileRevision: 0 },
    { profileRevision: undefined },
    { version: "other" },
    { models: [{ ...target, id: "other" }] },
    { models: [{ ...target, inputs: ["text", "image"] }] },
    { profiles: [profile] },
  ])
    expect(() => read(changes)).toThrow();
});

test("Pi SDK accepts one pinned text target and no extension inputs", () => {
  const target = {
    ...report,
    version: "1.11.0",
    profiles: [],
    models: [
      {
        id: "host/alpha",
        inputs: ["text"],
        efforts: ["medium"],
        defaultEffort: "medium",
      },
    ],
  };
  expect(parseNative(target, workspaceId, "pi").provider).toBe("pi");
  for (const change of [
    { version: "1.10.0" },
    { models: [model] },
    { profiles: [profile] },
  ]) {
    expect(() =>
      parseNative({ ...target, ...change }, workspaceId, "pi"),
    ).toThrow();
  }
});
