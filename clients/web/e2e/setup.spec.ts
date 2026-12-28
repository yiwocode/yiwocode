import { report } from "./capabilities";
import { test, expect } from "@playwright/test";
import { preview } from "vite";
import type { Profile } from "../src/native";

const project = {
  id: "a".repeat(32),
  workspaceId: "b".repeat(32),
  name: "Garden",
};
const empty = { items: [], nextCursor: null };
const identity = {
  state: "authenticated",
  serverId: "c".repeat(32),
  deviceId: "d".repeat(32),
  csrfToken: "e".repeat(64),
  username: "lin",
};
test("recover a rejected host directory and verify Codex without dispatch", async ({
  page,
}) => {
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  let registered = false;
  let status = "signedOut";
  const commands: unknown[] = [];
  const profiles: Profile[] = [];
  let stale = false;
  let execute = true;
  let canManage = true;
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", async (route) => {
      const req = route.request();
      const path = req.url().split("api/v1/")[1]!;
      const body = req.postDataJSON();
      if (path === "auth/browser") return route.fulfill({ json: identity });
      if (path === "projects/directories") {
        if (body.path === "bad") return route.fulfill({ status: 403 });
        return route.fulfill({
          json: {
            host: "worker",
            path: body.path,
            git: !!body.path,
            directories: body.path ? [] : ["atlas"],
          },
        });
      }
      if (req.method() !== "GET") commands.push(body);
      if (path === "projects") {
        if (req.method() === "POST") {
          registered = true;
          return route.fulfill({
            status: 201,
            json: { ...project, revision: 1, aclRevision: 1 },
          });
        }
        return route.fulfill({
          json: { ...empty, items: registered ? [project] : [] },
        });
      }
      if (path.endsWith("/workspaces"))
        return route.fulfill({
          json: {
            ...empty,
            items: [{ id: project.workspaceId, execute }],
          },
        });
      if (path.endsWith("/native")) {
        if (!execute) return route.fulfill({ status: 403 });
        if (req.method() === "PUT") {
          expect(req.headers()["idempotency-key"]).toBeTruthy();
          expect(req.headers()["x-yiwo-device"]).toBe(identity.deviceId);
          if (stale) return route.fulfill({ status: 409 });
          if (body.action === "save") {
            const { name, revision, slot, model, effort } = body;
            profiles[slot - 1] = {
              slot,
              revision: revision + 1,
              name,
              model,
              effort,
            };
          }
        }
        const signedIn = status === "ready";
        return route.fulfill({
          json: {
            host: "worker",
            root: "atlas",
            workspaceId: project.workspaceId,
            git: true,
            canManage,
            version: "1.0",
            status,
            models: signedIn
              ? [
                  {
                    id: "example-model",
                    inputs: ["text", "image"],
                    efforts: ["low", "high"],
                    defaultEffort: "high",
                  },
                  {
                    id: "audio-model",
                    inputs: ["text", "audio"],
                    efforts: ["high"],
                    defaultEffort: "high",
                  },
                ]
              : [],
            profiles,
          },
        });
      }
      return route.fulfill({ json: empty });
    });
    await page.goto(`http://127.0.0.1:${address.port}`);
    await expect(button("Add existing project")).toBeVisible();
    await button("Find shared projects").click();
    await page.getByRole("searchbox").fill("no match");
    await expect(page.getByText(/No matching projects/)).toBeVisible();
    await page.keyboard.press("Escape");
    await button("Add existing project").click();
    await button("atlas").click();
    await expect(page.getByLabel("Project name")).toHaveValue("atlas");
    await button("Cancel").click();
    await expect(button("Add existing project")).toBeFocused();
    await button("Add existing project").click();
    await page.getByLabel("Project name").fill("Garden");
    await page.getByLabel("Relative directory").fill("bad");
    await button("Check directory").click();
    await expect(page.getByRole("alert")).toContainText("not registered");
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.getByRole("navigation")).toBeHidden();
    await button("Menu").click();
    await expect(button("Sign out")).toBeVisible();
    await button("Menu").click();
    await expect(page.getByRole("navigation")).toBeHidden();
    await expect(page.locator(".crumb")).toContainText("Directory unavailable");
    await button("Choose again").click();
    await page.setViewportSize({ width: 1440, height: 900 });
    await button("atlas").click();
    await expect(page.getByLabel("Project name")).toHaveValue("Garden");
    await button("Confirm registration").click();
    await expect(
      page.getByText(
        /Configure the model service or run codex login.*Recheck.*credentials/,
      ),
    ).toBeVisible();
    await expect(button("Create private session")).toHaveCount(0);
    status = "unsupportedLogin";
    await button("Recheck").click();
    await expect(
      page.getByText(/login method.*codex login.*Recheck.*credentials/),
    ).toBeVisible();
    await expect(button("Create private session")).toHaveCount(0);
    await expect(button("Use profile")).toHaveCount(0);
    status = "ready";
    await button("Recheck").click();
    await expect(page.getByText(/Model inputs/)).toContainText("Text, Image");
    await expect(button("Create private session")).toBeEnabled();
    await expect(button("Use profile")).toBeInViewport({ ratio: 1 });
    await page
      .getByRole("combobox", { name: "Model", exact: true })
      .selectOption("audio-model");
    await expect(page.getByText(/Model inputs/)).toContainText("Text, Audio");
    await page
      .getByRole("combobox", { name: "Model", exact: true })
      .selectOption("example-model");
    await button("Use profile").click();
    await expect(page.getByText(/Selection verified/)).toBeVisible();
    expect(commands).toEqual([
      { name: "Garden", root: "atlas" },
      {
        action: "select",
        workspaceId: project.workspaceId,
        slot: 0,
        revision: 0,
        name: "Codex",
        model: "example-model",
        effort: "high",
      },
    ]);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ colorScheme: "dark" });
    await button("Manage Codex profiles").click();
    await expect(page.locator(".crumb")).toContainText("Agent and model");
    for (const [slot, name, effort] of [
      [1, "Personal", "high"],
      [2, "Team", "low"],
    ] as const) {
      await button("Add profile " + slot).click();
      await page.getByLabel("Profile name").fill(name);
      await page.getByLabel("Reasoning effort").selectOption(effort);
      await button("Save Codex profile").click();
      await expect(page.getByText(/Profile saved/)).toBeVisible();
      expect(commands.at(-1)).toEqual({
        action: "save",
        slot,
        name,
        effort,
        model: "example-model",
        workspaceId: project.workspaceId,
        revision: 0,
      });
    }
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBe(390);
    await expect(
      page.locator(".rows button").filter({ hasText: "✓" }),
    ).toHaveText([/Codex · Team/]);
    await expect(button("Use profile")).toBeInViewport({ ratio: 1 });
    stale = true;
    await button("Use profile").click();
    await expect(page.getByRole("alert")).toContainText("changed");
    stale = false;
    profiles[1] = { ...profiles[1]!, name: "Updated", revision: 2 };
    await button("Recheck").click();
    await expect(button("Use profile")).toBeDisabled();
    await page.getByRole("button", { name: /Codex · Updated/ }).click();
    await button("Use profile").click();
    await expect(page.getByText(/Selection verified/)).toBeVisible();
    expect(commands.at(-1)).toEqual({
      ...profiles[1],
      action: "select",
      workspaceId: project.workspaceId,
    });
    canManage = false;
    await page.reload();
    await expect(button("Use profile")).toBeEnabled();
    await expect(button("Manage Codex profiles")).toHaveCount(0);
    await page.goBack();
    await button("Find shared projects").click();
    await page.getByRole("searchbox").fill("garden");
    await page.getByRole("link", { name: /Garden/ }).click();
    await expect(button("Use profile")).toBeEnabled();
    execute = false;
    await button("Recheck").click();
    await expect(page.getByText("Read-only project")).toBeVisible();
    await expect(page.getByText(/Updated|example-model/)).toHaveCount(0);
    await expect(button("Use profile")).toHaveCount(0);
    execute = true;
    await button("Check access").click();
    await expect(button("Use profile")).toBeEnabled();
    registered = false;
    await expect(page.getByRole("alert")).toContainText("access changed");
    await expect(page.getByText(/Garden|Updated/)).toHaveCount(0);
    expect(commands).toHaveLength(6);
  } finally {
    await server.close();
  }
});

test("project access changes only discard drafts for sessions no longer authorized", async ({
  page,
}) => {
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const other = {
    id: "1".repeat(32),
    workspaceId: "2".repeat(32),
    name: "Library",
  };
  const sessions = [project, other, { ...other, name: "Sibling" }].map(
    ({ name, workspaceId }, index) => ({
      id: String(index + 3).repeat(32),
      workspaceId,
      title: name + " note",
      lastSeq: 0,
      profileId: "mock",
      profileRevision: 1,
      model: "compact",
    }),
  );
  let revoked = false;
  let offlineCheck = false;
  let execute = true;
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", async (route) => {
      const path = route.request().url().split("api/v1/")[1]!;
      if (offlineCheck && path === "auth/browser") return route.abort();
      if (offlineCheck && path.endsWith("/snapshot"))
        return route.fulfill({ status: 403 });
      if (path === "auth/browser") return route.fulfill({ json: identity });
      if (path === "projects")
        return route.fulfill({
          json: { ...empty, items: revoked ? [project] : [project, other] },
        });
      if (path === "sessions")
        return route.fulfill({
          json: { ...empty, items: revoked ? sessions.slice(0, 1) : sessions },
        });
      if (path.endsWith("/snapshot") && revoked)
        return route.fulfill({ status: 404 });
      if (path.endsWith("/snapshot"))
        return route.fulfill({
          json: {
            serverId: identity.serverId,
            sessionId: path.split("/")[1],
            epoch: "initial",
            binding: { profileId: "mock", bindingId: "b", profileRevision: 1 },
            throughSeq: 0,
            activeTurn: null,
            revision: 1,
            recentItems: [],
            openItems: [],
          },
        });
      if (path.endsWith("/workspaces"))
        return route.fulfill({
          json: { ...empty, items: [{ id: other.workspaceId, execute }] },
        });
      if (path.endsWith("/native"))
        return execute
          ? route.fulfill({
              json: {
                workspaceId: other.workspaceId,
                host: "worker",
                root: "library",
                version: null,
                status: "missing",
                git: false,
                canManage: false,
                models: [],
                profiles: [],
              },
            })
          : route.fulfill({ status: 403 });
      return route.fulfill({ json: empty });
    });
    await page.goto(`http://127.0.0.1:${address.port}`);
    const note = (name: string) =>
      page.getByRole("button", { name: new RegExp(name + " note") });
    const message = page.getByRole("textbox", { name: "Message", exact: true });
    const back = page.getByRole("button", { name: "Back to projects" });
    for (const name of ["Garden", "Library"]) {
      await note(name).click();
      await message.fill(name + " draft");
      await back.click();
    }
    offlineCheck = true;
    await note("Library").click();
    await expect(page.getByRole("alert")).toContainText("Unable to confirm");
    offlineCheck = false;
    await page.getByRole("button", { name: "Refresh projects" }).click();
    await note("Garden").click();
    await expect(message).toHaveValue("Garden draft");
    await back.click();
    await page
      .locator(".project-list")
      .getByRole("link", { name: /Library/ })
      .click();
    await expect(page.getByText(/Codex is missing/)).toBeVisible();
    execute = false;
    await page.getByRole("button", { name: "Recheck" }).click();
    await expect(page.getByText("Read-only project")).toBeVisible();
    await note("Garden").click();
    await expect(message).toHaveValue("Garden draft");
    await back.click();
    await page
      .locator(".project-list")
      .getByRole("link", { name: /Library/ })
      .click();
    await expect(page.getByText("Read-only project")).toBeVisible();
    revoked = true;
    await expect(page.getByRole("alert")).toContainText("access changed");
    revoked = false;
    await page.getByRole("button", { name: "Refresh projects" }).click();
    await note("Garden").click();
    await expect(message).toHaveValue("Garden draft");
    await back.click();
    await note("Library").click();
    await expect(message).toHaveValue("");
    await message.fill("private work");
    await back.click();
    await note("Sibling").click();
    await message.fill("another draft");
    revoked = true;
    await expect(page.getByRole("alert")).toContainText("Access changed");
    // Regrant before any user action on the restricted screen.
    revoked = false;
    await page.getByText("Back to available projects").click();
    for (const name of ["Library", "Sibling", "Garden"]) {
      await note(name).click();
      await expect(message).toHaveValue(
        name === "Garden" ? "Garden draft" : "",
      );
      await back.click();
    }
  } finally {
    await server.close();
  }
});

test("RPi recovery creates only the displayed text target and resumes it", async ({
  page,
}) => {
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const binding = {
    profileId: "rpi",
    profileRevision: 1,
    provider: "rpi",
    bindingId: "binding",
    host: "worker",
    root: "atlas",
    model: "sample/example-model",
    effort: "off",
  };
  const session = {
    ...binding,
    id: "f".repeat(32),
    workspaceId: project.workspaceId,
    title: project.name,
    lastSeq: 0,
  };
  const writes: object[] = [];
  const events: object[] = [];
  const prompts: string[] = [];
  const attribution = {
    actor: { actorId: "1".repeat(32), clientKind: "web" },
    execution: binding,
  };
  let revision = 1;
  let activeTurn: object | null = null;
  type Failure = {
    newer?: string;
    otherRequest?: boolean;
    uncertain?: boolean;
    interrupted?: boolean;
  };
  let fail: (failure: Failure) => void;
  let ready = false;
  const staleModel = "sample/previous-model";
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", async (route) => {
      const req = route.request();
      const path = req.url().split("api/v1/")[1]!;
      if (path.endsWith("/capabilities"))
        return route.fulfill({ json: report(binding, session.id, revision) });
      if (path.endsWith("/commands")) {
        const { id, payload } = req.postDataJSON();
        prompts.push(payload.content[0].text);
        const turnId = "turn-" + prompts.length;
        const start = {
          version: 1,
          kind: "event",
          sessionId: session.id,
          timestamp: "2026-12-18T12:00:00Z",
          seq: events.length + 1,
          turnId,
          requestId: id,
          type: "turn.accepted",
          attribution,
          payload: { revision: ++revision },
        };
        events.push(start);
        activeTurn = { turnId, state: "accepted", attribution };
        fail = ({ otherRequest, uncertain, interrupted }) => {
          activeTurn = null;
          events.push({
            ...start,
            seq: events.length + 1,
            type: interrupted ? "turn.interrupted" : "turn.failed",
            requestId: interrupted || !otherRequest ? id : "another",
            payload: {
              revision: ++revision,
              notDispatched: uncertain ? undefined : true,
              startRequestId: interrupted && otherRequest ? "another" : id,
            },
          });
        };
        return route.fulfill({
          json: {
            kind: "ack",
            version: 1,
            requestId: id,
            status: "accepted",
            turnId,
            revision,
          },
        });
      }
      if (req.method() !== "GET") writes.push(req.postDataJSON());
      if (path === "auth/browser") return route.fulfill({ json: identity });
      if (path === "projects")
        return route.fulfill({ json: { ...empty, items: [project] } });
      if (path.endsWith("/workspaces"))
        return route.fulfill({
          json: {
            ...empty,
            items: [{ id: project.workspaceId, execute: true }],
          },
        });
      if (path === "sessions") {
        if (req.method() === "GET")
          return route.fulfill({
            json: { ...empty, items: writes.length >= 2 ? [session] : [] },
          });
        if (writes.length === 1) return route.fulfill({ status: 409 });
        if (writes.length === 2)
          return route.fulfill({ status: 201, json: session });
        return route.abort();
      }
      const rpi = path === "projects/" + project.id + "/native?provider=rpi";
      if (rpi || path.endsWith("/native"))
        return route.fulfill({
          json: {
            workspaceId: project.workspaceId,
            host: binding.host,
            root: binding.root,
            version: rpi ? "0.1.11" : null,
            workspaceTools: rpi && writes.length > 0,
            git: false,
            canManage: false,
            status: !rpi ? "missing" : ready ? "ready" : "missingModel",
            profiles: [],
            models:
              rpi && ready
                ? [
                    {
                      id: writes.length ? binding.model : staleModel,
                      inputs: ["text"],
                      efforts: [binding.effort],
                      defaultEffort: binding.effort,
                    },
                  ]
                : [],
          },
        });
      if (path.startsWith("sessions/" + session.id + "/"))
        return route.fulfill({
          json: {
            serverId: identity.serverId,
            sessionId: session.id,
            epoch: "e",
            throughSeq: events.length,
            highSeq: events.length,
            items: events.slice(
              Number(new URL(req.url()).searchParams.get("afterSeq")),
            ),
            binding,
            revision,
            recentItems: [],
            openItems: [],
            activeTurn,
          },
        });
      return route.fulfill({ json: empty });
    });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`http://127.0.0.1:${address.port}`);
    await page.getByRole("link", { name: /Garden/ }).click();
    await expect(page.getByText(/Codex is missing/)).toBeVisible();
    const rpi = page.getByRole("button", { name: /^RPi/ });
    await rpi.press("Enter");
    await expect(page.getByText(/No model available/)).toBeVisible();
    await expect(button("Recheck")).toBeFocused();
    await expect(button("Create private session")).toHaveCount(0);
    await expect(page.getByRole("button", { name: /Codex/ })).toBeEnabled();
    ready = true;
    await button("Recheck").press("Enter");
    await expect(rpi).toBeFocused();
    const model = page.getByRole("combobox", { name: "Model", exact: true });
    const level = page.getByRole("combobox", { name: "Thinking level" });
    await expect(model).toHaveValue(staleModel);
    await expect(level).toHaveValue(binding.effort);
    await expect(
      page.getByText(/Chat only.*RPi permission hook on Linux/),
    ).toBeVisible();
    await expect(page.getByRole("combobox")).toHaveCount(2);
    await expect(button("Use profile")).toHaveCount(0);
    expect(writes).toHaveLength(0);
    await button("Create private session").click();
    await expect(page.getByRole("alert")).toContainText("changed");
    await expect(button("Create private session")).toBeDisabled();
    await button("Recheck").click();
    await expect(model).toHaveValue(staleModel);
    await expect(button("Create private session")).toBeDisabled();
    await model.selectOption(binding.model);
    await expect(model).toHaveValue(binding.model);
    await expect(level).toHaveValue(binding.effort);
    expect(writes).toHaveLength(1);
    await expect(
      page.getByText(/tools need approval.*other files and the network/),
    ).toBeVisible();
    await button("Create private session").click();
    const composer = page.locator(".composer");
    await expect(composer).toContainText("RPi · sample/example-model · off");
    await expect(
      page.getByRole("textbox", { name: "Message", exact: true }),
    ).toBeFocused();
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    await draft.fill("/sta");
    await expect(page.locator(".slash-list")).toContainText("/status");
    await draft.press("Tab");
    await expect(draft).toHaveValue("/status");
    await button("Send").click();
    const status = page.getByRole("dialog", { name: "Session capabilities" });
    await expect(status).toContainText("Not integrated");
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(status.getByRole("searchbox")).toBeInViewport({ ratio: 1 });
    for (const query of ["history", "records"]) {
      await status.getByRole("searchbox").fill(query);
      await expect(status).not.toContainText("Claude history SDK");
      await expect(status.getByText("Open /" + query)).toHaveCount(0);
    }
    await status.getByRole("searchbox").clear();
    await expect(status.getByText("Not integrated")).toBeInViewport({
      ratio: 1,
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await button("Close").click();
    await draft.fill("/compact");
    await button("Send").click();
    await expect(composer).toContainText("Command unavailable here");
    await button("Find actions").click();
    const search = page.getByRole("textbox", { name: "Search" });
    await search.fill("/compact");
    await expect(
      page.getByRole("dialog", { name: "Find actions" }),
    ).toContainText("No matching command");
    await search.press("Enter");
    await search.press("Escape");
    await expect(draft).toHaveValue("/compact");
    expect(writes).toHaveLength(2);
    await draft.fill("First line\n第二行");
    await expect(composer).not.toContainText("Nothing sent");
    await draft.press("ArrowLeft");
    await page.reload();
    await expect(draft).toHaveValue("First line\n第二行");
    await expect(draft).toBeFocused();
    expect(
      await draft.evaluate((node: HTMLTextAreaElement) => node.selectionStart),
    ).toBe(13);
    await expect(composer).toContainText("RPi · sample/example-model · off");
    await expect(page.getByText(/Codex/)).toHaveCount(0);
    const message = page.getByRole("textbox", { name: "Message", exact: true });
    async function refused(text: string, failure: Failure = {}) {
      await message.fill(text);
      await button("Send").click();
      await expect(button("Interrupt")).toBeEnabled();
      await expect(message).toHaveValue("");
      if (failure.newer) await message.fill(failure.newer);
      fail(failure);
      await expect(button("Send")).toBeVisible();
    }
    await refused("Original\nmessage");
    await expect(message).toHaveValue("Original\nmessage");
    await expect(page.getByText(/not sent to RPi/i)).toBeVisible();
    await page.reload();
    await expect(message).toHaveValue("Original\nmessage");
    await refused("Edited", { newer: "Next draft" });
    await expect(message).toHaveValue("Next draft");
    await page.reload();
    await page.getByText("Unsent message", { exact: true }).click();
    await expect(page.getByText("Edited", { exact: true })).toBeVisible();
    await refused("Different request", { otherRequest: true });
    await expect(message).toHaveValue("");
    await refused("Uncertain delivery", { uncertain: true });
    await expect(message).toHaveValue("");
    await refused("Different start", { interrupted: true, otherRequest: true });
    await expect(message).toHaveValue("");
    await refused("Already started", { interrupted: true, uncertain: true });
    await expect(message).toHaveValue("");
    expect(prompts).toEqual([
      "Original\nmessage",
      "Edited",
      "Different request",
      "Uncertain delivery",
      "Different start",
      "Already started",
    ]);
    await page.goBack();
    await rpi.click();
    await button("Create private session").click();
    await expect(page.getByRole("alert")).toContainText("unconfirmed");
    await expect(button("Create private session")).toBeDisabled();
    await button("Check sessions").click();
    await expect(page.getByRole("heading", { name: "Sessions" })).toBeFocused();
    const expected = {
      workspaceId: project.workspaceId,
      profileId: "rpi",
      profileRevision: 1,
      model: binding.model,
      effort: "off",
      title: expect.any(String),
    };
    expect(writes).toEqual([
      { ...expected, model: staleModel },
      expected,
      expected,
    ]);
  } finally {
    await server.close();
  }
});
