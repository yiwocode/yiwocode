import { test, expect } from "vitest";
import { parseField, parseSettings, changes, projectedLimit } from "./settings";
const count = {
  source: "administrator",
  value: 6,
  default: 4,
  effective: 2,
  effectiveSource: "host",
  hostMax: 2,
  min: 1,
  max: 8,
  editable: true,
  enforced: true,
  activation: "nextAdmission",
};
const boot = {
  source: "default",
  value: "resumeRecoverable",
  default: "resumeRecoverable",
  effective: "historyOnly",
  effectiveSource: "administrator",
  editable: true,
  enforced: true,
  activation: "nextRestart",
  choices: ["historyOnly", "resumeRecoverable"],
};
test("policy metadata is validated before rendering", () => {
  for (const bad of [
    { min: 7 },
    { max: 1 },
    { value: "3" },
    { effective: 5 },
    { hostMax: 0 },
    { activation: "instant" },
    { editable: 1 },
    { source: "default" },
  ])
    expect(() => parseField("activeTurns", { ...count, ...bad })).toThrow();
  for (const bad of [
    { choices: ["invalid"] },
    { choices: ["historyOnly"] },
    { effective: "unknown" },
    { hostMax: 4 },
  ])
    expect(() => parseField("restart", { ...boot, ...bad })).toThrow();
  expect(() =>
    parseSettings({ revision: 1, scope: "server", items: {} }),
  ).toThrow();
});
test("only explicit changed values and resets are submitted", () => {
  const fields = [
    parseField("activeTurns", count),
    parseField("restart", boot),
  ];
  expect(changes(fields, { activeTurns: "6", restart: null })).toEqual({});
  expect(
    changes(fields, { activeTurns: null, restart: "historyOnly" }),
  ).toEqual({ activeTurns: null, restart: "historyOnly" });
  for (const activeTurns of ["", "9", "1.5", "1e1", "-1"])
    expect(() => changes(fields, { activeTurns })).toThrow();
  expect(() => changes(fields, { restart: "unknown" })).toThrow();
});

test("an explicit default caps a larger host count until reset", () => {
  const high = parseField("activeTurns", {
    ...count,
    hostMax: 8,
    effective: 8,
    value: 4,
    source: "default",
  });
  expect(changes([high], {})).toEqual({});
  expect(changes([high], { activeTurns: "4" })).toEqual({ activeTurns: 4 });
  expect(projectedLimit(high, 4)).toBe(4);
  expect(projectedLimit(high, null)).toBe(8);
  const low = parseField("activeTurns", count);
  expect(projectedLimit(low, 6)).toBe(2);
  expect(projectedLimit(low, null)).toBe(2);
});
