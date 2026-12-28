import { expect, test } from "vitest";
import { navigation, matches, visit } from "./navigation";
import type { Library } from "./sessions";

const project = {
  id: "a".repeat(32),
  name: "Atlas",
  workspaceId: "b".repeat(32),
};
const first = {
  id: "1".repeat(32),
  workspaceId: project.workspaceId,
  title: "Repair cache",
  shared: false,
  profileId: "codex",
  profileRevision: 1,
  model: "example",
  lastSeq: 3,
  activity: "running",
};
const second = {
  ...first,
  id: "1".repeat(31) + "2",
  activity: "waiting_approval",
};
const library: Library = { projects: [project], sessions: [first, second] };
const branches = new Map([[project.workspaceId, "fix/cache"]]);

test("search keeps duplicate human titles distinct and matches project or branch", () => {
  const entries = navigation(library, new Map());
  expect(new Set(entries.map((x) => x.title)).size).toBe(2);
  for (const query of [" Repair CACHE ", "atlas", "fix/cachE"])
    expect(
      entries.filter((x) => matches(x, query, "all", branches)),
    ).toHaveLength(2);
  expect(
    entries
      .filter((x) => matches(x, "", "running", branches))
      .map((x) => x.session),
  ).toEqual([first]);
  expect(
    entries
      .filter((x) => matches(x, "", "requests", branches))
      .map((x) => x.session),
  ).toEqual([second]);
});

test("only unseen background activity is unread and revoked sessions disappear", () => {
  const seen = new Map<string, number>();
  visit(library, seen, first.id, 3);
  expect(
    navigation(library, seen).filter((x) => matches(x, "", "unread", branches)),
  ).toEqual([]);
  const updated = {
    projects: [project],
    sessions: [first, { ...second, lastSeq: 5 }],
  };
  visit(updated, seen, first.id, 3);
  expect(
    navigation(updated, seen)
      .filter((x) => x.unread)
      .map((x) => x.session.id),
  ).toEqual([second.id]);
  visit(updated, seen, second.id, 5);
  expect(navigation(updated, seen).filter((x) => x.unread)).toEqual([]);
  const revoked = { projects: [], sessions: [first] };
  visit(revoked, seen, first.id, 3);
  expect(seen.has(second.id)).toBe(false);
  expect(
    navigation(revoked, seen).some((x) =>
      matches(x, "fix/cache", "all", branches),
    ),
  ).toBe(false);
});

test("managed sessions resolve only the authorized project and their own branch", () => {
  const managed = {
    ...first,
    workspaceId: "c".repeat(32),
    projectId: project.id,
  };
  const [entry] = navigation(
    { projects: [project], sessions: [managed] },
    new Map(),
  );
  expect(entry?.project?.id).toBe(project.id);
  expect(entry?.session.workspaceId).toBe(managed.workspaceId);
  expect(matches(entry!, "fix/cache", "all", branches)).toBe(false);
  const foreign = {
    ...managed,
    projectId: "e".repeat(32),
    workspaceId: project.workspaceId,
  };
  const [invalid] = navigation(
    { projects: [project], sessions: [foreign] },
    new Map(),
  );
  expect(invalid?.project).toBeUndefined();
});
