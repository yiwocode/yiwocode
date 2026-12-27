import { report } from "./capabilities";
import { expect, test } from "@playwright/test";
import { preview } from "vite";

test("context stays with its draft through cancellation, stale versions, lost upload and refusal", async ({
  page,
}) => {
  const web = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const sid = "d".repeat(32);
  const user = {
    state: "authenticated",
    serverId: "a".repeat(32),
    deviceId: "b".repeat(32),
    csrfToken: "c".repeat(64),
    username: "lin",
  };
  const project = {
    workspaceId: "e".repeat(32),
    id: "f".repeat(32),
    name: "Garden",
  };
  const binding = {
    provider: "codex",
    profileId: "codex-2",
    profileRevision: 4,
    bindingId: "current",
    host: "worker",
    root: "work/tree",
    model: "test-model",
    effort: "low",
  };
  const scope = { sessionId: sid, serverId: user.serverId, epoch: "current" };
  const session = {
    id: sid,
    workspaceId: project.workspaceId,
    title: "Existing session",
    ...binding,
    lastSeq: 0,
  };
  const name = "cache.txt";
  const local = {
    name,
    mimeType: "text/plain",
    buffer: Buffer.from("device marker"),
  };
  const viewer = "2".repeat(32);
  const writes: object[] = [];
  const events: object[] = [];
  let activeTurn: object | null = null;
  let fail: (() => void) | undefined;
  let cancel: (() => void) | undefined;
  let revision = 1;
  let commandResult: "refuse" | "accept" | "lost" | "mismatched" = "refuse";
  let receipt: { operation: string; ack: { requestId: string } } | undefined;
  let received = false;
  const uploads: { key: string; data: string; attachmentId: string }[] = [];
  const deleted: string[] = [];
  let aclRevision = 1,
    version = "1".repeat(64),
    image = false;
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const compose = page.locator(".composer");
  const files = compose.locator("input[type=file]");
  const submit = button("Upload and send");
  try {
    const address = web.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.route("**/api/v1/**", async (route) => {
      const req = route.request();
      const path = req.url().split("/api/v1/")[1]!.split("?")[0];
      const body = req.postDataJSON();
      const json = (data: object) => route.fulfill({ json: data });
      const list = (items: object[]) => json({ items, nextCursor: null });
      if (
        receipt &&
        path === "sessions/" + sid + "/commands/" + receipt.ack.requestId
      )
        return received ? json(receipt) : route.fulfill({ status: 404 });
      switch (path) {
        case "auth/browser":
          return json(user);
        case "projects":
          return list([project]);
        case "sessions":
          return list([session]);
        case "sessions/" + sid:
          return json(session);
        case "sessions/" + sid + "/capabilities":
          return json(
            report(binding, sid, revision, activeTurn ? "running" : "idle"),
          );
        case "sessions/" + sid + "/snapshot":
          return json({
            ...scope,
            binding,
            throughSeq: events.length,
            revision,
            activeTurn,
            recentItems: [],
            openItems: [],
          });
        case "sessions/" + sid + "/events": {
          const after = Number(new URL(req.url()).searchParams.get("afterSeq"));
          return json({
            ...scope,
            throughSeq: events.length,
            highSeq: events.length,
            items: events.slice(after),
          });
        }
        case "projects/" + project.id + "/native":
          return json({
            ...session,
            git: true,
            canManage: false,
            status: "ready",
            version: "1",
            profiles: [],
            models: [
              {
                id: binding.model,
                efforts: ["low", "high"],
                defaultEffort: "low",
                inputs: image ? ["text", "image"] : ["text"],
              },
            ],
          });
        case "sessions/" + sid + "/members":
          return json({
            aclRevision,
            items:
              aclRevision === 1
                ? []
                : [{ userId: viewer, scope: "view", approve: false }],
          });
        case "workspaces/" + project.workspaceId + "/tree":
          return list([{ name, kind: "file" }]);
        case "workspaces/" + project.workspaceId + "/file":
          return json({
            kind: "text",
            size: 6,
            text: "remote",
            offset: 0,
            nextOffset: null,
          });
        case "sessions/" + sid + "/inputs/context":
          return json({
            sessionId: sid,
            items: [
              {
                name,
                path: name,
                version,
                size: 6,
                mediaType: "text/plain",
                sha256: "3".repeat(64),
              },
            ],
          });
        case "sessions/" + sid + "/attachments": {
          const attachmentId = String(uploads.length + 1).repeat(32);
          const row = {
            ...body,
            attachmentId,
            state: "ready",
            sessionId: sid,
            key: req.headers()["idempotency-key"],
          };
          uploads.push(row);
          if (uploads.length === 2) version = "5".repeat(64);
          return uploads.length === 1 ? route.abort() : json(row);
        }
        case "sessions/" + sid + "/attachments/lookup": {
          const row = uploads.find((f) => f.key === body.key);
          return row ? json(row) : route.fulfill({ status: 404 });
        }
        case "sessions/" + sid + "/commands": {
          writes.push(body.payload);
          if (commandResult === "accept" || commandResult === "lost") {
            const ack = {
              version: 1,
              kind: "ack",
              status: "accepted",
              requestId: body.id,
              revision: ++revision,
              turnId: "native-" + revision,
            };
            if (commandResult === "lost") {
              receipt = { operation: body.type, ack };
              return route.abort();
            }
            if (body.payload.content[0].type === "text") {
              const attribution = {
                actor: { actorId: "1".repeat(32), clientKind: "web" },
                execution: binding,
              };
              const event = (
                type: string,
                requestId: string,
                payload: object = {},
              ) =>
                events.push({
                  version: 1,
                  kind: "event",
                  sessionId: sid,
                  timestamp: "2026-12-18T12:00:00Z",
                  seq: events.length + 1,
                  turnId: ack.turnId,
                  attribution,
                  type,
                  requestId,
                  payload: { revision, ...payload },
                });
              event("turn.accepted", body.id);
              activeTurn = {
                turnId: ack.turnId,
                state: "accepted",
                attribution,
              };
              fail = () => {
                revision++;
                activeTurn = null;
                event("turn.failed", body.id, { notDispatched: true });
              };
              cancel = () => {
                revision++;
                activeTurn = {
                  turnId: ack.turnId,
                  state: "cancelling",
                  attribution,
                };
                event("turn.cancelling", "interrupt");
                cancel = () => {
                  revision++;
                  activeTurn = null;
                  event("turn.interrupted", "interrupt", {
                    notDispatched: true,
                    startRequestId: body.id,
                  });
                };
              };
            }
            return json(ack);
          }
          const expired =
            commandResult === "mismatched" ||
            body.payload.content.some(
              (part: { version?: string }) =>
                part.version && part.version !== version,
            );
          return route.fulfill({
            status: expired ? 410 : 409,
            json: {
              kind: "error",
              version: 1,
              requestId: commandResult === "mismatched" ? "other" : body.id,
              code: expired ? "PREVIEW_EXPIRED" : "CONFLICT",
              retryable: false,
              message: expired ? "Request a new preview." : "Conflict",
            },
          });
        }
        default:
          if (req.method() === "DELETE") {
            deleted.push(path!);
            return route.fulfill({ status: 204 });
          }
          return list([]);
      }
    });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`http://127.0.0.1:${address.port}/#session/${sid}`);
    await draft.fill("Compare ");
    await files.setInputFiles(local);
    await expect(compose).toContainText("Pending upload");
    expect(
      await page.evaluate(() => JSON.stringify(sessionStorage)),
    ).not.toContain(local.buffer.toString("base64"));
    await page.reload();
    await expect(compose).toContainText("Reselect file");
    await expect(submit).toBeDisabled();
    await compose.getByRole("button", { name: /Remove Device/ }).click();
    await files.setInputFiles({ ...local, buffer: Buffer.alloc(262145) });
    await expect(compose).toContainText("256 KiB");
    await expect(button("Send")).toBeDisabled();
    await button("Discard failed selection").click();
    await draft.press("@");
    const search = page.getByRole("textbox", { name: "Find files" });
    await expect(search).toBeFocused();
    await search.press("Escape");
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue("Compare ");
    await draft.fill("Compare @ca");
    await expect(search).toHaveValue("ca");
    await expect(page.getByRole("button", { name: /cache.txt/ })).toBeVisible();
    await search.press("Enter");
    await page
      .getByRole("button", { name: /Preview project · cache.txt/ })
      .click();
    await expect(page.locator(".context-preview").first()).toContainText(
      "remote",
    );
    await page.locator(".context-picker input[type=file]").setInputFiles(local);
    await expect(page.locator(".context-preview").first()).toContainText(
      "device marker",
    );
    await button("Add to draft · 2").click();
    await expect(draft).toHaveValue("Compare ");
    await draft.evaluate((el) => {
      const data = new DataTransfer();
      data.items.add(
        new File(["excluded"], "other.txt", { type: "text/plain" }),
      );
      el.dispatchEvent(
        new DragEvent("drop", { bubbles: true, dataTransfer: data }),
      );
    });
    await compose
      .getByRole("button", { name: /Remove Device · other/ })
      .click();
    await draft.evaluate((el) => {
      const data = new DataTransfer();
      const png = atob(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAJTgT4kAAAAASUVORK5CYII=",
      );
      data.items.add(
        new File([Uint8Array.from(png, (c) => c.charCodeAt(0))], "image.png", {
          type: "image/png",
        }),
      );
      el.dispatchEvent(
        new ClipboardEvent("paste", { bubbles: true, clipboardData: data }),
      );
    });
    await expect(compose).toContainText("image.png");
    await button("Turn settings").click();
    await expect(
      page.getByRole("dialog").locator('button[aria-pressed="true"]'),
    ).toBeFocused();
    await button("high").click();
    await expect(compose).toContainText("This turn");
    await submit.click();
    await expect(compose).toContainText("unsupported");
    image = true;
    version = "4".repeat(64);
    await submit.click();
    await expect(compose).toContainText("Project file changed");
    version = "1".repeat(64);
    await expect(submit).toBeEnabled();
    aclRevision++;
    await submit.click();
    await expect(compose).toContainText("Readers changed");
    await expect(compose).toContainText(viewer);
    await expect(submit).toBeInViewport();
    // Include command metadata and JSON escapes even when the UTF-8
    // message alone would fit.
    for (const oversized of [
      "界".repeat(6000),
      "界".repeat(5300),
      '"'.repeat(8100),
    ]) {
      await draft.fill(oversized);
      await expect(compose).toContainText("16 KiB");
      await expect(submit).toBeDisabled();
      await expect(draft).toHaveValue(oversized);
    }
    await draft.fill("Compare ");
    expect(uploads).toEqual([]);
    expect(writes).toEqual([]);
    await submit.click();
    await expect(compose).toContainText("Upload unknown");
    await expect(submit).toBeDisabled();
    await button("Check upload cache.txt").click();
    await expect(compose).toContainText("Uploaded to server");
    await submit.click();
    await expect(page.getByText(/Selected file changed/)).toBeVisible();
    await expect(button("Check receipt")).toHaveCount(0);
    await expect(button("Send")).toBeEnabled();
    version = "1".repeat(64);
    expect(uploads).toHaveLength(2);
    expect(uploads[0]?.data).toBe(local.buffer.toString("base64"));
    expect(writes).toEqual([
      {
        content: [
          { type: "text", text: "Compare " },
          { type: "file_reference", path: name, version },
          { type: "file", attachmentId: uploads[0]!.attachmentId },
          { type: "image", attachmentId: uploads[1]!.attachmentId },
        ],
        overrides: { reasoning: "high" },
      },
    ]);
    await expect(draft).toHaveValue("Compare ");
    await button("Delete from server cache.txt").click();
    const deletion = page.getByRole("dialog", { name: "Delete stored file" });
    await expect(deletion).toContainText(name);
    await expect(deletion).toContainText("all session readers");
    await button("Cancel").click();
    expect(deleted).toEqual([]);
    await button("Delete from server cache.txt").click();
    await button("Confirm deletion").click();
    await expect(compose).toContainText(
      "Deleted from server and removed from draft · cache.txt",
    );
    await button("Delete from server image.png").click();
    await button("Confirm deletion").click();
    await expect(compose).toContainText(
      "Deleted from server and removed from draft · image.png",
    );
    await expect.poll(() => deleted.length).toBe(2);
    await draft.fill("/com");
    await expect(page.locator(".slash-list")).toContainText("Compact context");
    await draft.press("Tab");
    await expect(draft).toHaveValue("/compact");
    await draft.press("Tab");
    expect(writes).toHaveLength(1);
    await draft.fill("/compact");
    await button("Send").click();
    await expect(compose).toContainText("Nothing sent");
    const compact = async () => {
      await button("Find actions").click();
      const actions = page.getByRole("textbox", { name: "Search" });
      await actions.fill("/compact");
      await expect(
        page.getByRole("button", { name: /Compact conversation/ }),
      ).toBeEnabled();
      await actions.press("Enter");
    };
    await draft.fill("Keep this draft");
    await compact();
    await expect.poll(() => writes.length).toBe(2);
    expect(writes[1]).toEqual({
      content: [{ type: "native_command", name: "compact" }],
    });
    await expect(draft).toHaveValue("Keep this draft");
    await expect(compose).toContainText(name);
    await expect(button("Send")).toBeEnabled();
    await draft.fill("/compact");
    await button("Send").click();
    await expect(compose).toContainText("Nothing sent");
    commandResult = "accept";
    await compact();
    await expect.poll(() => writes.length).toBe(3);
    await expect(draft).toHaveValue("");
    await expect(compose).not.toContainText("Nothing sent");
    await expect(compose).toContainText(name);
    await expect(compose).toContainText("This turn");
    await draft.fill("Explain /compact");
    await compact();
    await expect.poll(() => writes.length).toBe(4);
    await expect(button("Send")).toBeEnabled();
    await expect(draft).toHaveValue("Explain /compact");
    commandResult = "lost";
    await draft.fill("/compact");
    await button("Send").click();
    await compact();
    await expect(button("Check receipt")).toBeVisible();
    await expect(
      page.getByText("/compact awaiting confirmation"),
    ).toBeVisible();
    await expect(compose).not.toContainText("Nothing sent");
    await expect(draft).toHaveValue("/compact");
    await expect(button("Send")).toBeDisabled();
    await page.reload();
    await expect(button("Check receipt")).toBeVisible();
    await draft.fill("Next message");
    received = true;
    await page.reload();
    await expect(button("Send")).toBeEnabled();
    await expect(draft).toHaveValue("Next message");
    await expect(compose).toContainText(name);
    expect(writes.slice(1)).toEqual(
      Array(4).fill({ content: [{ type: "native_command", name: "compact" }] }),
    );
    expect(uploads).toHaveLength(2);
    commandResult = "accept";
    await files.setInputFiles(local);
    await submit.click();
    await expect(compose).toContainText("Context accepted");
    cancel!();
    await expect(
      page.getByText(/Waiting for Codex to stop/).first(),
    ).toBeVisible();
    cancel!();
    await expect(page.getByText(/Cancelled before dispatch/)).toBeVisible();
    await expect(draft).toHaveValue("Next message");
    await expect(compose).toContainText("This turn");
    await expect(compose).toContainText("Uploaded to server");
    await expect(button("Send")).toBeEnabled();
    await page.reload();
    await expect(draft).toHaveValue("Next message");
    await expect(compose).toContainText("Uploaded to server");
    expect(writes).toHaveLength(6);
    await button("Send").click();
    await expect(draft).toHaveValue("");
    await expect(compose).toContainText("Context accepted");
    fail!();
    await expect(
      page.getByText(/Check the host launch settings/),
    ).toBeVisible();
    await expect(draft).toHaveValue("Next message");
    await expect(compose).toContainText("Uploaded to server");
    expect(writes).toHaveLength(7);
    commandResult = "mismatched";
    await button("Send").click();
    await expect(button("Check receipt")).toBeVisible();
    await expect(page.getByText(/Selected file changed/)).toHaveCount(0);
    await page.reload();
    await expect(button("Check receipt")).toBeVisible();
    expect(writes[7]).toEqual(writes[5]);
    expect(writes).toHaveLength(8);
    expect(uploads).toHaveLength(3);
  } finally {
    await web.close();
  }
});
