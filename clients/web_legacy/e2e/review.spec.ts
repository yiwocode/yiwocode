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
  let content = "<img />";
  let denied = false,
    refuse = "",
    denyFile = false,
    newStaged = false,
    revokeAfterPatch = false,
    stale = false,
    version = "",
    writes = 0;
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await context.route("**/api/v1/**", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const path = url.pathname.slice("/api/v1/".length);
      if (path === "projects/directories") {
        expect(request.method()).toBe("PUT");
        expect(request.postDataJSON()).toEqual({ path: "" });
        return route.fulfill({
          json: {
            host: "worker",
            path: "",
            git: false,
            directories: ["garden"],
          },
        });
      }
      if (request.method() !== "GET") writes++;
      if (refuse && path.endsWith(refuse))
        return route.fulfill({ status: 403 });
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
      if (
        version &&
        (path.endsWith("/inputs/review") || path.endsWith("/inputs/context"))
      ) {
        const item = {
          path: filename,
          name: filename,
          mediaType: "text/plain",
          size: content.length,
          sha256: "e".repeat(64),
          version,
        };
        if (path.endsWith("/inputs/review")) {
          expect(request.method()).toBe("GET");
          if (newStaged && url.searchParams.get("path") === "notes.md")
            return route.fulfill({ status: 413 });
          expect(url.searchParams.get("path")).toBe(filename);
          return reply({
            sessionId: sid,
            items: [{ ...item, text: content, gitBlob: "f".repeat(40) }],
          });
        }
        expect(request.postDataJSON()).toEqual({ paths: [filename] });
        return reply({ sessionId: sid, items: [item] });
      }
      if (
        version &&
        path.endsWith("/changes") &&
        url.searchParams.get("view") === "turns"
      )
        return reply({
          partial: false,
          items: ["3", "4"].map((key, i) => ({
            turnId: key.repeat(32),
            bindingId: "a".repeat(32),
            seq: 9 - i,
            source: "toolReported",
            files: [
              {
                path: filename,
                patch:
                  "index aaaaaaa..fffffff 100644\n@@ -1 +1,251 @@\n-" +
                  key +
                  "\n+<img />\n" +
                  "+row\n".repeat(250),
              },
            ],
          })),
        });
      const workspace = "workspaces/" + project.workspaceId + "/";
      if (path.endsWith("/git-write-check"))
        return reply({ writableOverlap: false });
      if (path === workspace + "git/status")
        return reply({
          revision: 2,
          branch: "main",
          head: "1".repeat(40),
          staged: newStaged
            ? [{ path: "notes.md", change: "M", digest: "c".repeat(64) }]
            : [],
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
        if (file === "b1.ts")
          return reply({
            revision: 2,
            scope: "worktree",
            path: file,
            binary: true,
          });
        return reply({
          revision: stale ? 3 : 2,
          scope: url.searchParams.get("scope"),
          path: file,
          binary: false,
          patch: "-old\n+new " + file,
        });
      }
      if (path === workspace + "tree")
        return reply({
          items: [
            ...Array.from({ length: version ? 27 : 0 }, (_, i) => ({
              name: "a" + i + ".ts",
              kind: "file",
            })),
            { name: filename, kind: "file" },
          ],
          nextCursor: null,
        });
      if (
        path === workspace + "search" &&
        url.searchParams.get("q") === "needle"
      )
        return reply({
          items: [{ path: filename, offset: content.indexOf("needle") }],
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
          size: content.length,
          text: content.slice(offset),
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
    content = "row\n".repeat(249) + "needle\n";
    version = "3".repeat(64);
    await page.setViewportSize({ width: 1440, height: 900 });
    const outer = pane.locator(".pane-scroll");
    await page.goto(base + "/files");
    await expect(pane.getByText(filename, { exact: true })).toBeVisible();
    await outer.evaluate((el) => (el.scrollTop = 145));
    await expect(outer).toHaveJSProperty("scrollTop", 145);
    await draft.fill("draft parent update");
    await draft.fill("private draft");
    await expect(outer).toHaveJSProperty("scrollTop", 145);
    await page.goto(fileURL);
    const line = pane.getByRole("button", { name: "Line 1", exact: true });
    await line.click();
    for (let i = 0; i < 2; i++) {
      await search.fill("needle");
      await search.press("Enter");
      await result.click();
      await expect(pane.locator("pre mark")).toHaveText("needle");
      await expect(
        pane.getByRole("button", { name: "Line 250" }),
      ).toBeVisible();
    }
    content = "<img />";
    version = "1".repeat(64);
    await page.goto(fileURL);
    await line.click();
    await page.setViewportSize({ width: 1440, height: 900 });
    await expect(pane.getByRole("searchbox")).toBeVisible();
    await expect(pane.locator('.review-list [aria-current="page"]')).toHaveText(
      filename,
    );
    await page.getByRole("button", { name: "Expand sidebar" }).click();
    const add = page.getByRole("button", { name: /Add project/ });
    const cancel = page.getByRole("button", { name: "Cancel", exact: true });
    const neighbors = pane.locator(".file-neighbors .review-list");
    await neighbors.evaluate((el) => (el.scrollTop = 192));
    await expect(neighbors).toHaveJSProperty("scrollTop", 192);
    await add.click();
    await cancel.click();
    await expect(line).toHaveAttribute("aria-pressed", "true");
    await expect(neighbors).toHaveJSProperty("scrollTop", 192);
    await add.click();
    version = "5".repeat(64);
    await cancel.click();
    await expect(line).toHaveAttribute("aria-pressed", "false");
    await line.click();
    const preview = await pane.locator(".line-review").boundingBox();
    const tree = await pane.locator(".review-list").boundingBox();
    expect(preview!.x + preview!.width).toBeLessThan(tree!.x);
    await page.setViewportSize({ width: 390, height: 844 });
    expect(writes).toBe(0);
    version = "2".repeat(64);
    const quote = pane.getByRole("button", { name: "Quote 1" });
    // Keep the regular session and event polls successful. A refusal on a
    // subordinate resource must clear the entire pane on its own.
    refuse = "/inputs/context";
    await quote.click();
    await expect(pane.getByRole("alert")).toContainText("Access");
    await expect(pane.locator("pre, .review-list")).toHaveCount(0);
    refuse = "/inputs/review";
    await refresh.click();
    await expect(pane.getByRole("alert")).toContainText("Access");
    await expect(pane.locator("pre, .review-list")).toHaveCount(0);
    refuse = "";
    version = "1".repeat(64);
    await refresh.click();
    await expect(line).toHaveAttribute("aria-pressed", "false");
    await line.click();
    version = "2".repeat(64);
    await quote.click();
    await expect(pane.getByRole("alert")).toContainText("reselect");
    await refresh.click();
    await line.click();
    await quote.click();
    await expect(page).toHaveURL(base);
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("private draft");
    await expect(page.getByText(/22222222/).first()).toBeVisible();
    const menu = page.getByRole("button", { name: "Menu", exact: true });
    await menu.click();
    await add.click();
    await cancel.click();
    const filesLink = page
      .locator(".thread-actions")
      .getByRole("link", { name: "Files" });
    await expect(filesLink).toHaveAttribute("href", new URL(fileURL).hash);
    await filesLink.click();
    await expect(line).toHaveAttribute("aria-pressed", "true");
    await pane.getByRole("button", { name: "Replace reference 1" }).click();
    await expect(draft).toBeFocused();
    await expect(page.getByText(/22222222/)).toHaveCount(1);
    content = "<img />\n" + "row\n".repeat(250);
    version = "6".repeat(64);
    const report = base + "/review/turn/";
    const select = pane.getByRole("combobox", { name: "Turn report" });
    refuse = "/changes";
    await page.goto(report + "4".repeat(32));
    await expect(pane.getByRole("alert")).toContainText("Access");
    await expect(pane.locator("pre, .review-list")).toHaveCount(0);
    await expect(pane).not.toContainText("All worktree changes");
    refuse = "";
    await refresh.click();
    await expect(select).toHaveValue("4".repeat(32));
    await expect(pane.locator("pre")).toContainText("-4");
    await select.selectOption("3".repeat(32));
    await expect(page).toHaveURL(report + "3".repeat(32));
    await page.reload();
    await expect(select).toHaveValue("3".repeat(32));
    await line.click();
    await page.setViewportSize({ width: 390, height: 560 });
    const code = pane.locator(".line-review pre");
    await code.evaluate((el) => (el.scrollTop = 350));
    await outer.evaluate((el) => (el.scrollTop = 58));
    await expect(code).toHaveJSProperty("scrollTop", 350);
    await expect(outer).toHaveJSProperty("scrollTop", 58);
    await menu.click();
    await add.click();
    await cancel.click();
    await expect(select).toHaveValue("3".repeat(32));
    await expect(line).toHaveAttribute("aria-pressed", "true");
    await expect(code).toHaveJSProperty("scrollTop", 350);
    await expect(outer).toHaveJSProperty("scrollTop", 58);
    await pane.getByRole("link", { name: "Back to chat" }).click();
    await menu.click();
    await add.click();
    await cancel.click();
    await page
      .locator(".thread-actions")
      .getByRole("link", { name: "Changes" })
      .click();
    await expect(page).toHaveURL(base + "/review");
    await expect(select).toHaveValue("3".repeat(32));
    await expect(line).toHaveAttribute("aria-pressed", "true");
    await expect(code).toHaveJSProperty("scrollTop", 350);
    await expect(outer).toHaveJSProperty("scrollTop", 58);
    await pane.getByRole("button", { name: "More lines" }).click();
    await expect(code).toHaveJSProperty("scrollTop", 0);
    await code.evaluate((el) => (el.scrollTop = 231));
    await menu.click();
    await add.click();
    await cancel.click();
    await expect(code).toHaveJSProperty("scrollTop", 231);
    await expect(line).toHaveCount(0);
    await pane.getByRole("button", { name: "Earlier lines" }).click();
    await expect(line).toHaveAttribute("aria-pressed", "true");
    await page.setViewportSize({ width: 390, height: 844 });
    await pane.getByRole("link", { name: "Back to chat" }).click();
    await expect(draft).toHaveValue("private draft");
    await page.goBack();
    await expect(line).toHaveAttribute("aria-pressed", "true");
    await select.selectOption("4".repeat(32));
    await expect(select).toHaveValue("4".repeat(32));
    await expect(line).toHaveAttribute("aria-pressed", "false");
    await expect(code).toHaveJSProperty("scrollTop", 0);
    await select.selectOption("");
    await expect(page).toHaveURL(base + "/review/all");
    await page.reload();
    await expect(select).toHaveValue("");
    await expect(pane).toContainText("All worktree changes");
    const dialog = page.getByRole("dialog");
    const commit = pane.getByRole("button", { name: "Review commit" });
    const before = writes;
    await commit.click();
    const msg = dialog.getByRole("textbox", { name: "Commit message" });
    await msg.fill("Keep the draft");
    await expect(
      dialog.getByRole("checkbox", { name: "Worktree · b1.ts" }),
    ).toBeDisabled();
    await expect(
      dialog.getByRole("checkbox", { name: "Worktree · b2.ts" }),
    ).toBeEnabled();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await commit.click();
    await expect(msg).toHaveValue("Keep the draft");
    newStaged = true;
    await dialog.getByRole("button", { name: "Refresh Git" }).click();
    await expect(dialog).toContainText("notes.md");
    await dialog.getByRole("button", { name: "Refresh and review" }).click();
    const note = dialog.getByRole("checkbox", { name: "Staged · notes.md" });
    await expect(note).toBeDisabled();
    await dialog
      .getByRole("button", { name: "Review all staged changes" })
      .click();
    await expect(note).toBeChecked();
    await dialog.getByRole("button", { name: "Refresh Git" }).click();
    await expect(
      dialog.getByRole("button", { name: /Preview commit/ }),
    ).toBeDisabled();
    await expect(note).not.toBeChecked();
    await expect(msg).toHaveValue("Keep the draft");
    refuse = "/git-write-check";
    await expect(dialog).toContainText("Git access could not be verified");
    await expect(msg).toHaveCount(0);
    await expect(dialog.locator("pre")).toHaveCount(0);
    await dialog.getByRole("button", { name: "Return to review" }).click();
    refuse = "";
    await commit.click();
    await expect(msg).toHaveValue("");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    expect(writes).toBe(before);
    newStaged = false;
    await page.goto(base);
    await page.goto(report + "3".repeat(32));
    await expect(select).toHaveValue("3".repeat(32));
    await expect(pane.locator("pre")).toContainText("-3");
    await page.goto(report + "5".repeat(32));
    await expect(pane).toContainText("no longer available");
    await expect(pane.locator(".pane-diff")).toHaveCount(0);
  } finally {
    await server.close();
  }
});
