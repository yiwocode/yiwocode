import { expect, test } from "vitest";
import { reviewHref, reviewRoute } from "./reviewRoute";

const sid = "d".repeat(32);
const base = "#session/" + sid;
const path = "src/例 #1+&%20.ts";

test("links locate a relative file or a side of a diff independently of search and version", () => {
  expect(reviewRoute(base)).toBeUndefined();
  for (const mode of ["files", "review"])
    expect(reviewRoute(base + "/" + mode)).toEqual({ sid, mode });
  for (const query of [
    { kind: "tree", path: "src" },
    { kind: "file", path, offset: 23 },
    { kind: "diff", path, scope: "staged" },
    { kind: "diff", path, scope: "worktree" },
  ] as const) {
    const selected = { ...query, match: "private", revision: 404 };
    const link = reviewHref(sid, selected);
    expect(link).not.toMatch(/private|404|[?&]/);
    expect(reviewRoute(link)).toEqual({
      sid,
      mode: query.kind === "diff" ? "review" : "files",
      query,
    });
  }
  expect(reviewHref(sid, { kind: "tree", path: "" })).toBe(base + "/files");
});

test("malformed targets cannot redirect to an unrelated session or file", () => {
  for (const suffix of [
    "/files/file/0/%2Fhome%2Fprivate",
    "/files/file/0/..%2Fsecret",
    "/files/file/0/a%5Cb",
    "/files/file/-1/name",
    "/files/file/9007199254740992/name",
    "/files/tree/src?token=value",
    "/files/tree/%E0%A4",
    "/review/worktree/",
    "/review/other/README.md",
    "/review/staged/C%3A%5Csrc",
    "/review/staged/a%00b",
    "/review/staged/a/b",
  ])
    expect(reviewRoute(base + suffix)).toBeUndefined();
  expect(reviewRoute(base + "f/review")).toBeUndefined();
  expect(() =>
    reviewHref(sid, { kind: "tree", path: "/home/private" }),
  ).toThrow();
});
