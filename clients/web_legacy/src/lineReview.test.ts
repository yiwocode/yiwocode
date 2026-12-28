import { expect, test } from "vitest";
import { restoreInputs } from "./turnInputs";
import { lineAt, patchLines, patchStats } from "./lineReview";
import { reviewRoute } from "./reviewRoute";

test("a restored quote cannot silently expand to the entire file", () => {
  const restore = (startLine: number, endLine: number) =>
    restoreInputs({
      items: [
        {
          path: "app.py",
          name: "app.py",
          mediaType: "text/plain",
          size: 32,
          sha256: "b".repeat(64),
          version: "a".repeat(64),
          startLine,
          endLine,
        },
      ],
      effort: "",
      invalid: false,
    }).items[0];
  expect(restore(2, 3)).toMatchObject({ startLine: 2, endLine: 3 });
  expect(() => restore(0, 1)).toThrow();
  expect(() => restore(2, 1)).toThrow();
});

test("diff ranges address the new side only, bound to the displayed file", () => {
  const source = {
    blob: "b".repeat(40),
    content: "头\nnew\n\nlast",
    ref: {
      path: "a",
      name: "a",
      version: "a".repeat(64),
      size: 12,
      mediaType: "text/plain",
      sha256: "a".repeat(64),
    },
  };
  const patch =
    "index aaaaaaa..bbbbbbb 100644\n@@ -1,2 +1,2 @@\n 头\n-old\n+new\n@@ -4 +4 @@\n+last\n";
  expect(patchLines(patch, source).map((i) => i.number)).toEqual([
    undefined,
    undefined,
    1,
    undefined,
    2,
    undefined,
    4,
  ]);
  expect(
    patchLines(patch, { ...source, blob: "a".repeat(40) }).some(
      (l) => l.number,
    ),
  ).toBe(false);
  expect(lineAt(source.content, 4)).toBe(2);
});

test("turn statistics exclude headers and retain changes that begin with signs", () => {
  const diff =
    "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -2,1 +2,2 @@\n--- old\n+++ new\n+more\n@@ -5 +6 @@\n-same\n+else\n";
  expect(patchStats(diff)).toMatchObject({
    added: 3,
    removed: 2,
    excerpt: ["--- old", "+++ new"],
  });
});

test("a reply can target its own report independently of the previously opened turn", () => {
  const sid = "a".repeat(32),
    turn = "b".repeat(32);
  const link = "#session/" + sid + "/review/turn/" + turn;
  expect(reviewRoute(link)).toEqual({ sid, mode: "review", turn });
  expect(reviewRoute("#session/" + sid + "/review/all")).toEqual({
    sid,
    mode: "review",
    turn: "",
  });
  expect(reviewRoute(link + "/extra")).toBeUndefined();
  expect(reviewRoute(link.slice(0, -1))).toBeUndefined();
});
