import { expect, test } from "@playwright/test";
import { preview } from "vite";

test("choose a managed worktree, keep the original draft and never substitute a missing target", async ({
  page,
}) => {
  const vite = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const identity = {
    state: "authenticated",
    username: "lin",
    serverId: "a".repeat(32),
    deviceId: "b".repeat(32),
    csrfToken: "c".repeat(64),
  };
  const project = {
    id: "d".repeat(32),
    name: "Atlas",
    workspaceId: "e".repeat(32),
  };
  const base = {
    id: project.workspaceId,
    default: true,
    execute: true,
    gitWrite: true,
    writableOverlap: false,
  };
  const oid = "f".repeat(40);
  const tree = {
    ...base,
    id: "1".repeat(32),
    default: false,
    branch: "fix/cache",
    expectedOid: oid,
    busy: false,
  };
  const binding = {
    bindingId: "original",
    profileId: "codex",
    provider: "codex",
    profileRevision: 1,
    host: "worker",
    root: "atlas",
    model: "test-model",
    effort: "low",
  };
  const original = {
    ...binding,
    id: "2".repeat(32),
    workspaceId: base.id,
    title: "Original",
    lastSeq: 0,
  };
  const managed = {
    ...original,
    projectId: project.id,
    id: "3".repeat(32),
    workspaceId: tree.id,
    bindingId: "second",
    root: "yiwo-" + tree.id,
    title: "Repair",
  };
  const changes = [{ change: "M", digest: "a".repeat(64), path: "same.ts" }];
  let registered = false,
    dirty = false,
    advanced = false,
    refuse = false;
  let renameKey = "",
    lost = false;
  const writes: unknown[] = [];
  const discoveries: string[] = [];
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  async function picker() {
    await button("Find actions").click();
    const search = page.getByRole("textbox", { name: "Search", exact: true });
    await search.fill("worktree");
    await search.press("Enter");
    await expect(
      page.getByRole("heading", { name: "Choose worktree" }),
    ).toBeVisible();
  }
  try {
    const address = vite.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const path = url.pathname.slice("/api/v1/".length);
      const reply = (json: object) => route.fulfill({ json });
      const list = (items: object[]) => reply({ items, nextCursor: null });
      const body = request.postDataJSON();
      if (request.method() !== "GET") writes.push(body);
      if (path === "auth/browser") return reply(identity);
      if (path === "projects") return list([project]);
      if (path === "sessions") {
        if (body) {
          tree.busy = true;
          return reply(managed);
        }
        return list(tree.busy ? [original, managed] : [original]);
      }
      if (path.endsWith("/workspaces"))
        return list(registered ? [base, tree] : [base]);
      if (path.endsWith("/git-write-check"))
        return reply({ writableOverlap: false });
      if (path.endsWith("/worktrees")) {
        if (!body) return list([]);
        if (body.action === "rename")
          renameKey = request.headers()["idempotency-key"] ?? "";
        if (lost) return route.abort();
        if (refuse) return route.fulfill({ status: 409 });
        if (body.action === "rename") tree.branch = body.newBranch;
        else registered = body.action === "create";
        return reply({ workspaceId: tree.id });
      }
      if (path === "workspaces/" + base.id + "/git/preview")
        return reply({
          plan: body,
          workspaceId: base.id,
          previewId: "8".repeat(32),
          repositoryId: "1".repeat(64),
          indexDigest: "2".repeat(64),
          worktreeDigest: "3".repeat(64),
          expiresAt: new Date(Date.now() + 60000).toISOString(),
          branch: "main",
          head: oid,
          targetOid: oid,
          staged: [],
          changes: [],
          risks: ["externalWriters", "hooksDisabled"],
        });
      if (path === "workspaces/" + base.id + "/git/actions")
        return reply({
          state: "completed",
          revision: 1,
          requestId: request.headers()["idempotency-key"],
        });
      if (path.endsWith("/git/branches"))
        return list([
          { branch: "main", expectedOid: oid, busy: true },
          { branch: tree.branch, expectedOid: oid, busy: false },
        ]);
      if (path.endsWith("/git/status")) {
        const target = path.includes(tree.id);
        return reply({
          revision: 1,
          head: target && advanced ? "7".repeat(40) : oid,
          branch: target ? tree.branch : "main",
          staged: [],
          changes: target && dirty ? changes : [],
        });
      }
      if (path === "workspaces/" + tree.id + "/git/diff")
        return reply({
          revision: 1,
          scope: "worktree",
          binary: false,
          path: "same.ts",
          patch: "+managed",
        });
      if (path.endsWith("/native")) {
        discoveries.push(url.search);
        const rpi = url.searchParams.get("provider") === "rpi";
        const model = rpi ? "test/example" : managed.model;
        const requested =
          body?.workspaceId ?? url.searchParams.get("workspaceId");
        return reply({
          ...(requested === tree.id ? managed : original),
          git: true,
          canManage: false,
          status: "ready",
          version: "1",
          profiles: [],
          models: [
            {
              id: model,
              inputs: ["text"],
              efforts: ["low"],
              defaultEffort: "low",
            },
          ],
        });
      }
      const session = path.includes(managed.id) ? managed : original;
      const scope = {
        serverId: identity.serverId,
        sessionId: session.id,
        epoch: "first",
        throughSeq: 0,
      };
      if (path.endsWith("/snapshot"))
        return reply({
          ...scope,
          binding: session,
          revision: 1,
          activeTurn: null,
          recentItems: [],
          openItems: [],
        });
      if (path.endsWith("/events"))
        return reply({ ...scope, highSeq: 0, items: [] });
      if (path === "sessions/" + session.id) return reply(session);
      return list([]);
    });
    const origin = "http://127.0.0.1:" + address.port;
    await page.goto(origin + "/#session/" + original.id);
    await draft.fill("Keep me");
    await picker();
    await page.keyboard.press("Escape");
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("Keep me");
    await picker();
    await button("New worktree").click();
    await page.getByLabel("New branch name").fill("review/new");
    await button("Preview branch").click();
    await expect(button("Confirm branch creation")).toBeVisible();
    expect(writes).toEqual([
      {
        action: "branchCreate",
        branch: "review/new",
        startPoint: "HEAD",
        revision: 1,
      },
    ]);
    await button("Confirm branch creation").click();
    await expect(button("Confirm creation")).toBeVisible();
    expect(writes).toHaveLength(2);
    await button("Cancel").click();
    await button("New worktree").click();
    await page.getByLabel("Local branch").selectOption(tree.branch);
    await button("Review creation").click();
    await expect(page.locator(".tree-picker")).toContainText(oid);
    expect(writes).toHaveLength(2);
    await button("Confirm creation").click();
    const row = page.getByRole("button", { name: /fix\/(cache|renamed)/ });
    await expect(row).toHaveAttribute("aria-pressed", "true");
    expect(writes.slice(2)).toEqual([
      {
        action: "create",
        branch: tree.branch,
        expectedOid: oid,
        confirm: true,
      },
    ]);
    await button("Rename branch").click();
    await page.getByLabel("New branch name").fill("main");
    await button("Review rename").click();
    await expect(page.getByText(/Branch already exists/)).toBeVisible();
    await expect(button("Confirm rename")).toHaveCount(0);
    await expect(page.getByLabel("New branch name")).toHaveValue("main");
    await page.getByLabel("New branch name").fill("fix/renamed");
    await button("Review rename").click();
    await expect(page.locator(".tree-picker")).toContainText("fix/cache");
    await expect(page.locator(".tree-picker")).toContainText("fix/renamed");
    await expect(page.locator(".tree-picker")).toContainText("yiwo-" + tree.id);
    await button("Cancel").click();
    expect(writes).toHaveLength(3);
    await button("Rename branch").click();
    await page.getByLabel("New branch name").fill("fix/renamed");
    await button("Review rename").click();
    await button("Confirm rename").click();
    await expect(
      page.getByRole("button", { name: /fix\/renamed/ }),
    ).toHaveAttribute("aria-pressed", "true");
    expect(writes.slice(3)).toEqual([
      {
        action: "rename",
        workspaceId: tree.id,
        branch: "fix/cache",
        newBranch: "fix/renamed",
        expectedOid: oid,
        confirm: true,
      },
    ]);
    await button("Rename branch").click();
    await page.getByLabel("New branch name").fill("fix/unconfirmed");
    await button("Review rename").click();
    refuse = true;
    await button("Confirm rename").click();
    await expect(page.getByRole("alert")).toContainText("may be partial");
    expect(renameKey).toMatch(/^[0-9a-f-]{36}$/);
    await expect(page.getByRole("alert")).toContainText(renameKey);
    dirty = true;
    await button("Cancel").click();
    await expect(row).toContainText("Modified");
    await expect(button("Rename branch")).toBeDisabled();
    await expect(page.locator(".tree-picker")).toContainText(renameKey);
    expect(writes).toHaveLength(5);
    dirty = false;
    await button("Refresh").click();
    await expect(row).toContainText("Clean");
    const refusedKey = renameKey;
    lost = true;
    await button("Rename branch").click();
    await page.getByLabel("New branch name").fill("fix/unknown");
    await button("Review rename").click();
    await button("Confirm rename").click();
    await expect(page.getByRole("alert")).toContainText("may be partial");
    expect(renameKey).not.toBe(refusedKey);
    await expect(page.getByRole("alert")).toContainText(renameKey);
    lost = false;
    await button("Refresh").click();
    await expect(page.locator(".tree-picker")).toContainText(renameKey);
    await expect(row).toContainText("Clean");
    expect(writes).toHaveLength(6);
    await button("Remove worktree").click();
    await button("Confirm removal").click();
    await expect(page.getByRole("alert")).toContainText("local changes");
    expect(writes.at(-1)).toEqual({
      action: "remove",
      workspaceId: tree.id,
      branch: tree.branch,
      expectedOid: oid,
      confirm: true,
    });
    dirty = true;
    await button("Refresh").click();
    await expect(row).toContainText("Modified");
    await expect(button("Rename branch")).toBeDisabled();
    await expect(button("Remove worktree")).toBeDisabled();
    // An external commit advances the same branch. Only removal requires the original tip.
    dirty = false;
    advanced = true;
    await button("Refresh").click();
    await expect(row).toContainText("Clean");
    await expect(button("Rename branch")).toBeDisabled();
    await expect(button("Remove worktree")).toBeDisabled();
    await expect(button("Use this worktree")).toBeEnabled();
    await button("Use this worktree").click();
    dirty = true;
    await expect(page.locator(".native-setup")).toContainText(managed.root);
    await expect(
      page.getByText(/Open Changes in a session on this worktree/),
    ).toBeVisible();
    await page.getByRole("button", { name: /RPi/ }).click();
    await expect(page.locator(".native-setup")).toContainText("test/example");
    await page.getByRole("button", { name: /Codex/ }).click();
    await button("Create private session").click();
    await expect(page.locator(".thread-actions")).toContainText(managed.root);
    expect(writes.slice(7)).toEqual([
      expect.objectContaining({ action: "select", workspaceId: tree.id }),
      expect.objectContaining({ workspaceId: tree.id, profileId: "codex" }),
    ]);
    expect(discoveries).toContain("?workspaceId=" + tree.id + "&provider=rpi");
    expect(discoveries).toContain("?workspaceId=" + tree.id);
    await page.reload();
    await expect(page.locator(".crumb .branch")).toHaveText(tree.branch);
    await page
      .locator(".thread-actions")
      .getByRole("link", { name: "Changes" })
      .click();
    await expect(page.locator(".review-pane pre")).toContainText("+managed");
    await page
      .locator(".session-nav")
      .getByRole("link", { name: "Original" })
      .click();
    await expect(draft).toHaveValue("Keep me");
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 390, height: 844 });
    await picker();
    await row.click();
    await expect(row).toContainText("In use");
    await expect(button("Rename branch")).toBeDisabled();
    await expect(button("Remove worktree")).toBeDisabled();
    await button("Use this worktree").click();
    await page.getByRole("link", { name: /Repair/ }).click();
    await expect(page.locator(".thread-actions")).toContainText(managed.root);
    await page.locator(".crumb .branch").click();
    await expect(row).toHaveAttribute("aria-pressed", "true");
    await button("Use this worktree").click();
    await expect(button("New session")).toBeEnabled();
    await button("New session").click();
    await expect(page.locator(".native-setup")).toContainText(
      "Concurrent edits",
    );
    await expect(button("Manage Git")).toHaveCount(0);
    await button("Choose worktree").click();
    await page.getByRole("button", { name: /main/ }).click();
    await button("Use this worktree").click();
    await expect(page.getByRole("link", { name: /Original/ })).toBeVisible();
    await button("New session").click();
    await expect(page.locator(".native-setup code")).toHaveText(original.root);
    await expect(page.locator(".native-setup")).toContainText(
      "Concurrent edits",
    );
    await expect(button("Create private session")).toBeEnabled();
    const count = discoveries.length;
    await page.goto(
      origin + "/#project/" + project.id + "/new/" + "9".repeat(32),
    );
    await expect(page.getByRole("alert")).toContainText("removed");
    await expect(button("Create private session")).toHaveCount(0);
    expect(discoveries).toHaveLength(count);
    expect(writes).toHaveLength(9);
  } finally {
    await vite.close();
  }
});

test("a busy directory warns without exposing a private session and the warning follows the selection", async ({
  page,
}) => {
  const vite = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const project = {
    id: "d".repeat(32),
    name: "Atlas",
    workspaceId: "e".repeat(32),
  };
  const base = {
    id: project.workspaceId,
    default: true,
    execute: true,
    gitWrite: true,
    writableOverlap: false,
    busy: true,
  };
  const tree = {
    ...base,
    id: "1".repeat(32),
    default: false,
    branch: "isolated",
    expectedOid: "f".repeat(40),
    busy: false,
  };
  const warning = page.getByText(/Concurrent edits can conflict/);
  let writes = 0;
  try {
    const address = vite.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const path = url.pathname.slice("/api/v1/".length);
      const reply = (json: object) => route.fulfill({ json });
      const list = (items: object[]) => reply({ items, nextCursor: null });
      if (request.method() !== "GET") writes++;
      if (path === "auth/browser")
        return reply({
          state: "authenticated",
          username: "lin",
          serverId: "a".repeat(32),
          deviceId: "b".repeat(32),
          csrfToken: "c".repeat(64),
        });
      if (path === "projects") return list([project]);
      if (path.endsWith("/workspaces")) return list([base, tree]);
      if (path.endsWith("/git/status"))
        return reply({
          revision: 1,
          head: tree.expectedOid,
          branch: path.includes(tree.id) ? tree.branch : "main",
          staged: [],
          changes: [],
        });
      if (path.endsWith("/native")) {
        const managed = url.searchParams.get("workspaceId") === tree.id;
        return reply({
          workspaceId: managed ? tree.id : base.id,
          host: "worker",
          root: managed ? "yiwo-" + tree.id : "atlas",
          git: true,
          canManage: false,
          status: "ready",
          version: "1",
          profiles: [],
          models: [
            {
              id: "model",
              inputs: ["text"],
              efforts: ["low"],
              defaultEffort: "low",
            },
          ],
        });
      }
      return list([]);
    });
    await page.goto("http://127.0.0.1:" + address.port);
    await page.getByRole("link", { name: /Atlas/ }).click();
    await expect(warning).toBeVisible();
    await page.locator(".rail-account").click();
    await page.getByRole("combobox", { name: "Theme" }).selectOption("dark");
    await expect(
      page.getByRole("button", { name: "Browse workspace files" }),
    ).toHaveCount(1);
    await page.getByRole("button", { name: "Choose worktree" }).click();
    await expect(page.getByRole("button", { name: /main/ })).toContainText(
      "In use",
    );
    await expect(page.locator(".tree-picker")).toContainText(
      "Concurrent edits can conflict",
    );
    await page.getByRole("button", { name: /isolated/ }).click();
    await expect(warning).toHaveCount(0);
    await page.getByRole("button", { name: "Use this worktree" }).click();
    await expect(page.locator(".native-setup")).toContainText(
      "yiwo-" + tree.id,
    );
    await expect(warning).toHaveCount(0);
    expect(writes).toBe(0);
  } finally {
    await vite.close();
  }
});
