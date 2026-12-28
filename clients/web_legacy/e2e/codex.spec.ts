import { expect, test } from "@playwright/test";
import { preview } from "vite";

test.use({ hasTouch: true });

test("Codex creation, streamed results, decisions and interruption stay bound to the displayed target", async ({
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
  const model = "example-model",
    effort = "low";
  const binding = {
    provider: "codex",
    bindingId: "binding",
    profileId: "codex",
    profileRevision: 1,
    host: "worker",
    root: "projects/atlas",
    model,
    effort,
  };
  const session = {
    ...binding,
    id: "f".repeat(32),
    workspaceId: project.workspaceId,
    title: "Garden",
    lastSeq: 0,
  };
  const scope = {
    serverId: identity.serverId,
    sessionId: session.id,
    epoch: "initial",
  };
  const attribution = {
    actor: { actorId: "1".repeat(32), clientKind: "web" },
    execution: binding,
  };
  const events: object[] = [],
    messages: object[] = [],
    commands: { type: string; payload: object }[] = [];
  const uploads: object[] = [];
  const attachmentId = "1".repeat(32);
  const viewer = "2".repeat(32);
  const created: object[] = [];
  const selected: object[] = [];
  let turnId = "first",
    revision = 1,
    state = "",
    approvalId = "";
  let receipt: object | undefined;
  let shared = false,
    revoked = false;
  function event(
    type: string,
    payload: object = { revision },
    itemId?: string,
  ) {
    events.push({
      version: 1,
      kind: "event",
      sessionId: session.id,
      timestamp: "2026-12-18T12:00:00Z",
      seq: events.length + 1,
      turnId,
      requestId: "r",
      type,
      itemId,
      attribution,
      payload,
    });
  }
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", async (route) => {
      const req = route.request(),
        path = req.url().split("api/v1/")[1]!;
      const body = req.postDataJSON();
      const list = (items: object[]) =>
        route.fulfill({ json: { items, nextCursor: null } });
      if (path === "auth/browser") return route.fulfill({ json: identity });
      if (path === "projects") return list([project]);
      if (path.endsWith("/workspaces"))
        return list([{ id: project.workspaceId, execute: true }]);
      if (path.endsWith("/native")) {
        if (req.method() === "PUT") selected.push(body);
        return route.fulfill({
          json: {
            ...binding,
            workspaceId: project.workspaceId,
            git: true,
            canManage: false,
            version: "1",
            status: "ready",
            models: [
              {
                id: model,
                efforts: [effort],
                inputs: ["text"],
                defaultEffort: effort,
              },
            ],
            profiles: [],
          },
        });
      }
      if (path === "sessions") {
        if (req.method() === "GET")
          return list(created.length ? [{ ...session, shared }] : []);
        created.push(body);
        session.title = body.title;
        return route.fulfill({ json: session, status: 201 });
      }
      if (path.endsWith("/members"))
        return route.fulfill({
          json: {
            aclRevision: 3,
            items: [{ userId: viewer, scope: "view", approve: false }],
          },
        });
      if (path.endsWith("/attachments")) {
        uploads.push(body);
        return route.fulfill({
          json: {
            ...body,
            state: "ready",
            sessionId: session.id,
            attachmentId,
          },
        });
      }
      if (revoked) return route.fulfill({ status: 403 });
      if (path.endsWith("/snapshot"))
        return route.fulfill({
          json: {
            ...scope,
            throughSeq: events.length,
            revision,
            state: "active",
            shared,
            binding: shared
              ? {
                  bindingId: binding.bindingId,
                  profileId: binding.profileId,
                  profileRevision: 1,
                }
              : binding,
            activeTurn: state ? { turnId, state, attribution } : null,
            recentItems: messages,
            openItems: [],
            approvals: approvalId
              ? [
                  {
                    approvalId,
                    turnId,
                    canRespond: true,
                    options:
                      approvalId === "only-deny" ? ["deny"] : ["allow", "deny"],
                    detail: "Run tests\nmake test",
                  },
                ]
              : [],
          },
        });
      if (path.includes("/events?")) {
        const params = new URL(req.url()).searchParams;
        const after = Number(params.get("afterSeq"));
        const items = events.slice(after, after + Number(params.get("limit")));
        return route.fulfill({
          json: {
            ...scope,
            throughSeq: after + items.length,
            highSeq: events.length,
            items,
          },
        });
      }
      if (path.includes("/commands/") && receipt)
        return route.fulfill({ json: receipt });
      if (path.endsWith("/commands")) {
        commands.push(body);
        if (body.expectedRevision !== revision)
          return route.fulfill({ status: 409 });
        revision++;
        if (body.type === "turn.start") {
          state = "running";
          event("turn.accepted");
          event("turn.started");
          const itemId = "request-" + turnId;
          const text = body.payload.content[0].text;
          event("message.started", { role: "user" }, itemId);
          event("message.delta", { text }, itemId);
          event("message.completed", {}, itemId);
          messages.push({
            kind: "message",
            role: "user",
            turnId,
            itemId,
            text,
            attribution,
          });
        }
        if (body.type === "approval.respond") {
          event("approval.resolved", { revision, approvalId });
          approvalId = "";
          state = "running";
        }
        if (body.type === "turn.interrupt") {
          state = "cancelling";
          event("turn.cancelling");
        }
        const ack = {
          kind: "ack",
          version: 1,
          requestId: body.id,
          status: "accepted",
          turnId,
          revision,
        };
        if (body.type === "turn.start" && turnId === "second") {
          receipt = { ack, operation: body.type, state: "accepted" };
          return route.abort();
        }
        return route.fulfill({ json: ack, status: 202 });
      }
      return list([]);
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`http://127.0.0.1:${address.port}`);
    await page.getByRole("link", { name: /Garden/ }).click();
    await button("Create private session").click({ timeout: 3000 });
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    await expect(draft).toBeFocused();
    expect(selected).toEqual([
      expect.objectContaining({ action: "select", model, effort }),
    ]);
    expect(created).toEqual([
      {
        workspaceId: project.workspaceId,
        profileId: "codex",
        profileRevision: 1,
        model,
        effort,
        title: expect.stringMatching(
          /^Garden · \d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC$/,
        ),
      },
    ]);
    expect(commands).toHaveLength(0);
    await expect(page.getByText(/projects\/atlas/).first()).toBeVisible();
    await draft.fill("Repair\ntest");
    await draft.press("Enter");
    expect(commands).toHaveLength(0);
    const local = {
      name: "sample.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("local marker"),
    };
    await page
      .locator(".composer input[type=file]")
      .setInputFiles(local, { timeout: 3000 });
    await expect(page.locator(".composer")).toContainText(viewer);
    expect(uploads).toHaveLength(0);
    await button("Upload and send").click();
    await expect(button("Interrupt")).toBeEnabled();
    await page.getByText("Received by Codex · 1").click();
    await expect(page.locator(".user-message")).toContainText(
      "Device · sample.txt",
    );
    expect(uploads).toEqual([
      expect.objectContaining({
        aclRevision: 3,
        data: local.buffer.toString("base64"),
      }),
    ]);
    expect(commands[0]?.payload).toEqual({
      content: [
        { type: "text", text: "Repair\ntest\n" },
        { type: "file", attachmentId },
      ],
    });
    await draft.fill("Next question");
    event("message.started", { role: "assistant" }, "reply");
    event("message.delta", { text: "Testing…" }, "reply");
    event(
      "tool.delta",
      { text: "Diff\ndiff --git a/test b/test\n-old\n+fixed" },
      "first-tool",
    );
    event(
      "tool.delta",
      { text: "Command completed · exit 0\nsubtotal passed" },
      "first-tool",
    );
    event("message.delta", { text: "**Tests** " }, "reply");
    event("message.delta", { text: "`passed`." }, "reply");
    event("message.completed", {}, "reply");
    messages.push({
      kind: "message",
      itemId: "reply",
      role: "assistant",
      turnId,
      attribution,
      text: "Testing…**Tests** `passed`.",
    });
    const order = /Testing….*\+fixed.*exit 0.*subtotal passed.*Tests passed\./s;
    const output = page.locator(".tool-output");
    await expect(output).toHaveCount(1);
    await expect(output).toContainText("Diff");
    await expect(draft).toBeFocused();
    await output.locator("summary").press("Enter");
    await expect(page.getByTestId("messages")).toHaveText(order);
    await draft.focus();
    await expect(page.locator(".answer code")).toHaveText("passed");
    state = "waiting_approval";
    approvalId = "first-approval";
    event("approval.requested", {
      revision: ++revision,
      approvalId,
      options: ["allow", "deny"],
    });
    await expect(page.getByText(/\+fixed/).first()).toBeVisible();
    await expect(draft).toBeFocused();
    await expect(button("Send")).toHaveCount(0);
    await expect(page.getByText(/Run tests/)).toBeVisible();
    await expect(page.getByText(/Requested by lin · web/)).toBeVisible();
    await button("Later").click();
    expect(commands).toHaveLength(1);
    await button("Review request").click();
    await button("Allow once").click();
    await expect(button("Allow once")).toHaveCount(0);
    expect(commands.at(-1)).toMatchObject({
      type: "approval.respond",
      payload: { approvalId: "first-approval", decision: "allow" },
    });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ colorScheme: "dark" });
    state = "waiting_approval";
    approvalId = "only-deny";
    event("approval.requested", {
      revision: ++revision,
      approvalId,
      options: ["deny"],
    });
    await expect(button("Deny")).toBeEnabled();
    await expect(button("Allow once")).toHaveCount(0);
    await expect(draft).toBeInViewport({ ratio: 1 });
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBe(390);
    await button("Deny").click();
    await expect(button("Deny")).toHaveCount(0);
    expect(commands.at(-1)).toMatchObject({
      type: "approval.respond",
      payload: { approvalId: "only-deny", decision: "deny" },
    });
    event("tool.started", { name: "Command" }, "one");
    const line = "cache/项目/".repeat(35) + "output.log";
    const initialOutput =
      "worker\n$ test one\n" + line + "\n" + "progress\n".repeat(70);
    event("tool.delta", { text: initialOutput }, "one");
    event("agent.spawned", { agentId: "reader" });
    event("tool.started", { name: "File change" }, "two");
    event("tool.delta", { text: "File edits" }, "two");
    await expect(output).toHaveCount(3);
    await expect(output.nth(1)).toContainText("Running");
    await expect(output.nth(1)).toContainText("$ test one");
    await expect(page.locator(".agent-result")).toContainText(
      "reader · Running",
    );
    await output.nth(1).locator("summary").click();
    const toolText = output.nth(1).locator("pre");
    await expect(toolText).toContainText("progress");
    const activity = page.locator(".thread-log");
    const top = () => toolText.evaluate((el) => el.getBoundingClientRect().top);
    const startTop = await top();
    await draft.focus();
    await draft.press("ArrowLeft");
    event("tool.delta", { text: "partial" }, "one");
    await expect(toolText).toContainText("partial");
    await expect.poll(top).toBe(startTop);
    await activity.evaluate((el) => (el.scrollTop += 500));
    const reading = await top();
    expect(reading).toBeLessThan(startTop);
    event("tool.completed", {}, "two");
    event("agent.completed", { agentId: "reader", state: "interrupted" });
    event("tool.delta", { text: " line\n\u001b[31m<img>" }, "one");
    event("tool.completed", { exitCode: 0 }, "one");
    await expect(output.nth(1).locator("pre")).toHaveText(
      initialOutput + "partial line\n\\u001b[31m<img>",
    );
    await expect.poll(top).toBe(reading);
    await expect(output.nth(1)).toContainText("Exit code 0");
    await expect(output.nth(2)).toContainText("Completed");
    await expect(output.nth(2)).not.toContainText("Exit code");
    await expect(page.locator(".agent-result")).toHaveCount(1);
    await expect(page.locator(".agent-result")).toContainText(
      "reader · Interrupted",
    );
    await expect(draft).toBeFocused();
    expect(
      await draft.evaluate((el: HTMLTextAreaElement) => el.selectionStart),
    ).toBe("Next question".length - 1);
    expect(
      await toolText.evaluate((el) => el.scrollWidth > el.clientWidth),
    ).toBe(true);
    await output
      .nth(1)
      .getByRole("button", { name: "More · Select to copy" })
      .tap({ timeout: 3500 });
    const more = page.getByRole("dialog", { name: "Read-only tool output" });
    const source = more.getByRole("textbox");
    await expect(source).not.toBeEditable();
    await expect(source).toBeInViewport({ ratio: 1 });
    expect(
      await source.evaluate(
        (el: HTMLTextAreaElement) => el.scrollWidth <= el.clientWidth,
      ),
    ).toBe(true);
    await source.evaluate((el: HTMLTextAreaElement) => {
      const start = el.value.indexOf("cache/");
      el.setSelectionRange(start, el.value.indexOf("\n", start));
    });
    await page
      .context()
      .grantPermissions(["clipboard-read", "clipboard-write"]);
    await source.press("Control+c");
    await expect
      .poll(() => page.evaluate(() => navigator.clipboard.readText()))
      .toBe(line);
    await more.getByRole("button", { name: "Close" }).tap();
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("Next question");
    expect(
      await draft.evaluate((el: HTMLTextAreaElement) => el.selectionStart),
    ).toBe("Next question".length - 1);
    await output.nth(1).locator("summary").press("Enter");
    await expect(output.nth(1).locator("pre")).not.toBeVisible();
    await button("Interrupt").click();
    await button("Cancel").click();
    expect(commands).toHaveLength(3);
    await expect(draft).toHaveValue("Next question");
    await button("Interrupt").click();
    await button("Confirm interrupt").click();
    await expect(
      page
        .getByRole("region", { name: "Activity" })
        .getByText(/Waiting for Codex to stop/),
    ).toBeVisible();
    expect(commands.at(-1)).toMatchObject({
      type: "turn.interrupt",
      payload: { turnId: "first" },
    });
    state = "";
    event("turn.interrupted", { revision: ++revision });
    await expect(page.getByText(/Turn interrupted/)).toBeVisible();
    await page.reload();
    await expect(page.getByText(/\+fixed/).first()).toBeVisible();
    await expect(page.getByTestId("messages")).toHaveText(order);
    turnId = "second";
    await draft.fill("Next question");
    await button("Send").click();
    await expect(button("Interrupt")).toBeEnabled();
    await expect(draft).toHaveValue("");
    const answer = "Subtotal passed. ".repeat(18) + "End of follow-up.";
    event("message.started", { role: "assistant" }, "follow");
    for (const text of answer) event("message.delta", { text }, "follow");
    event("message.completed", {}, "follow");
    messages.push({
      kind: "message",
      itemId: "follow",
      role: "assistant",
      turnId,
      attribution,
      text: answer,
    });
    await expect(page.getByTestId("messages")).toContainText(answer);
    await page.reload();
    await expect(page.getByTestId("messages")).toHaveText(order);
    await expect(output).toHaveCount(3);
    await expect(page.locator('[data-item="follow"]')).toHaveCount(1);
    const finalAnswer = page.getByText(/End of follow-up/);
    await expect(finalAnswer).toBeInViewport({ ratio: 1 });
    for (let i = 0; i < 3; i++) {
      await page.setViewportSize({ width: 1440, height: 900 });
      await expect(finalAnswer).toBeInViewport({ ratio: 1 });
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(finalAnswer).toBeInViewport({ ratio: 1 });
    }
    await button("Interrupt").click();
    state = "";
    event("turn.completed", {
      revision: ++revision,
      usage: {
        bindingId: binding.bindingId,
        items: [
          {
            kind: "metric",
            scope: "turn",
            turnId,
            key: "usage.output",
            source: "native",
            unit: "tokens",
            value: 0,
          },
        ],
      },
    });
    turnId = "third";
    state = "running";
    event("turn.accepted", { revision: ++revision });
    event("turn.started");
    await expect(button("Confirm interrupt")).toHaveCount(0);
    await expect(button("Interrupt")).toBeEnabled();
    const receipts = page.locator("details.turn-result");
    await expect(receipts.locator("summary")).toHaveText(
      "Decision and reply receipts · 2",
    );
    await expect(receipts.locator("div").first()).not.toBeVisible();
    await receipts.locator("summary").click();
    await expect(receipts.locator("div")).toHaveCount(2);
    await expect(receipts.locator("div").first()).toBeVisible();
    await page
      .locator(".turn-result summary")
      .filter({ hasText: "Usage" })
      .click();
    await expect(page.locator(".turn-result details")).toContainText(
      "Output · Turn · Native · 0 tokens",
    );
    shared = true;
    await expect(draft).toBeDisabled();
    await expect(page.locator(".turn-result")).toHaveCount(0);
    await expect(button("Interrupt")).toBeDisabled();
    await expect(page.getByText(/projects\/atlas/)).toHaveCount(0);
    revoked = true;
    await expect(draft).toHaveCount(0);
    await expect(page.getByText(/Next question|\+fixed/)).toHaveCount(0);
    expect(commands).toHaveLength(5);
    expect(created).toHaveLength(1);
  } finally {
    await server.close();
  }
});
