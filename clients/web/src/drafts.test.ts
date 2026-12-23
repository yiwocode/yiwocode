import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { clearDrafts, Drafts } from "./drafts";
import { parseSnapshot } from "./sessions";

const identity = {
  state: "authenticated",
  serverId: "a",
  username: "lin",
  deviceId: "device",
  csrfToken: "never persist this",
} as const;
const room = parseSnapshot(
  {
    serverId: "a",
    sessionId: "session",
    epoch: "initial",
    binding: {
      provider: "codex",
      bindingId: "binding",
      profileId: "codex",
      profileRevision: 1,
      host: "host",
      root: "project",
      model: "model",
      effort: "low",
    },
    revision: 1,
    throughSeq: 0,
    activeTurn: null,
    recentItems: [],
    openItems: [],
  },
  "a",
  "session",
);
const storage = new Map<string, string>();
beforeEach(() => {
  storage.clear();
  vi.stubGlobal("sessionStorage", {
    get length() {
      return storage.size;
    },
    key: (index: number) => Array.from(storage.keys())[index],
    getItem: (key: string) => storage.get(key),
    setItem: (key: string, value: string) => storage.set(key, value),
    removeItem: (key: string) => storage.delete(key),
  });
  vi.stubGlobal("location", { origin: "https://example.test" });
  vi.stubGlobal("window", { opener: null });
});
afterEach(() => vi.unstubAllGlobals());

function write(drafts = new Drafts(identity), snapshot = room) {
  const target = drafts.open(snapshot);
  target.activate();
  target.save({
    composition: {
      draft: "work in progress",
      unsent: ["alternate"],
      submitted: null,
    },
  });
  return target;
}

test("native text is isolated by identity and target, including after tab reload", () => {
  write();
  expect([...storage].join("")).not.toContain(identity.csrfToken);
  expect(
    new Drafts({ ...identity, csrfToken: "rotated" }).open(room).data
      .composition.draft,
  ).toBe("work in progress");
  for (const changes of [
    { deviceId: "other" },
    { serverId: "other" },
    { username: "other" },
  ]) {
    write();
    expect(
      new Drafts({ ...identity, ...changes }).open(room).data.composition.draft,
    ).toBe("");
    expect(storage.size).toBe(0);
  }
  for (const changes of [
    { bindingId: "other" },
    { epoch: "new" },
    { profileRevision: 2 },
    { archived: true },
    { shared: true },
    { native: null },
  ]) {
    write();
    const next = new Drafts(identity).open({ ...room, ...changes });
    expect(next.data.composition.draft).toBe("");
    expect(next.data.composition.unsent).toEqual([]);
    next.activate();
    expect(storage.size).toBe(0);
  }
});

test("revoked entries cannot be rewritten by detached editors", () => {
  const drafts = new Drafts(identity);
  const old = write(drafts);
  write(drafts, { ...room, sid: "other" });
  drafts.retain(new Set(["other"]));
  old.save({ focus: "log" });
  expect(drafts.open(room).data.composition.draft).toBe("");
  expect(storage.size).toBe(1);
  const stale = write(drafts);
  clearDrafts();
  stale.save({ focus: "log" });
  expect(storage.size).toBe(0);
  expect(drafts.open(room).data.composition.draft).toBe("");
});

test("storage failures fall back to memory without leaving a stale copy", () => {
  const drafts = new Drafts(identity);
  const target = write(drafts);
  vi.spyOn(sessionStorage, "setItem").mockImplementation(() => {
    throw new Error("Quota");
  });
  target.save({
    composition: { ...target.data.composition, draft: "new draft" },
  });
  expect(drafts.open(room).data.composition.draft).toBe("new draft");
  expect(new Drafts(identity).open(room).data.composition.draft).toBe("");
});
