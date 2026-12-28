import { expect, test } from "vitest";
import { destination, login } from "./api";
test("service changes require a distinct trusted origin", () => {
  for (const value of [
    "https://localhost",
    "https://example.com/?target=secret",
    "https://user@example.com",
    "http://localhost:81",
    "http://user@127.0.0.1:80",
    "http://127.0.0.1:81?x=y",
    "http://127.0.0.1:90000",
    "javascript:void(0)",
  ])
    expect(destination(value, "http://localhost:81")).toBeNull();
  expect(destination("http://localhost:82", "http://localhost:81")).toBe(
    "http://localhost:82",
  );
  expect(destination("http://localhost:82", "https://localhost")).toBeNull();
  expect(destination("https://dev.example.test", "http://localhost:81")).toBe(
    "https://dev.example.test",
  );
  expect(destination("http://127.0.0.1:9000", "http://localhost:81")).toBe(
    "http://127.0.0.1:9000",
  );
});
test("unrecognized states fail closed", () => {
  for (const state of ["restricted", "authenticated", "challenge", "other"])
    expect(() => login({ state, csrfToken: "a".repeat(64) })).toThrow();
});

import { parseSnapshot } from "./sessions";
test("a session view requires matching scope and an exact cursor", () => {
  const data = {
    serverId: "server",
    sessionId: "sid",
    epoch: "initial",
    binding: { profileId: "mock", bindingId: "b", profileRevision: 1 },
    throughSeq: 0,
    activeTurn: null,
    revision: 1,
    recentItems: [],
    openItems: [],
  };
  expect(parseSnapshot(data, "server", "sid").through).toBe(0);
  for (const delta of [
    { throughSeq: 0.5 },
    { throughSeq: -1 },
    { throughSeq: Number.MAX_SAFE_INTEGER + 1 },
    { serverId: "other" },
    { sessionId: "other" },
    { binding: null },
    { recentItems: [{ kind: "message", text: 3 }] },
  ])
    expect(() =>
      parseSnapshot({ ...data, ...delta }, "server", "sid"),
    ).toThrow();
});
