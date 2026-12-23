import { expect, test } from "@playwright/test";
import { preview } from "vite";

test("session links reopen authorized reads and leave the draft untouched", async ({
  page,
  context,
}) => {
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const identity = {
    state: "authenticated",
    username: "lin",
    serverId: "a".repeat(32),
    deviceId: "b".repeat(32),
    csrfToken: "c".repeat(64),
  };
  const project = {
    id: "d".repeat(32),
    workspaceId: "e".repeat(32),
    name: "Garden",
  };
  const binding = {
    provider: "codex",
    bindingId: "binding",
    profileId: "codex",
    profileRevision: 1,
    host: "worker",
    root: "projects/garden",
    model: "example",
    effort: "low",
  };
  const sid = "f".repeat(32);
  const session = {
    ...binding,
    id: sid,
    workspaceId: project.workspaceId,
    title: "Update",
    lastSeq: 0,
  };
  const scope = {
    serverId: identity.serverId,
    sessionId: sid,
    epoch: "initial",
    throughSeq: 0,
  };
  const filename = "entry #2.ts";
  let denied = false,
    denyFile = false,
    revokeAfterPatch = false,
    stale = false,
    writes = 0;
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await context.route("**/api/v1/**", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const path = url.pathname.slice("/api/v1/".length);
      if (request.method() !== "GET") writes++;
      const reply = (json: object) => route.fulfill({ json });
      if (path === "auth/browser") return reply(identity);
      if (path.endsWith("/snapshot"))
        return reply({
          ...scope,
          binding,
          revision: 1,
          activeTurn: null,
          recentItems: [],
          openItems: [],
        });
      if (path.endsWith("/events"))
        return reply({ ...scope, highSeq: 0, items: [] });
      if (path === "sessions/" + sid)
        return denied ? route.fulfill({ status: 403 }) : reply(session);
      const workspace = "workspaces/" + project.workspaceId + "/";
      if (path === workspace + "git/status")
        return reply({
          revision: 2,
          staged: [],
          changes: [
            ...Array.from({ length: 27 }, (_, i) =>
              i === 0 ? "a.ts" : "b" + i + ".ts",
            ),
            filename,
          ].map((path) => ({
            path,
            change: "M",
            digest: "a".repeat(64),
          })),
        });
      if (path === workspace + "git/diff") {
        if (revokeAfterPatch) denied = true;
        const file = url.searchParams.get("path");
        if (file === "a.ts") return route.fulfill({ status: 413 });
        return reply({
          revision: stale ? 3 : 2,
          scope: "worktree",
          path: file,
          binary: false,
          patch: "-old\n+new " + file,
        });
      }
      if (path === workspace + "tree")
        return reply({
          items: [{ name: filename, kind: "file" }],
          nextCursor: null,
        });
      if (path === workspace + "search" && url.searchParams.get("q") === "img")
        return reply({
          items: [{ path: filename, offset: 1 }],
          nextCursor: null,
        });
      if (path === workspace + "file") {
        if (denyFile) return route.fulfill({ status: 403 });
        const offset = Number(url.searchParams.get("offset"));
        return reply({
          kind: "text",
          size: 7,
          text: "<img />".slice(offset),
          offset,
          nextOffset: null,
        });
      }
      return reply({
        items:
          path === "sessions"
            ? [session]
            : path === "projects"
              ? [project]
              : [],
        nextCursor: null,
      });
    });
    const base = `http://127.0.0.1:${address.port}/#session/${sid}`;
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(base);
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    await draft.fill("private draft");
    await page
      .locator(".thread-actions")
      .getByRole("link", { name: "Changes" })
      .click({ timeout: 3000 });
    const pane = page.locator(".review-pane");
    await expect(pane.getByRole("alert")).toContainText("patch");
    await pane.getByRole("link", { name: /entry #2/ }).click();
    const diff = base + "/review/worktree/" + encodeURIComponent(filename);
    await expect(page).toHaveURL(diff);
    await expect(pane.locator("pre")).toContainText("+new " + filename);
    await expect(pane.locator("pre")).toBeInViewport();
    await expect(pane.locator('[aria-current="page"]')).toBeInViewport();
    await expect(draft).toBeVisible();
    await page.getByRole("button", { name: "Collapse sidebar" }).click();
    await expect(pane.locator("pre")).toContainText("+new " + filename);
    await pane.getByRole("link", { name: "Files" }).click();
    await pane.getByRole("link", { name: /entry #2/ }).click();
    await expect(pane.locator("pre")).toHaveText("<img />");
    await expect(pane.locator("img")).toHaveCount(0);
    const fileURL = base + "/files/file/0/" + encodeURIComponent(filename);
    await expect(page).toHaveURL(fileURL);
    await page.goBack();
    await expect(pane.locator("pre")).toHaveCount(0);
    await page.goForward();
    await expect(pane.locator("pre")).toHaveText("<img />");
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(draft).toBeHidden();
    await pane.getByRole("link", { name: "Changes" }).click();
    await expect(page).toHaveURL(diff);
    await expect(pane.locator("pre")).toContainText("+new " + filename);
    await pane.getByRole("link", { name: "Back to chat" }).click();
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("private draft");
    await page.goBack();
    await expect(pane.locator("pre")).toContainText("+new " + filename);
    await page.reload();
    await expect(pane.locator("pre")).toContainText("+new " + filename);
    const tab = await context.newPage();
    await tab.goto(fileURL);
    await expect(tab.locator(".review-pane pre")).toHaveText("<img />");
    await tab.goto(diff);
    await expect(tab.locator(".review-pane pre")).toContainText(
      "+new " + filename,
    );
    await tab.close();
    const refresh = pane.getByRole("button", { name: "Refresh" });
    stale = true;
    await refresh.click();
    await expect(pane.getByRole("alert")).toContainText("changed");
    await expect(pane.locator("pre")).toHaveCount(0);
    stale = false;
    revokeAfterPatch = true;
    await refresh.click();
    await expect(pane.getByRole("alert")).toContainText("Access");
    await expect(pane).not.toContainText(filename);
    await expect(pane.locator("pre")).toHaveCount(0);
    revokeAfterPatch = denied = false;
    await refresh.click();
    await expect(pane.locator("pre")).toContainText("+new " + filename);
    await pane.getByRole("link", { name: "Files" }).click();
    const search = pane.getByRole("searchbox", {
      name: "Search text in folder",
    });
    await search.fill("img");
    await search.press("Enter");
    const result = pane
      .locator(".pane-search")
      .getByRole("link", { name: filename });
    const matchURL = base + "/files/file/1/" + encodeURIComponent(filename);
    await expect(result).toHaveAttribute("href", new URL(matchURL).hash);
    await result.press("Enter");
    await expect(page).toHaveURL(matchURL);
    await expect(pane.locator("pre mark")).toHaveText("img");
    const direct = await context.newPage();
    await direct.goto(matchURL);
    await expect(direct.locator(".review-pane pre")).toHaveText("img />");
    await expect(direct.locator(".review-pane mark")).toHaveCount(0);
    await direct.close();
    denyFile = true;
    await refresh.click();
    await expect(pane.getByRole("alert")).toContainText("Access");
    await expect(pane.locator("pre")).toHaveCount(0);
    denyFile = false;
    await refresh.click();
    await expect(pane.locator("pre")).toHaveText("img />");
    await expect(pane.locator("pre mark")).toHaveCount(0);
    expect(writes).toBe(0);
  } finally {
    await server.close();
  }
});
