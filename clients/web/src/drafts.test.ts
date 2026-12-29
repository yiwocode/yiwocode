import { validLocal } from "./structured";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { anotherInput, clearDrafts, Drafts, recover } from "./drafts";
import { parseSnapshot } from "./sessions";
import { addDevice, deviceBytes, emptyInputs } from "./turnInputs";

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
    { draftReset: 3 },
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

test("review selections survive only a return to the same authorized live draft", () => {
  const drafts = new Drafts(identity);
  const original = write(drafts);
  const path = "private-review.ts";
  original.review.anchors.current.review = { path, start: 3, end: 3 };
  original.review.tabs = { owner: "test", files: path };
  original.review.review = { hash: "#private-review", top: 42 };
  original.save({ focus: "composer" });
  expect([...storage].join("")).not.toContain("private-review");
  const back = drafts.open(room);
  expect(back.review).toEqual(original.review);
  delete original.review.anchors.current.review.start;
  expect(back.review.anchors.current.review.start).toBe(3);
  for (const change of [
    { sid: "other" },
    { epoch: "replacement" },
    { draftReset: 1 },
    { bindingId: "replacement" },
    { shared: true },
    { archived: true },
  ]) {
    const restored = drafts.open({ ...room, ...change }).review;
    expect(restored.review.hash).toBe("");
    expect(restored.tabs).toBeUndefined();
  }
  expect(new Drafts(identity).open(room).review.review.hash).toBe("");
  drafts.retain(new Set());
  expect(drafts.open(room).review.review.hash).toBe("");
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

test("scoped recovery retains versions and upload receipts without persisting device data", async () => {
  const items = await addDevice(
    [],
    [new File(["only on this device"], "same.txt", { type: "text/plain" })],
  );
  const local = items[0]!;
  if (!("key" in local)) throw new Error("Expected a device file");
  const drafts = new Drafts(identity);
  const saved = write(drafts);
  const project = {
    name: "same.txt",
    path: "src/same.txt",
    size: 63,
    mediaType: "text/plain",
    sha256: "c".repeat(64),
    version: "d".repeat(64),
  };
  const inputs = {
    ...emptyInputs,
    items: [local, project],
    effort: "high",
    modelForTurn: "fixture/other",
  };
  saved.save({ composition: { ...saved.data.composition, inputs } });
  expect([...storage].join("")).not.toContain(local[deviceBytes]);
  const same = drafts.open(room).data.composition.inputs;
  expect(same).toEqual(inputs);
  const reloaded = new Drafts(identity).open(room).data.composition.inputs;
  expect(reloaded?.items[0]).not.toHaveProperty("data");
  expect(reloaded?.items[0]).not.toEqual(local);
  expect(reloaded?.items[1]).toEqual(project);
  const body = {
    draft: "newer work",
    unsent: [],
    submitted: {
      command: "cmd",
      value: "compare files",
      revision: 1,
      turnId: null,
      inputs: {
        ...inputs,
        items: [{ ...local, upload: "a".repeat(32) }, project],
      },
    },
  };
  saved.save({ composition: body });
  drafts.settle(room, "different", null);
  expect(saved.data.composition).toEqual(body);
  drafts.settle(room, "cmd", { revision: 2, turnId: "first" });
  expect(saved.data.composition.submitted?.turnId).toBe("first");
  expect(saved.receipt?.files).toEqual([
    { project: false, name: "same.txt", digest: local.sha256 },
    {
      project: true,
      name: project.path,
      digest: project.sha256,
      version: project.version,
    },
  ]);
  const restored = new Drafts(identity).open(room);
  expect(restored.receipts.get("first")).toEqual(saved.receipt);
  expect(restored.data.records?.[0]?.inputs).toMatchObject({
    modelForTurn: "fixture/other",
    effort: "high",
  });
  saved.save({ elapsed: { turnId: "first", seconds: 2 } });
  expect(new Drafts(identity).open(room).data.elapsed).toEqual({
    turnId: "first",
    seconds: 2,
  });
  saved.save({
    elapsed: { turnId: "first", seconds: 3, durations: [2, null, 3] },
  });
  expect(new Drafts(identity).open(room).data.elapsed?.durations).toEqual([
    2,
    null,
    3,
  ]);
  expect(
    new Drafts(identity).open({ ...room, bindingId: "different" }).data.elapsed,
  ).toBeUndefined();
  expect(restored.data.records?.[0]?.inputs.items[0]).toMatchObject({
    upload: null,
  });
  expect([...storage].join("")).not.toContain(local[deviceBytes]);
  expect(
    new Drafts(identity).open({ ...room, bindingId: "different" }).receipts
      .size,
  ).toBe(0);
  const after = recover(restored.data.composition).composition!;
  expect(after.draft).toBe("newer work");
  expect(after.submitted).toBeNull();
  expect(after.unsent[0]).toMatchObject({
    value: "compare files",
    inputs: {
      items: [expect.objectContaining({ upload: "a".repeat(32) }), project],
      effort: "high",
    },
  });
  expect(
    new Drafts(identity).open({ ...room, bindingId: "different" }).data
      .composition.inputs,
  ).toBeUndefined();
});

test("refusing an old delivery cannot overwrite the next draft or rebind it", () => {
  const drafts = new Drafts(identity);
  const editor = write(drafts);
  const delivery = { type: "queue.add", turnId: "first" } as const;
  const submitted = {
    command: "pending",
    revision: 5,
    turnId: null,
    value: "earlier",
    delivery,
  };
  editor.save({ composition: { draft: "newer", unsent: [], submitted } });
  drafts.settle(room, submitted.command, null);
  const restored = new Drafts(identity).open(room);
  expect(restored.data.composition).toMatchObject({
    draft: "newer",
    unsent: [{ value: "earlier", delivery }],
    submitted: null,
  });
  expect(
    recover({ draft: "", unsent: [], submitted }).composition,
  ).toMatchObject({
    draft: "earlier",
    delivery,
    submitted: null,
  });
  const next = { type: "turn.steer", turnId: "next" } as const;
  expect(
    recover({ draft: "", delivery: next, unsent: [], submitted }).composition,
  ).toMatchObject({
    draft: "",
    delivery: next,
    unsent: [{ value: "earlier", delivery }],
  });
});

test("deferred answers remain in memory and belong to the exact pending request", () => {
  const drafts = new Drafts(identity);
  const target = {
    ...room,
    active: {
      turnId: "t",
      state: "waiting_input",
      source: "test/web",
      turnModel: undefined,
    },
    controls: {
      ...room.controls,
      input: { id: "q", prompt: "Branch?", questionCount: 1 },
    },
  };
  const editor = write(drafts, target);
  editor.answer = { id: "q", turnId: "t", value: "temporary answer" };
  editor.save({ focus: "log" });
  expect([...storage].join("")).not.toContain("temporary answer");
  expect(drafts.open(target).answer).toEqual(editor.answer);
  const changed = {
    ...target,
    controls: {
      ...target.controls,
      input: { ...target.controls.input, id: "next" },
    },
  };
  expect(drafts.open(changed).answer).toBeUndefined();
  expect(
    drafts.open({ ...target, bindingId: "different" }).answer,
  ).toBeUndefined();
  expect(new Drafts(identity).open(target).answer).toBeUndefined();
});

test("a binding switch offers text for review without restoring a pending action", () => {
  const source = {
    ...room,
    profile: "rpi",
    native: { ...room.native!, provider: "rpi" as const },
  };
  const next = {
    ...room,
    profile: "claude",
    bindingId: "next",
    native: { ...room.native!, provider: "claude" as const },
  };
  for (const reload of [false, true]) {
    storage.clear();
    const drafts = new Drafts(identity);
    const old = write(drafts, source);
    old.save({
      composition: {
        ...old.data.composition,
        delivery: { type: "queue.add", turnId: "running" },
      },
    });
    const changed = (reload ? new Drafts(identity) : drafts).open(next);
    expect(changed.data.composition).toEqual({
      draft: "",
      submitted: null,
      unsent: ["work in progress", "alternate"],
    });
    changed.activate();
    if (!reload)
      old.save({ composition: { draft: "late", unsent: [], submitted: null } });
    expect(new Drafts(identity).open(next).data.composition.draft).toBe("");
  }
  storage.clear();
  write(new Drafts(identity), source);
  const returned = new Drafts(identity).open({
    ...source,
    bindingId: "after-round-trip",
  });
  expect(returned.data.composition.draft).toBe("");
  expect(returned.data.composition.unsent).toEqual([
    "work in progress",
    "alternate",
  ]);
  for (const changes of [
    { epoch: "different" },
    { draftReset: 3 },
    { native: { ...next.native, root: "different" } },
    { shared: true },
    { archived: true },
  ]) {
    storage.clear();
    const drafts = new Drafts(identity);
    write(drafts, source);
    expect(
      drafts.open({ ...next, ...changes }).data.composition.unsent,
    ).toEqual([]);
  }
});

test("Pi admission retains the original until an exact live receipt settles it", () => {
  const pi = {
    ...room,
    profile: "pi",
    native: { ...room.native!, provider: "pi" as const },
  };
  for (const type of ["turn.steer", "turn.follow_up"] as const) {
    const drafts = new Drafts(identity);
    const editor = write(drafts, pi);
    const delivery = { type, turnId: "parent" };
    const submitted = {
      command: "original",
      revision: 5,
      turnId: null,
      value: "old",
      delivery,
    };
    editor.save({ composition: { draft: "new", unsent: [], submitted } });
    const ack = { turnId: "parent", revision: 6 };
    drafts.settle(pi, "original", ack);
    const fresh = new Drafts(identity);
    const restored = fresh.open(pi);
    restored.activate();
    expect(restored.data.composition.submitted).toMatchObject(submitted);
    const first = restored.data.composition;
    expect(anotherInput(first, "other")).toBe(false);
    expect(anotherInput(first, "parent")).toBe(true);
    restored.save({
      composition: {
        ...first,
        earlier: [first.submitted!],
        submitted: {
          ...submitted,
          command: "second",
          value: "second",
          revision: 6,
        },
      },
    });
    const reopened = new Drafts(identity);
    const editor2 = reopened.open(pi);
    editor2.activate();
    expect(anotherInput(editor2.data.composition, "parent")).toBe(false);
    reopened.settle(pi, "original", null);
    expect(editor2.data.composition.submitted?.command).toBe("second");
    reopened.settle(pi, "second", { ...ack, revision: 7, consumed: true });
    expect(editor2.data.composition.submitted).toMatchObject(submitted);
    reopened.settle(pi, "original", null);
    expect(editor2.data.composition).toMatchObject({
      draft: "new",
      unsent: [{ value: "old", delivery }],
      submitted: null,
    });
  }
});

test("Codex keeps plain text until dispatch is known, including after reload", () => {
  const drafts = new Drafts(identity);
  const saved = write(drafts);
  const submitted = {
    command: "send",
    value: "plain",
    revision: 1,
    turnId: null,
  };
  saved.save({ composition: { draft: "", unsent: [], submitted } });
  drafts.settle(room, "send", { revision: 2, turnId: "first" });
  const pending = new Drafts(identity).open(room).data.composition;
  expect(pending.submitted).toEqual({
    ...submitted,
    revision: 2,
    turnId: "first",
  });
  expect(recover(pending).composition?.draft).toBe("plain");
});

test("a private ACP archive keeps unsent text only for the same authorized binding", () => {
  const acp = {
    ...room,
    profile: "acp",
    native: {
      ...room.native!,
      provider: "acp" as const,
      model: "local/demo",
      effort: "default",
    },
  };
  for (const changes of [{ shared: true }, { bindingId: "changed" }]) {
    write(new Drafts(identity), acp);
    const archived = new Drafts(identity).open({ ...acp, archived: true });
    archived.activate();
    expect(new Drafts(identity).open(acp).data.composition.draft).toBe(
      "work in progress",
    );
    expect(
      new Drafts(identity).open({ ...acp, ...changes }).data.composition.draft,
    ).toBe("");
  }
});

test("direct shell input preserves a single unambiguous command", () => {
  const valid = (argument: string) =>
    validLocal({ type: "native_command", name: "bash", argument });
  expect(valid("printf hello")).toBe(true);
  for (const text of [
    "\uFEFFprintf hello",
    "pwd\uFEFF",
    "printf\u2028hello",
    "printf\u2029hello",
  ])
    expect(valid(text)).toBe(false);
});
