import { expect, test } from "@playwright/test";
import { preview } from "vite";

test("switch directly between authorized sessions without replaying actions", async ({
  page,
}) => {
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const identity = {
    state: "authenticated",
    username: "lin",
    serverId: "a".repeat(32),
    deviceId: "b".repeat(32),
    csrfToken: "c".repeat(64),
  };
  const garden = {
    id: "d".repeat(32),
    name: "Garden",
    workspaceId: "e".repeat(32),
  };
  const atlas = {
    id: "a".repeat(32),
    name: "Atlas",
    workspaceId: "f".repeat(32),
  };
  const binding = {
    bindingId: "binding",
    profileId: "codex",
    profileRevision: 1,
    provider: "codex",
    host: "worker",
    root: "projects/garden",
    model: "server-name/long-example-model-with-version-2026",
    effort: "low",
  };
  const base = {
    ...binding,
    workspaceId: garden.workspaceId,
    title: "Repair cache",
    lastSeq: 0,
  };
  const first = { ...base, id: "1".repeat(32) };
  const other = { ...base, id: "2".repeat(32), workspaceId: atlas.workspaceId };
  const shared = {
    ...base,
    id: "5".repeat(32),
    shared: true,
    title: "Shared notes",
    workspaceId: garden.workspaceId,
    lastSeq: 1,
  };
  const pending = {
    ...base,
    id: "3".repeat(32),
    title: "Write tests",
    lastSeq: 3,
    activity: "waiting_input",
  };
  const running = {
    ...base,
    id: "4".repeat(32),
    title: "Build",
    lastSeq: 2,
    activity: "running",
  };
  const extra = Array.from({ length: 40 }, (_, i) => ({
    ...base,
    id: (i + 100).toString().padStart(32, "0"),
    title: "Session " + i,
  }));
  let revoked = false,
    directoryReads = 0,
    writes = 0;
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const picker = page.getByRole("dialog", { name: "Switch sessions" });
  const search = page.getByRole("textbox", { name: "Search", exact: true });
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Expected a preview server");
    await page.route("**/api/v1/**", (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname.slice("/api/v1/".length);
      const reply = (json: object) => route.fulfill({ json });
      if (path === "projects/directories" && request.method() === "PUT") {
        directoryReads++;
        return reply({ host: "worker", path: "", git: false, directories: [] });
      }
      if (request.method() !== "GET") writes++;
      const isShared = path.split("/")[1] === shared.id;
      const scope = {
        serverId: identity.serverId,
        sessionId: path.split("/")[1],
        epoch: "initial",
        throughSeq: isShared ? shared.lastSeq : 0,
      };
      if (path === "auth/browser") return reply(identity);
      if (path.endsWith("/snapshot"))
        return reply({
          ...scope,
          shared: isShared,
          binding: isShared
            ? {
                bindingId: binding.bindingId,
                profileId: binding.profileId,
                profileRevision: 1,
              }
            : binding,
          revision: 1,
          activeTurn: null,
          recentItems: [],
          openItems: [],
        });
      if (path.endsWith("/events"))
        return reply({
          ...scope,
          highSeq: scope.throughSeq,
          items: Array.from({ length: scope.throughSeq }, (_, i) => ({
            kind: "event",
            version: 1,
            sessionId: shared.id,
            timestamp: "2026-12-18T12:00:00Z",
            seq: i + 1,
            turnId: "turn",
            requestId: "r",
            type: "tool.delta",
            itemId: "result",
            attribution: {
              actor: { actorId: first.id, clientKind: "web" },
              execution: binding,
            },
            payload: { text: "Progress" },
          })).slice(
            Number(new URL(request.url()).searchParams.get("afterSeq")),
          ),
        });
      if (path.endsWith("/git/status"))
        return path.includes(atlas.workspaceId) && !revoked
          ? reply({ branch: "fix/cache" })
          : route.fulfill({ status: 403 });
      if (path === "projects")
        return reply({
          items: revoked ? [garden] : [garden, atlas],
          nextCursor: null,
        });
      if (path === "sessions")
        return reply({
          items: [
            first,
            pending,
            running,
            ...extra,
            ...(revoked ? [] : [other, shared]),
          ],
          nextCursor: null,
        });
      return reply({ items: [], nextCursor: null });
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`http://127.0.0.1:${address.port}/#session/${first.id}`);
    const neighbor = page
      .locator(".session-list a")
      .filter({ hasText: /Session 12\b/ });
    await draft.press("Control+k");
    await search.fill("Session 12");
    await expect(page.locator("#palette-results a")).toContainText(
      "Session 12",
    );
    await search.press("Shift+Enter");
    await expect(draft).toHaveCount(2);
    await draft.first().fill("Primary");
    await draft.last().fill("Secondary");
    const peer = page.locator("article[data-secondary=true]");
    await peer.getByRole("link", { name: "Files", exact: true }).click();
    await expect(peer.locator(".review-pane")).toBeVisible();
    await expect(page).toHaveURL(new RegExp(first.id + "$"));
    await peer.locator(".pane-back").click();
    await expect(draft.last()).toHaveValue("Secondary");
    const divider = page.getByRole("separator", { name: "Resize panes" });
    await divider.press("ArrowRight");
    await expect(divider).toHaveAttribute("aria-valuenow", "55");
    await button("Swap panes").first().click();
    await expect(page.locator(".panes")).toHaveAttribute(
      "data-reverse",
      "true",
    );
    await button("Close split").first().click();
    await expect(draft).toHaveValue("Primary");
    await neighbor.click({ modifiers: ["Shift"] });
    await expect(draft.last()).toHaveValue("Secondary");
    await draft.last().fill("");
    await button("Close split").first().click();
    await page
      .locator('a[href="#session/' + other.id + '"]')
      .first()
      .click({ modifiers: ["Shift"] });
    await expect(draft).toHaveCount(2);
    await page.evaluate(() => {
      document.addEventListener(
        "click",
        (event) => {
          const link =
            event.target instanceof Element && event.target.closest("a");
          if (link) {
            event.preventDefault();
            document.body.dataset.sessionTarget = link.hash;
          }
        },
        { once: true },
      );
    });
    await draft.last().press("Alt+n");
    await expect(page.locator("body")).toHaveAttribute(
      "data-session-target",
      "#project/" + atlas.id,
    );
    await button("Close split").first().click();
    await draft.fill("Draft /compact");
    await draft.evaluate((el: HTMLTextAreaElement) =>
      el.setSelectionRange(1, 4),
    );
    const list = page.locator(".session-list");
    await expect(list.locator("a[aria-current]")).toContainText("Repair cache");
    await list.evaluate((el) => {
      el.scrollTop = 390;
    });
    const history = await page.evaluate(() => window.history.length);
    await button("Collapse sidebar").click();
    await button("Expand sidebar").click();
    await expect.poll(() => list.evaluate((el) => el.scrollTop)).toBe(390);
    await expect(page.locator(".session-nav footer")).toBeInViewport();
    await button("Switch sessions").click();
    await expect(search).toBeFocused();
    await search.fill("repair");
    await expect(picker.getByRole("link")).toHaveCount(2);
    await expect(picker.getByText("Draft", { exact: true })).toBeVisible();
    await search.fill("atlas");
    await expect(picker.getByRole("link")).toContainText("fix/cache");
    await search.fill("");
    await picker.getByRole("button", { name: "Requests" }).click();
    await expect(picker.getByRole("link")).toContainText("Write tests");
    await picker.getByRole("button", { name: "Running" }).click();
    await expect(picker.getByRole("link")).toContainText("Build");
    running.lastSeq++;
    shared.lastSeq++;
    await picker.getByRole("button", { name: "Unread" }).click();
    await expect(picker.getByRole("link", { name: /Build/ })).toBeVisible();
    await expect(
      picker.getByRole("link", { name: /Shared notes/ }),
    ).toBeVisible();
    await search.press("Escape");
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("Draft /compact");
    expect(
      await draft.evaluate((el: HTMLTextAreaElement) => [
        el.selectionStart,
        el.selectionEnd,
      ]),
    ).toEqual([1, 4]);
    await button("Find actions").click();
    await search.fill("keyboard");
    await search.press("Enter");
    await expect(
      page.getByRole("dialog", { name: "Keyboard shortcuts" }),
    ).toContainText("new line");
    await search.fill("switch");
    await search.press("Enter");
    await expect(picker).toBeVisible();
    await button("Back to draft").click();
    await draft.press("End");
    await button("Settings").click();
    const preferences = page.getByRole("dialog", {
      name: "Appearance and input",
    });
    for (const [width, height] of [
      [1024, 530],
      [1024, 900],
      [1440, 900],
    ] as const) {
      await page.setViewportSize({ width, height });
      const rail = await preferences.locator(".manage-links").boundingBox();
      const form = await preferences
        .getByRole("button", { name: "System", exact: true })
        .boundingBox();
      const back = await preferences
        .getByRole("button", { name: "Back to workbench" })
        .boundingBox();
      expect(form!.x).toBeGreaterThan(rail!.x + rail!.width);
      expect(back!.y).toBeLessThan(80);
    }
    await expect(preferences.locator('[aria-current="page"]')).toContainText(
      "Appearance",
    );
    await preferences
      .getByRole("button", { name: "Keyboard shortcuts" })
      .click();
    const shortcuts = page.getByRole("dialog", { name: "Keyboard shortcuts" });
    await expect(shortcuts).toContainText("Shift+Enter");
    await expect(shortcuts).toContainText(
      "In a conversation, also search sessions and actions.",
    );
    await expect(shortcuts).toContainText("Enter inserts a new line");
    await expect(
      shortcuts.getByRole("button", { name: "Switch service" }),
    ).toBeVisible();
    await expect(
      shortcuts.getByRole("button", { name: "Projects" }),
    ).toBeVisible();
    await shortcuts.getByRole("button", { name: "Back to workbench" }).click();
    await expect(draft).toBeFocused();
    await button("Settings").click();
    await preferences.getByRole("button", { name: "Notifications" }).click();
    await button("Close notifications").click();
    await expect(draft).toBeFocused();
    await page.keyboard.type("Z");
    await expect(draft).toHaveValue("Draft /compactZ");
    await page.keyboard.press("Backspace");
    await expect(draft).toHaveValue("Draft /compact");
    await button("Settings").click();
    const mode = preferences.locator("select").last();
    const dark = preferences.getByRole("button", { name: "Dark", exact: true });
    await expect(dark).toHaveCSS("background-color", "rgb(30, 31, 33)");
    await dark.click();
    await expect(preferences).toHaveCSS("background-color", "rgb(30, 31, 33)");
    await expect(
      preferences.getByRole("button", { name: "Light", exact: true }),
    ).toHaveCSS("background-color", "rgb(255, 255, 255)");
    await mode.selectOption("send");
    await preferences.getByRole("button", { name: "Cancel" }).click();
    await expect(draft).toBeFocused();
    await button("Settings").click();
    await expect(mode).toHaveValue("newline");
    await mode.selectOption("send");
    await button("Save preferences").click();
    await expect(draft).toBeFocused();
    await draft.dispatchEvent("compositionstart");
    await draft.press("Enter");
    await draft.dispatchEvent("compositionend");
    await draft.press("Shift+Enter");
    await draft.fill("Draft /compact");
    await button("Find actions").click();
    await search.fill("keyboard");
    await search.press("Enter");
    await expect(
      page.getByRole("dialog", { name: "Keyboard shortcuts" }),
    ).toContainText("Enter sends");
    await search.fill("settings");
    await search.press("Enter");
    await preferences
      .getByRole("button", { name: "Keyboard shortcuts" })
      .click();
    await expect(shortcuts).toContainText("Enter sends");
    await shortcuts
      .getByRole("button", { name: "Appearance and input" })
      .click();
    await expect(mode).toHaveValue("send");
    await mode.selectOption("newline");
    await button("Save preferences").click();
    await page.setViewportSize({ width: 390, height: 844 });
    const menu = button("Menu");
    await menu.click();
    await expect(page.locator(".session-drawer footer")).toBeInViewport();
    await page.keyboard.press("Escape");
    await expect(menu).toBeFocused();
    await menu.click();
    await page.mouse.click(371, 650);
    await expect(menu).toBeFocused();
    await menu.click();
    await page
      .getByRole("dialog", { name: "Menu" })
      .getByRole("button", { name: "Close menu" })
      .click();
    await expect(menu).toBeFocused();
    // Dismissing only the drawer returns to its toggle. Finishing an
    // operation from the drawer resumes work in the conversation.
    for (const exit of [
      "Close settings",
      "Cancel",
      "Escape",
      "Save preferences",
    ]) {
      await menu.click();
      await button("Settings").click();
      await expect(preferences).toBeVisible();
      if (exit === "Escape") await page.keyboard.press("Escape");
      else
        await preferences
          .getByRole("button", { name: exit, exact: true })
          .click();
      await expect(draft).toBeFocused();
      await expect(draft).toHaveValue("Draft /compact");
    }
    for (const width of [1440, 390]) {
      await draft.press("End");
      if (width === 1440) await menu.click();
      await button("Settings").click();
      await preferences.getByRole("button", { name: "Notifications" }).click();
      await expect(button("Close notifications")).toBeVisible();
      await page.setViewportSize({ width, height: 844 });
      await button("Close notifications").click();
      await expect(draft).toBeFocused();
      await page.keyboard.type("Z");
      await expect(draft).toHaveValue("Draft /compactZ");
      await page.keyboard.press("Backspace");
    }
    expect(
      await page
        .locator(".turn-effort")
        .evaluate((el) => el.scrollWidth <= el.clientWidth),
    ).toBe(true);
    const target = page.locator(".composer small");
    expect(
      await target.evaluate((el) => el.scrollHeight - el.clientHeight),
    ).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => window.history.length)).toBe(history);
    // Returning from registration remounts the desktop list while it is hidden.
    await menu.click();
    await page.getByRole("button", { name: /Add project/ }).click();
    await expect(button("Cancel")).toBeVisible();
    const directory = page.getByLabel("Relative directory");
    await directory.fill("unrelated");
    await expect(page.locator(".session-list")).toContainText("Shared notes");
    revoked = true;
    await expect(page.locator(".session-list")).not.toContainText(
      "Shared notes",
    );
    await expect(directory).toHaveValue("unrelated");
    revoked = false;
    await button("Cancel").click();
    await expect(draft).toHaveValue("Draft /compact");
    await menu.click();
    await page.keyboard.press("Escape");
    await expect(menu).toBeFocused();
    await page.setViewportSize({ width: 1440, height: 900 });
    await expect(list).toBeVisible();
    const selected = list.locator("a[aria-current]");
    await expect(selected).toBeInViewport();
    await list.evaluate((el) => (el.scrollTop = 560));
    await expect(selected).not.toBeInViewport();
    const beforeToggle = await page.evaluate(() => window.history.length);
    await button("Collapse sidebar").press("Space");
    await expect(button("Expand sidebar")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(list).toHaveJSProperty("scrollTop", 560);
    await expect(selected).not.toBeInViewport();
    await expect(draft).toHaveValue("Draft /compact");
    expect(await page.evaluate(() => window.history.length)).toBe(beforeToggle);
    await button("Collapse sidebar").click();
    await button("Switch sessions").click();
    await search.fill("Session 39");
    await search.press("Enter");
    await expect(page).toHaveURL(new RegExp(extra[39]!.id + "$"));
    await button("Expand sidebar").click();
    await expect(selected).toContainText("Session 39");
    await expect(selected).toBeInViewport();
    await page.goBack();
    await expect(draft).toHaveValue("Draft /compact");
    await page.setViewportSize({ width: 390, height: 844 });
    await draft.focus();
    await page.locator(".crumb a").click();
    await expect(page.locator(".conversation")).toHaveCount(0);
    await page.goBack();
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("Draft /compact");
    await button("Switch sessions").click();
    await search.fill("fix/cache");
    await expect(picker.getByRole("link")).toHaveAttribute(
      "href",
      "#session/" + other.id,
    );
    await search.press("Enter");
    await expect(page).toHaveURL(new RegExp(other.id + "$"));
    await expect(draft).toHaveValue("");
    await page.goBack();
    await expect(draft).toHaveValue("Draft /compact");
    await button("Switch sessions").click();
    const unread = picker.getByRole("button", { name: "Unread" });
    // Reauthorization starts a fresh unread baseline.
    shared.lastSeq++;
    const sharedLink = picker.getByRole("link", { name: /Shared notes/ });
    await unread.click();
    await sharedLink.click();
    await expect(
      page.getByRole("heading", { name: /Shared session/ }),
    ).toBeVisible();
    await expect(page.getByTestId("cursor")).toContainText("Through event 3");
    await page.goBack();
    await expect(draft).toHaveValue("Draft /compact");
    await button("Switch sessions").click();
    await unread.click();
    await expect(picker.getByRole("link", { name: /Build/ })).toBeVisible();
    await expect(sharedLink).toHaveCount(0);
    shared.lastSeq++;
    await expect(sharedLink).toBeVisible();
    await search.press("Escape");
    await button("Switch sessions").click();
    await search.fill("fix/cache");
    await expect(picker.getByRole("link")).toBeVisible();
    revoked = true;
    await expect(picker.getByRole("link")).toHaveCount(0);
    await search.fill("Atlas");
    await expect(picker.getByRole("link")).toHaveCount(0);
    await search.fill("Shared notes");
    await expect(picker.getByRole("link")).toHaveCount(0);
    expect(directoryReads).toBe(1);
    await page.goto(`http://127.0.0.1:${address.port}/`);
    await expect(button("Find shared projects")).toBeVisible();
    await page.keyboard.press("Control+k");
    await expect(page.getByLabel("Search authorized projects")).toBeFocused();
    await page.keyboard.press("Alt+n");
    await expect(page).toHaveURL(new RegExp("#project/" + garden.id + "$"));
    expect(writes).toBe(0);
  } finally {
    await server.close();
  }
});
