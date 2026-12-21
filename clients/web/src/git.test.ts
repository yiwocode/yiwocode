import { test, expect } from "vitest";
import { parsePreview, receipt, treePlan, type Plan } from "./git";
const head = "a".repeat(40),
  digest = "b".repeat(64),
  workspace = "c".repeat(32);
const file = { path: "a", change: "M", digest };
const plan: Plan = {
  action: "commit",
  paths: ["a"],
  message: "exact ",
  revision: 7,
};
const source = {
  head,
  branch: "main",
  revision: 7,
  files: [],
  list: [],
  staged: [{ ...file, original: null, scope: "staged" as const }],
};
const data = {
  plan,
  workspaceId: workspace,
  repositoryId: digest,
  previewId: workspace,
  indexDigest: digest,
  worktreeDigest: digest,
  branch: "main",
  head,
  targetOid: head,
  staged: [file],
  changes: [file],
  treeId: head,
  author: { name: "User", email: "e@example.invalid" },
  risks: ["hooksDisabled", "externalWriters"],
  expiresAt: "2030-03-05T04:00:00Z",
};
test("confirmation requires the exact preview, full staged set and supported risks", () => {
  expect(parsePreview(data, workspace, plan, source).plan).toEqual(plan);
  for (const other of [
    { plan: { ...plan, message: "exact" } },
    { plan: { ...plan, paths: ["b"] } },
    { plan: { ...plan, force: true } },
    { head: null },
    { workspaceId: "d".repeat(32) },
    { staged: [] },
    { changes: [] },
    { changes: [{ ...file, digest: "d".repeat(64) }] },
    { risks: [...data.risks, "executionUnavailable"] },
  ]) {
    expect(() =>
      parsePreview({ ...data, ...other }, workspace, plan, source),
    ).toThrow();
  }
});
test("a commit receipt must match the key, revision and outcome", () => {
  const reply = {
    revision: 7,
    state: "completed",
    requestId: "k",
    commitId: head,
  };
  expect(receipt(reply, "k", plan).commit).toBe(head);
  for (const delta of [
    { requestId: "q" },
    { revision: 8 },
    { state: "failed" },
    { state: "unknown" },
    { commitId: null },
  ])
    expect(() => receipt({ ...reply, ...delta }, "k", plan)).toThrow();
});
test("managed worktree plans reject foreign paths and option names", () => {
  for (const branch of [
    "..",
    "topic/../a",
    "--force",
    "dir/.hidden",
    "main.lock",
    "/tmp/a",
  ]) {
    expect(() =>
      treePlan({ action: "create", branch, expectedOid: head }),
    ).toThrow();
  }
});
