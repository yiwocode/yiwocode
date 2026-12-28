import { expect, test } from "@playwright/test";
import { preview } from "vite";

test("native history, partial replies and live readings survive paging and a replay gap", async ({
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
  const project = {
    id: "d".repeat(32),
    name: "Garden",
    workspaceId: "e".repeat(32),
  };
  const binding = {
    bindingId: "binding",
    profileId: "rpi",
    provider: "rpi",
    profileRevision: 1,
    host: "worker",
    root: "garden",
    model: "sample/reader",
    effort: "off",
  };
  const session = {
    ...binding,
    id: "f".repeat(32),
    title: "Inspect",
    workspaceId: project.workspaceId,
  };
  const scope = {
    serverId: identity.serverId,
    sessionId: session.id,
    epoch: "initial",
  };
  const attribution = {
    actor: { actorId: "1".repeat(32), clientKind: "cli" },
    execution: { ...binding },
  };
  const events: object[] = [];
  let turnId = "old";
  function event(type: string, payload: object = { revision: 1 }) {
    events.push({
      kind: "event",
      version: 1,
      timestamp: "2026-12-18T12:00:00Z",
      sessionId: session.id,
      turnId,
      requestId: "request",
      seq: events.length + 1,
      type,
      attribution,
      itemId: turnId,
      payload,
    });
  }
  function start() {
    event("turn.accepted");
    event("turn.started");
    event("message.started", { role: "assistant" });
  }
  start();
  event("message.delta", {
    text: "Older page\n" + "Earlier line\n".repeat(60),
  });
  for (let i = 0; i < 80; ++i) event("message.delta", { text: "more " });
  event("message.completed");
  event("turn.completed");
  turnId = "current";
  start();
  const code = 'const value = "<img src=/never>";\n';
  const header = "## Result\r\n```ts\r\n" + code.trimEnd() + "\r";
  event("message.delta", { text: header });
  const partial = "line\n".repeat(80) + "blue";
  let body = header,
    done = false,
    gap = false,
    writes = 0;
  const readings: object[] = [
    {
      kind: "metric",
      key: "usage.input",
      scope: "turn",
      turnId: "old",
      unit: "tokens",
      value: 9,
      source: "native",
    },
    {
      kind: "metric",
      key: "usage.total",
      scope: "binding",
      unit: "tokens",
      value: 20,
      source: "native",
    },
    {
      kind: "metric",
      key: "context.used",
      scope: "binding",
      unit: "tokens",
      value: 3,
      source: "estimated",
    },
    {
      kind: "metric",
      key: "usage.output",
      scope: "turn",
      turnId,
      unit: "tokens",
      value: 0,
      source: "native",
    },
    {
      kind: "widget",
      key: "ext.sample.status",
      text: "<img src=/never> Activity",
    },
  ];
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing preview");
    await page.route("**/api/v1/**", (route) => {
      const req = route.request();
      if (req.method() !== "GET") writes++;
      const url = new URL(req.url());
      const path = url.pathname.slice("/api/v1/".length);
      const reply = (json: object) => route.fulfill({ json });
      const throughSeq = events.length;
      if (path === "auth/browser") return reply(identity);
      if (path.endsWith("/snapshot")) {
        const items = [
          {
            kind: "message",
            itemId: turnId,
            turnId,
            role: "assistant",
            attribution,
            text: body,
          },
        ];
        return reply({
          ...scope,
          throughSeq,
          binding,
          revision: 1,
          activeTurn: done ? null : { turnId, state: "running", attribution },
          recentItems: done ? items : [],
          openItems: done ? [] : items,
          display: {
            kind: "display",
            type: "display.updated",
            version: 1,
            sessionId: session.id,
            bindingId: "binding",
            serial: throughSeq,
            throughSeq,
            items: readings,
          },
        });
      }
      if (path.endsWith("/events")) {
        if (gap) {
          gap = false;
          return route.fulfill({ status: 410 });
        }
        const after = Number(url.searchParams.get("afterSeq"));
        const items = events.slice(
          after,
          after + Number(url.searchParams.get("limit")),
        );
        return reply({
          ...scope,
          highSeq: throughSeq,
          throughSeq: after + items.length,
          items,
        });
      }
      return reply({
        items:
          path === "projects"
            ? [project]
            : path === "sessions"
              ? [{ ...session, lastSeq: throughSeq }]
              : [],
        nextCursor: null,
      });
    });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`http://127.0.0.1:${address.port}/#session/${session.id}`);
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    await draft.fill("Next 中文");
    await draft.press("ArrowLeft");
    const log = page.locator(".thread-log");
    const answer = page.locator('[data-item="current"]');
    const panel = page.locator(".display-panel");
    await expect(panel.locator("summary")).toContainText("Previous turn");
    await expect(
      panel.locator("li").filter({ hasText: "Output" }),
    ).toContainText("Current turn");
    await expect(
      panel.locator("li").filter({ hasText: "Total" }),
    ).toContainText("Binding total");
    await expect(answer).toContainText("Result");
    await expect(answer.locator("pre strong")).toHaveText("const");
    await expect(answer.getByRole("button", { name: "Copy code" })).toHaveCount(
      0,
    );
    const closing = "\n```\r\nAfter code\r\n";
    event("message.delta", { text: closing });
    for (const text of partial) event("message.delta", { text });
    body += closing + partial;
    await expect(
      answer.getByRole("button", { name: "Copy code" }),
    ).toBeEnabled();
    const tail = " sky";
    event("turn.cancelling");
    event("message.delta", { text: tail });
    event("message.completed");
    event("turn.interrupted");
    body += tail;
    done = true;
    await expect(log).toContainText("Turn interrupted");
    await expect(answer).toHaveCount(1);
    await expect(answer).toContainText("blue sky");
    await expect(answer.getByText("Source", { exact: true })).toHaveCount(1);
    await expect(answer).toContainText(binding.model);
    await expect(answer.getByRole("heading", { name: "Result" })).toBeVisible();
    await expect(answer.locator("pre strong")).toHaveText("const");
    await expect(draft).toBeFocused();
    await page
      .context()
      .grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.getByRole("button", { name: "Copy code" }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      code,
    );
    await panel.locator("summary").click();
    await expect(panel).toContainText("Estimated · 3 tokens");
    await expect(panel).toContainText("Native · 0 tokens");
    await expect(panel).toContainText("<img src=/never>");
    await expect(page.locator('img[src="/never"]')).toHaveCount(0);
    await panel.locator("summary").click();
    await page.getByRole("button", { name: "Load older activity" }).click();
    await expect(log).toContainText("Older page");
    await log.evaluate((el) => (el.scrollTop = 200));
    await draft.focus();
    await expect(draft).toHaveValue("Next 中文");
    await expect
      .poll(() =>
        draft.evaluate((el: HTMLTextAreaElement) => el.selectionStart),
      )
      .toBe(6);
    readings.length = 0;
    gap = true;
    await expect(panel).toContainText("Unknown");
    await expect(log).toContainText("Older page");
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(200);
    await page.reload();
    await expect(log).toContainText("Turn interrupted");
    await expect(answer).toHaveCount(1);
    await expect(answer).toContainText("blue sky");
    await expect(log).toContainText("Older page");
    await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(200);
    await expect(draft).toHaveValue("Next 中文");
    binding.bindingId = "changed";
    await expect(draft).toHaveValue("");
    await expect(panel).toHaveCount(0);
    await expect(answer).not.toContainText(binding.model);
    expect(writes).toBe(0);
  } finally {
    await server.close();
  }
});
