import { expect, test } from "@playwright/test";
import { preview } from "vite";

test("authorized native drafts, selections and reading position survive reload without repeating sends", async ({
  page,
}) => {
  const previewServer = await preview({
    preview: { host: "127.0.0.1", port: 0 },
  });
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
    bindingId: "binding",
    profileId: "codex",
    profileRevision: 1,
    provider: "codex",
    host: "worker",
    root: "projects/atlas",
    model: "example",
    effort: "low",
  };
  const sessions = ["f", "1"].map((letter) => ({
    ...binding,
    id: letter.repeat(32),
    workspaceId: project.workspaceId,
    title: "Note " + letter,
    lastSeq: 0,
  }));
  const items = Array.from({ length: 30 }, (_, i) => ({
    kind: "message",
    itemId: "item-" + i,
    role: "assistant",
    turnId: "turn-" + i,
    text: "Response ".repeat(15) + i,
  }));
  let writes = 0,
    revoked = false;
  let release: (() => void) | undefined;
  let receipt: { operation: string; ack: { requestId: string } } | undefined;
  let requestId = "";
  let revision = 0;
  function accepted() {
    return {
      version: 1,
      kind: "ack",
      status: "accepted",
      requestId,
      turnId: "late-" + writes,
      revision,
    };
  }
  const events: object[] = [];
  const attribution = {
    actor: { actorId: "1".repeat(32), clientKind: "web" },
    execution: binding,
  };
  function resolveTurn(refused: boolean) {
    for (const type of refused
      ? ["turn.accepted", "turn.failed"]
      : ["turn.accepted", "turn.started", "turn.completed"]) {
      events.push({
        kind: "event",
        version: 1,
        sessionId: sessions[0]!.id,
        timestamp: "2026-12-18T12:00:01Z",
        seq: ++sessions[0]!.lastSeq,
        turnId: accepted().turnId,
        requestId,
        type,
        attribution,
        payload: {
          revision: events.length + 2,
          ...(type === "turn.failed" && { notDispatched: true }),
        },
      });
    }
  }
  try {
    const address = previewServer.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.context().route("**/api/v1/**", async (route) => {
      const path = route.request().url().split("api/v1/")[1]!;
      const sid = path.split("/")[1];
      const timeline = sid === sessions[0]!.id ? events : [];
      const scope = {
        serverId: identity.serverId,
        sessionId: sid,
        epoch: "initial",
        throughSeq: timeline.length,
      };
      if (path === "auth/browser") return route.fulfill({ json: identity });
      if (revoked && path.startsWith("sessions/"))
        return route.fulfill({ status: 403 });
      if (path.endsWith("/snapshot"))
        return route.fulfill({
          json: {
            ...scope,
            binding,
            revision: 1 + timeline.length,
            activeTurn: null,
            recentItems: items,
            openItems: [],
          },
        });
      if (path.includes("/events?")) {
        const after = Number(
          new URL(route.request().url()).searchParams.get("afterSeq"),
        );
        return route.fulfill({
          json: {
            ...scope,
            highSeq: timeline.length,
            items: timeline.slice(after),
          },
        });
      }
      if (path.endsWith("/commands")) {
        writes++;
        const command = route.request().postDataJSON();
        requestId = command.id;
        revision = command.expectedRevision + 1;
        if (writes === 4 || writes === 5)
          await new Promise<void>((resolve) => {
            release = resolve;
          });
        if (writes === 5) return route.fulfill({ json: accepted() });
        if (writes <= 2 || writes === 4)
          return route.fulfill({
            status: writes === 1 ? 403 : 409,
            json: {
              version: 1,
              kind: "error",
              requestId: route.request().postDataJSON().id,
              code: writes === 1 ? "FORBIDDEN" : "CONFLICT",
              message: "Denied",
              retryable: false,
            },
          });
        return route.abort();
      }
      if (path.includes("/commands/")) {
        expect(path).toBe(
          "sessions/" + sessions[0]!.id + "/commands/" + requestId,
        );
        return receipt
          ? route.fulfill({ json: receipt })
          : route.fulfill({ status: 404 });
      }
      return route.fulfill({
        json: {
          items:
            path === "sessions"
              ? sessions
              : path === "projects"
                ? [project]
                : [],
          nextCursor: null,
        },
      });
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(
      `http://127.0.0.1:${address.port}/#session/${sessions[0]!.id}`,
    );
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    const log = page.getByRole("region", { name: "Activity", exact: true });
    const selection = () =>
      draft.evaluate((el: HTMLTextAreaElement) => [
        el.selectionStart,
        el.selectionEnd,
        el.selectionDirection,
      ]);
    await draft.fill("Next\n中文 question");
    await draft.evaluate((el: HTMLTextAreaElement) =>
      el.setSelectionRange(1, 7, "backward"),
    );
    await log.evaluate((el) => {
      el.scrollTop = 477;
    });
    await log.focus();
    await page.reload();
    await expect(draft).toHaveValue("Next\n中文 question");
    await expect(log).toBeFocused();
    await expect.poll(selection).toEqual([1, 7, "backward"]);
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(477);
    const popup = page.waitForEvent("popup");
    await page.evaluate(() => {
      window.open(location.href);
    });
    const tab = await popup;
    await expect(
      tab.getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveValue("");
    await tab.close();
    await expect(draft).toHaveValue("Next\n中文 question");
    await page
      .getByRole("link", { name: /Note 1/ })
      .first()
      .click();
    await expect(draft).toHaveValue("");
    await draft.fill("Other session");
    await page.goBack();
    await expect(draft).toHaveValue("Next\n中文 question");
    await expect.poll(selection).toEqual([1, 7, "backward"]);
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(477);
    await page.context().setOffline(true);
    await draft.fill("Edited offline");
    await page.context().setOffline(false);
    await page.reload();
    await expect(draft).toHaveValue("Edited offline");
    await expect(draft).toBeFocused();
    sessions[0]!.lastSeq++;
    events.push({
      kind: "event",
      version: 1,
      sessionId: sessions[0]!.id,
      timestamp: "2026-12-18T12:00:00Z",
      seq: 1,
      turnId: "turn-0",
      requestId: "r",
      type: "tool.delta",
      itemId: "result",
      attribution,
      payload: { text: "New activity" },
    });
    const latest = page.getByRole("button", { name: /Latest activity/ });
    await expect(latest).toBeVisible();
    await expect(log).toContainText("New activity");
    await expect(draft).toBeFocused();
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(477);
    await page
      .getByRole("link", { name: /Note 1/ })
      .first()
      .click();
    await expect(draft).toHaveValue("Other session");
    await expect(
      page.locator(".session-list").getByRole("link", { name: /Note f/ }),
    ).toContainText("Unread");
    await page.goBack();
    await expect(draft).toHaveValue("Edited offline");
    await expect(latest).toBeVisible();
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(477);
    await draft.evaluate((el: HTMLTextAreaElement) =>
      el.setSelectionRange(2, 6, "backward"),
    );
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole("link", { name: "Files", exact: true }).click();
    await expect(log).toBeHidden();
    await page.reload();
    await expect(page.locator(".review-pane")).toBeVisible();
    await page.reload();
    await expect(page.locator(".review-pane")).toBeVisible();
    const hiddenDraft = page.locator(".composer textarea");
    await hiddenDraft.evaluate((el: HTMLTextAreaElement) => {
      el.addEventListener(
        "focus",
        () => {
          el.dataset.firstFocus = JSON.stringify([
            el.selectionStart,
            el.selectionEnd,
            el.selectionDirection,
          ]);
        },
        { once: true },
      );
    });
    await page.goBack();
    await expect(log).toBeVisible();
    await expect(hiddenDraft).toHaveAttribute(
      "data-first-focus",
      JSON.stringify([2, 6, "backward"]),
    );
    await expect.poll(selection).toEqual([2, 6, "backward"]);
    await page.setViewportSize({ width: 1440, height: 900 });
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(477);
    await latest.click();
    await expect(latest).toHaveCount(0);
    await expect(log.getByText("New activity")).toBeInViewport();
    expect(writes).toBe(0);
    const send = page.getByRole("button", { name: "Send", exact: true });
    await send.click();
    await expect(page.getByText(/Request refused/)).toBeVisible();
    await expect(draft).toHaveValue("Edited offline");
    await expect(log).toContainText("New activity");
    await send.click();
    await expect(page.getByText(/Request expired/)).toBeVisible();
    await expect(draft).toHaveValue("Edited offline");
    await send.click();
    await expect(page.getByText(/Result unconfirmed/)).toBeVisible();
    await page.reload();
    await expect(draft).toHaveValue("");
    await expect(
      page.getByRole("button", { name: "Send", exact: true }),
    ).toBeDisabled();
    await page.getByText("Message awaiting confirmation").click();
    await expect(page.getByText("Edited offline")).toBeVisible();
    expect(writes).toBe(3);
    await draft.fill("private text");
    await expect(send).toBeDisabled();
    revoked = true;
    await expect(draft).toHaveCount(0);
    await expect
      .poll(() => page.evaluate(() => JSON.stringify(sessionStorage)))
      .not.toContain("private text");
    revoked = false;
    await page.goto(
      `http://127.0.0.1:${address.port}/#session/${sessions[0]!.id}`,
    );
    await page.reload();
    await expect(draft).toHaveValue("");
    await expect(page.getByText("Message awaiting confirmation")).toHaveCount(
      0,
    );
    expect(writes).toBe(3);
    const away = async () => {
      await expect.poll(() => !!release).toBe(true);
      await page
        .getByRole("link", { name: /Note 1/ })
        .first()
        .click();
      await expect(page).toHaveURL(new RegExp(sessions[1]!.id + "$"));
      await expect(page.locator(".session-list a[aria-current]")).toContainText(
        "Note 1",
      );
      await expect(draft).toHaveValue("Other session");
    };
    const waiting = page.getByText("Message awaiting confirmation");
    await draft.fill("Refused while switching");
    await send.click();
    await away();
    await page.goBack();
    await expect(waiting).toBeVisible();
    await draft.fill("Next edit");
    release!();
    release = undefined;
    await page.getByText("Unsent message").click();
    await expect(page.getByText("Refused while switching")).toBeVisible();
    await expect(draft).toHaveValue("Next edit");
    await expect(waiting).toHaveCount(0);
    await page.getByRole("button", { name: "Discard unsent copy" }).click();
    await send.click();
    await away();
    release!();
    await page.goBack();
    await expect(draft).toHaveValue("");
    await draft.fill("Another message");
    await expect(send).toBeDisabled();
    resolveTurn(false);
    await expect(send).toBeEnabled();
    await expect(waiting).toHaveCount(0);
    await send.click();
    await expect(waiting).toBeVisible();
    await draft.fill("Newer text");
    receipt = {
      operation: "turn.start",
      ack: { ...accepted(), requestId: "other" },
    };
    await page.reload();
    await expect(draft).toHaveValue("Newer text");
    await expect(waiting).toBeVisible();
    await expect(send).toBeDisabled();
    resolveTurn(true);
    receipt = { operation: "turn.start", ack: accepted() };
    await page.reload();
    await expect(draft).toHaveValue("Newer text");
    await expect(send).toBeEnabled();
    await expect(waiting).toHaveCount(0);
    await page.getByText("Unsent message").click();
    await expect(
      page.getByText("Another message", { exact: true }),
    ).toBeVisible();
    await expect(draft).toHaveValue("Newer text");
    expect(writes).toBe(6);
  } finally {
    await previewServer.close();
  }
});
