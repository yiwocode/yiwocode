import { expect, test } from "vitest";
import {
  editable,
  matchesReport,
  changesSince,
  sameCheckout,
} from "./reviewedIndex";
const patch =
  "diff --git a/a b/a\nindex " +
  "a".repeat(40) +
  ".." +
  "b".repeat(40) +
  "\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n";
const live = patch.replace(/^index .+$/m, "index aaaaaaa..bbbbbbb 100644");
const file = {
  path: "a",
  change: "M",
  scope: "staged" as const,
  original: null,
  digest: "c".repeat(64),
};
test("stage this turn requires matching headers, versions and complete changes", () => {
  expect(matchesReport(patch, live)).toBe(true);
  for (const changed of [
    live + "+external\n",
    live.replace("aaaaaaa", "ccccccc"),
    live.replace("100644", "100755"),
    live.replace("+new", "+edit"),
    live + live,
    "",
  ])
    expect(matchesReport(patch, changed)).toBe(false);
});
test("index review preserves exact unchanged rows only", () => {
  const extra = { ...file, path: "notes.md" };
  expect(changesSince([file], [file, extra])).toEqual([extra]);
  expect(
    changesSince([file], [{ ...file, digest: "f".repeat(64) }]),
  ).toHaveLength(1);
  expect(changesSince([file], [])).toEqual([file]);
});

test("matching staged content cannot establish ownership across checkouts", () => {
  const base = { head: "b".repeat(40), branch: "main", staged: [file] };
  expect(sameCheckout(base, base)).toBe(true);
  expect(sameCheckout(base, { ...base, branch: "other" })).toBe(false);
  expect(sameCheckout(base, { ...base, head: "a".repeat(40) })).toBe(false);
});

test("zero-context reports still require the entire edit at the exact lines", () => {
  const reported = patch.replace("-1 +1", "-2,1 +2,1");
  const current = live.replace("-1 +1 @@", "-1,2 +1,2 @@\n context");
  expect(matchesReport(reported, current)).toBe(true);
  expect(matchesReport(patch, current)).toBe(false);
  expect(matchesReport(reported, current + "@@ -4 +4 @@\n-a\n+b\n")).toBe(
    false,
  );
});

test("whole-file writes preserve external and partially staged paths including renames", () => {
  const working = { ...file, scope: "worktree" as const };
  const status = { files: [working], staged: [file] };
  expect(editable(status, working, [])).toBe(false);
  expect(editable(status, file, [file])).toBe(false);
  expect(editable({ ...status, files: [] }, file, [])).toBe(false);
  expect(editable({ ...status, files: [] }, file, [file])).toBe(true);
  expect(
    editable({ ...status, files: [] }, file, [
      { ...file, digest: "f".repeat(64) },
    ]),
  ).toBe(false);
  expect(editable(status, { ...working, path: "b", original: "a" }, [])).toBe(
    false,
  );
});
