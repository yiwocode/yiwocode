import { expect, test } from "vitest";
import { parseReview, pathOf } from "./workspace";

test("workspace paths and cursors stay inside the selected directory", () => {
  for (const name of [
    "../bad",
    "a//b",
    "c:\\tmp",
    "/root",
    "dir/con.txt",
    "a\u202eb",
    "last.",
  ])
    expect(() => pathOf(name)).toThrow();
  expect(pathOf("src/例 + a.ts")).toBe("src/例 + a.ts");
  expect(() =>
    parseReview(
      { kind: "tree", path: "", cursor: "YQ" },
      { items: [], nextCursor: "YQ" },
    ),
  ).toThrow();
  expect(() =>
    parseReview(
      { kind: "search", path: "src", q: "query" },
      { items: [{ path: "src2/file", offset: 0 }], nextCursor: null },
    ),
  ).toThrow();
});

test("text offsets use UTF-8 bytes and binary pages never render text", () => {
  const file = { kind: "file", path: "file", offset: 0 } as const;
  const page = { kind: "text", size: 7, text: "文", offset: 0, nextOffset: 3 };
  expect(parseReview(file, page)).toMatchObject({ next: 3, content: "文" });
  expect(() => parseReview(file, { ...page, nextOffset: 1 })).toThrow();
  expect(
    parseReview(file, { kind: "binary", size: 7, text: "private" }),
  ).toEqual({ kind: "binary", path: "file", size: 7 });
});

test("patches match the selected side, path and observed revision", () => {
  const query = {
    kind: "diff",
    scope: "staged",
    path: "file",
    revision: 5,
  } as const;
  const page = { ...query, binary: false, patch: "+abc" };
  for (const change of [
    { scope: "worktree" },
    { path: "other" },
    { revision: 6 },
  ])
    expect(() => parseReview(query, { ...page, ...change })).toThrow();
  expect(parseReview(query, { ...page, binary: true })).toMatchObject({
    patch: null,
  });
});

test("conflicting evidence stays unknown, and history can continue after an empty page", () => {
  const query = { kind: "history" } as const;
  const item = {
    seq: 2,
    source: "unknown",
    path: "mixed.txt",
    fixture: true,
    evidence: ["toolReport", "external"],
  };
  expect(parseReview(query, { items: [], nextCursor: "32" })).toMatchObject({
    next: "32",
  });
  expect(parseReview(query, { items: [item], nextCursor: null })).toMatchObject(
    { items: [item] },
  );
  expect(() =>
    parseReview(query, {
      items: [{ ...item, source: "external" }],
      nextCursor: null,
    }),
  ).toThrow();
});

test("text pages use server line metadata with monotone previous offsets", () => {
  const file = { kind: "file", path: "file", offset: 7 } as const;
  const page = {
    kind: "text",
    size: 8,
    text: "w",
    offset: 7,
    firstLine: 3,
    previousOffset: 5,
    nextOffset: null,
  };
  expect(parseReview(file, page)).toMatchObject({ firstLine: 3, previous: 5 });
  expect(() => parseReview(file, { ...page, firstLine: 0 })).toThrow();
  expect(() => parseReview(file, { ...page, previousOffset: 7 })).toThrow();
});
