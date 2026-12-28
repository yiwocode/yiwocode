import { test, expect, vi } from "vitest";
import { Failure, IdentityChanged } from "./api";
import { reconcileWrite } from "./continuity";
import { parseSnapshot } from "./sessions";
const state = parseSnapshot(
  {
    serverId: "s",
    sessionId: "a",
    binding: { profileId: "mock", bindingId: "b", profileRevision: 1 },
    epoch: "first",
    revision: 4,
    throughSeq: 0,
    activeTurn: null,
    recentItems: [],
    openItems: [],
  },
  "s",
  "a",
);
test.each([403, 404])(
  "a correlated refusal %i with continuing read access preserves the conversation",
  async (status) => {
    const read = vi.fn(async () => state);
    const result = await reconcileWrite(
      new Failure(status, status === 404 ? "NOT_FOUND" : "FORBIDDEN"),
      state,
      read,
    );
    expect(result.kind).toBe("refused");
    expect(read).toHaveBeenCalledTimes(1);
  },
);
test("missing acknowledgements do not make the original text sendable", async () => {
  expect(
    (await reconcileWrite(new Failure(404), state, async () => state)).kind,
  ).toBe("unknown");
  expect(
    (
      await reconcileWrite(new Failure(404, "NOT_FOUND"), state, async () => ({
        ...state,
        bindingId: "different",
      }))
    ).kind,
  ).toBe("changed");
});
test("read refusal hides the thread and identity change never reads with a replacement login", async () => {
  const read = vi.fn(async () => {
    throw new Failure(404);
  });
  await expect(
    reconcileWrite(new Failure(404, "NOT_FOUND"), state, read),
  ).rejects.toMatchObject({ status: 404 });
  await expect(
    reconcileWrite(new IdentityChanged(403), state, read),
  ).rejects.toBeInstanceOf(IdentityChanged);
  expect(read).toHaveBeenCalledTimes(1);
});
