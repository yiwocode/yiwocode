import { expect, test } from "vitest";
import { parseInbox } from "./notifications";
const raw = {
  id: "a".repeat(32),
  kind: "success",
  sessionId: "b".repeat(32),
  seq: 5,
  revision: 2,
  recordedAt: 1700000000,
  read: false,
};
test("inbox only retains typed metadata", () => {
  const page = parseInbox({
    items: [{ ...raw, body: "private" }],
    nextCursor: null,
  });
  expect(JSON.stringify(page)).not.toContain("private");
  expect(page.items[0]?.at).toBe(1700000000000);
});
test("reject invalid IDs, times, cursors and duplicate deliveries", () => {
  for (const change of [
    { kind: "auth" },
    { kind: "unknown" },
    { id: ".." },
    { seq: 0 },
    { read: 1 },
    { recordedAt: 9e15 },
    { revision: 0 },
  ]) {
    expect(() =>
      parseInbox({ items: [{ ...raw, ...change }], nextCursor: null }),
    ).toThrow();
  }
  expect(() => parseInbox({ items: [raw, raw], nextCursor: null })).toThrow();
  expect(() => parseInbox({ items: [raw], nextCursor: raw.id })).toThrow();
});
