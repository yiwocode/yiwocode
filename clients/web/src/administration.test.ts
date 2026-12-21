import { expect, it } from "vitest";
import { accounts, devices, auditPage } from "./administration";
const id = "a".repeat(32);
const page = {
  sharedHostRequiresTrust: true,
  items: [
    {
      userId: id,
      username: "member",
      role: "Member",
      revision: 1,
      disabled: false,
    },
  ],
};
it("requires a bounded directory with recognized account roles and unambiguous IDs", () => {
  expect(accounts(page).items[0]?.name).toBe("member");
  for (const patch of [
    { username: "a\u0000b" },
    { role: "Owner" },
    { disabled: 0 },
    { revision: 0 },
    { userId: "../" },
  ])
    expect(() =>
      accounts({ ...page, items: [{ ...page.items[0], ...patch }] }),
    ).toThrow();
  expect(() =>
    accounts({ ...page, items: page.items.concat(page.items) }),
  ).toThrow();
  expect(() => accounts({ ...page, nextCursor: "bad" })).toThrow();
  expect(() => devices(page)).toThrow();
});
it("discards unknown fields and rejects unrelated or malformed audit records", () => {
  const event = {
    actorId: null,
    eventId: id,
    requestId: id,
    recordedAt: 1,
    action: "account.role",
    decision: "allowed",
    reason: "member",
    serverId: id,
    extra: "private",
  };
  const data = { ...page, items: [event] };
  expect(JSON.stringify(auditPage(data, id))).not.toContain("private");
  expect(() => auditPage(data, "b".repeat(32))).toThrow();
  expect(() =>
    auditPage({ ...data, items: [{ ...event, decision: "maybe" }] }, id),
  ).toThrow();
});

it("keeps other accounts reachable when one username contains directional controls", () => {
  const second = "b".repeat(32);
  const mixed = accounts({
    ...page,
    items: [
      ...page.items,
      { ...page.items[0], userId: second, username: "a\u202eb" },
    ],
  });
  expect(mixed.items.map((row) => [row.id, row.name])).toEqual([
    [id, "member"],
    [second, "a�b"],
  ]);
});
