import { returningAgents } from "./enrollment";
import { report } from "./capabilities";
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
  let verified = false;
  const events: object[] = [],
    messages: object[] = [],
    commands: { type: string; payload: object }[] = [];
  const uploads: object[] = [];
  const attachmentId = "1".repeat(32);
  const viewer = "2".repeat(32);
  const created: object[] = [];
  const selected: object[] = [];
  const turnId: string = "first";
  let revision = 1,
    state = "",
    approvalId = "";
  let receipt: object | undefined;
  const shared = false;
  let revoked = false;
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
      if (path.endsWith("/capabilities")) {
        const offer = report(binding, session.id, revision, state || "idle");
        await new Promise((resolve) => setTimeout(resolve, 200));
        verified = true;
        return route.fulfill({ json: offer });
      }
      if (path === "projects") return list([project]);
      if (path.endsWith("/workspaces"))
        return list([{ id: project.workspaceId, execute: true }]);
      if (path.endsWith("/git/status") && approvalId === "only-deny")
        return route.fulfill({ status: 503 });
      if (path.endsWith("/git/status"))
        return route.fulfill({
          json: {
            branch: approvalId === "first-approval" ? "topic" : "main",
            head: "f".repeat(40),
            staged: [],
            changes: [],
            revision: 1,
          },
        });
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
        if (!commands.length) expect(verified).toBe(true);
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
        if (body.type === "turn.start" && commands.length > 1) {
          receipt = { ack, operation: body.type, state: "accepted" };
          return route.abort();
        }
        return route.fulfill({ json: ack, status: 202 });
      }
      return list([]);
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await returningAgents(page, identity, ["codex"]);
    await page.goto(`http://127.0.0.1:${address.port}`);
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    await expect(page.locator(".modelName")).toContainText(model);
    await draft.fill("Repair");
    await draft.press("Shift+Enter");
    await draft.pressSequentially("test");
    expect(created).toHaveLength(0);
    await expect(page.locator(".send")).toBeEnabled();
    await draft.press("Enter");
    await expect.poll(() => commands.length).toBe(1);
    expect(created).toMatchObject([
      {
        workspaceId: project.workspaceId,
        profileId: "codex",
        model,
        effort,
        title: "Repair",
      },
    ]);
    expect(commands[0]?.payload).toEqual({
      content: [{ type: "text", text: "Repair\ntest" }],
    });
    expect(uploads).toEqual([]);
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
    await expect(page.locator(".answer code")).toHaveText("passed");
    await page.locator(".trace summary").first().click();
    await expect(page.locator(".trace pre").first()).toContainText("+fixed");
    state = "waiting_approval";
    approvalId = "first-approval";
    event("approval.requested", {
      revision: ++revision,
      approvalId,
      options: ["allow", "deny"],
    });
    await expect(page.locator(".decision")).toContainText("topic · ffffffffff");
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
    await expect(page.locator(".decision")).toContainText("Run tests");
    await expect(page.locator(".decision")).toContainText(
      "Unable to verify branch and HEAD",
    );
    await expect(page.locator(".decision")).not.toContainText("topic ·");
    await expect(button("Allow once")).toHaveCount(0);
    await button("Deny").click();
    await expect
      .poll(() => commands.at(-1))
      .toMatchObject({
        type: "approval.respond",
        payload: { approvalId: "only-deny", decision: "deny" },
      });
    {
      await button("Stop run").click();
      await button("Confirm stop").click();
    }
    await expect.poll(() => commands.at(-1)?.type).toBe("turn.interrupt");
    await expect(draft).toHaveValue("Next question");
    revoked = true;
    await expect(draft).toHaveCount(0);
  } finally {
    await server.close();
  }
});
