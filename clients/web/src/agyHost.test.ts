import { translator, languages } from "./i18n";
import { expect, test } from "vitest";
import { agyHost, agyRows } from "./agyHost";
test("AGY distinguishes zero from missing quota and filters host fields", () => {
  const b = { group: "Models", window: "5h", remaining: 0 };
  const view = {
    quota: [b],
    plugins: null,
    mcp: { total: 2, enabled: 1, command: "private" },
    conversationListed: true,
    hasAgents: false,
    daemonActive: null,
  };
  const rows = agyRows(agyHost(view), translator(languages[0])).join(" ");
  expect(rows).toContain("0%");
  expect(rows).toContain("First 100 entries · Listed");
  expect(rows).toContain("Unknown");
  expect(rows).not.toContain("private");
  for (const bad of [
    { quota: [b, b] },
    { quota: [{ ...b, remaining: 10001 }] },
    { mcp: { enabled: 3, total: 1 } },
    { hasAgents: 1 },
    { selectedAgent: "atlas-reader", hasAgents: false },
  ]) {
    expect(() => agyHost({ ...view, ...bad })).toThrow();
  }
});
