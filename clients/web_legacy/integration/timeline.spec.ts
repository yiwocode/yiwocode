import { test, expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { access, choose } from "./desk";

async function room(page: Page) {
  await access(page, "member");
  await choose(page);
  await page.getByText("Create private session").click();
  await expect(page.getByTestId("session-id")).toBeVisible();
}
test("embedded session reload uses only the server origin", async ({
  page,
}) => {
  const origin = new URL(process.env.YIWO_C!).origin;
  const external: string[] = [];
  await page.route("**/*", (route) => {
    if (new URL(route.request().url()).origin === origin)
      return route.continue();
    external.push(route.request().resourceType());
    return route.abort();
  });
  await access(page, "member", origin + "/app/sessions");
  await choose(page);
  await page.getByText("Create private session").click();
  const session = page.getByTestId("session-id");
  await expect(session).toBeVisible();
  const id = await session.innerText();
  await page.reload();
  await expect(session).toHaveText(id);
  await expect(page).toHaveURL(origin + "/app/sessions");
  expect(external).toEqual([]);
});
test("stream, reopen, go offline and interrupt", async ({ page, context }) => {
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/commands")) writes.push(r.postDataJSON().type);
  });
  await room(page);
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  const send = page.getByRole("button", { name: "Send", exact: true });
  await expect(input).toBeVisible();
  await input.fill("<b>sample</b>");
  await send.click();
  await expect(page.getByText("Mock reply.", { exact: true })).toBeVisible();
  await expect(page.getByText(/turn.completed/)).toBeVisible();
  await expect(page.getByText(/agent.completed/)).toBeVisible();
  await expect(page.getByText(/tool.delta/)).toBeVisible();
  await expect(page.getByText("<b>sample</b>", { exact: true })).toHaveCount(1);
  await page.reload();
  await expect(page.getByText("Mock reply.", { exact: true })).toHaveCount(1);
  await expect(page.getByTestId("messages")).toContainText("web");
  await expect(page.getByTestId("messages")).toContainText("mock@1");
  await context.setOffline(true);
  await expect(send).toBeDisabled();
  await input.fill("manual");
  await context.setOffline(false);
  await expect(send).toBeEnabled();
  await expect(input).toHaveValue("manual");
  expect(writes).toEqual(["turn.start"]);
  await send.click();
  await page.getByRole("button", { name: "Interrupt", exact: true }).click();
  await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  await page.getByText("Reconnect", { exact: true }).click();
  await expect(send).toBeDisabled();
  expect(writes).toEqual(["turn.start", "turn.start", "turn.interrupt"]);
});
test("protocol v1 page overlap resumes from 44 with historical attribution", async ({
  page,
}) => {
  await room(page);
  const sid = await page.getByTestId("session-id").innerText();
  const server = await page.locator(".desk .origin").innerText();
  const { snapshot, page: events } = JSON.parse(
    readFileSync(process.env.YIWO_EVENTS!, "utf8")
      .replaceAll("srv_1", server)
      .replaceAll("ses_1", sid),
  );
  snapshot.binding.profileId = "new-profile";
  const final = {
    ...snapshot,
    throughSeq: 47,
    revision: 6,
    activeTurn: null,
    openItems: [],
    recentItems: [
      { ...snapshot.openItems[0], text: events.items[0].payload.text },
    ],
  };
  let initial = true;
  await page.route("**/sessions/*/snapshot", (route) =>
    route.fulfill({ json: initial ? snapshot : final }),
  );
  const cursors: number[] = [];
  await page.route("**/sessions/*/events?*", (route) => {
    const params = new URL(route.request().url()).searchParams;
    const after = Number(params.get("afterSeq"));
    cursors.push(after);
    if (after === 0 && params.get("limit") === "44") {
      // Supply the authorized window preceding the overlapping live pages.
      const items = Array.from({ length: 44 }, (_, index) => ({
        version: 1,
        kind: "event",
        sessionId: sid,
        seq: index + 1,
        timestamp: events.items[0].timestamp,
        type: "event.redacted",
        payload: {},
      }));
      return route.fulfill({ json: { ...events, items, throughSeq: 44 } });
    }
    initial = false;
    const json =
      after === 44
        ? { ...events, items: events.items.slice(0, 1), throughSeq: 45 }
        : after === 45
          ? events
          : { ...events, items: [] };
    return route.fulfill({ json });
  });
  await page.reload();
  await expect(page.getByText("Through event 47")).toBeVisible();
  await expect(page.getByText("Review complete.", { exact: true })).toHaveCount(
    1,
  );
  await expect(page.getByTestId("messages")).toContainText("p_1@2");
  await expect(page.getByTestId("messages")).toContainText("rpi · b_1");
  expect(cursors.slice(0, 3)).toEqual([0, 44, 45]);
});
test("lost acknowledgement never resubmits and a draft stays in its own room", async ({
  page,
}) => {
  await room(page);
  const sid = await page.getByTestId("session-id").innerText();
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  await page.evaluate(() => {
    const send = window.fetch;
    window.fetch = async (...args) => {
      const response = await send(...args);
      if (response.url.endsWith("/commands") && response.ok)
        throw new Error("Synthetic lost reply");
      return response;
    };
  });
  let calls = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/commands")) calls++;
  });
  await input.fill("uncertain");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByText(/turn.completed/)).toBeVisible();
  await expect(input).toHaveValue("uncertain");
  await input.fill("private-local");
  await page.getByText("Back to projects").click();
  await choose(page);
  await page.getByText("Create private session").click();
  await expect(input).toHaveValue("");
  await page.route(
    "**/sessions/*/snapshot",
    (route) => route.fulfill({ status: 403 }),
    { times: 1 },
  );
  await expect(page.getByRole("alert")).toContainText("Access changed");
  await expect(page.getByText("Refresh access")).toBeVisible();
  const back = page.getByText("Back to available projects");
  await expect(back).toHaveClass(/primary/);
  await back.click();
  await page
    .getByRole("button", { name: new RegExp(sid.slice(0, 10)) })
    .click();
  await expect(input).toHaveValue("private-local");
  expect(calls).toBe(1);
});

test("idle snapshot denial removes a visible timeline even with empty event pages", async ({
  page,
}) => {
  await room(page);
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await page.route("**/sessions/*/snapshot", (route) =>
    route.fulfill({ status: 403 }),
  );
  await expect(page.getByTestId("session-id")).toHaveCount(0);
  await expect(page.getByRole("alert")).toContainText("Access changed");
  await expect(
    page.getByText("Your device is still online.", { exact: false }),
  ).toBeVisible();
  await page.getByText("Refresh access").click();
  await expect(page.getByText("Refresh projects")).toBeVisible();
});
test("release of Interrupt cannot send the next draft", async ({ page }) => {
  await room(page);
  let calls = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/commands")) calls++;
  });
  const input = page.getByRole("textbox", { name: "Message" });
  await input.fill("first");
  await page.getByRole("button", { name: "Send" }).click();
  const interrupt = page.getByRole("button", { name: "Interrupt" });
  await expect(interrupt).toBeEnabled();
  await input.fill("second");
  await interrupt.focus();
  await page.keyboard.down("Space");
  await expect(page.getByText(/turn.completed/)).toBeVisible();
  await page.keyboard.up("Space");
  await page.getByText("Reconnect", { exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  expect(calls).toBe(1);
  await expect(input).toHaveValue("second");
});

test("archive changes without new messages refresh the composer", async ({
  page,
}) => {
  const response = page.waitForResponse((r) => r.url().endsWith("/snapshot"));
  await room(page);
  const original = await (await response).json();
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  await expect(input).toBeEnabled();
  let archived = true;
  await page.route("**/sessions/*/snapshot", async (route) => {
    const json = {
      ...original,
      revision: original.revision + (archived ? 1 : 2),
      state: archived ? "archived" : "active",
    };
    await route.fulfill({ json });
  });
  await expect(input).toBeDisabled();
  archived = false;
  await expect(input).toBeEnabled();
});

test("queue metadata preserves live and reopened turn activity", async ({
  page,
}) => {
  await room(page);
  const sid = await page.getByTestId("session-id").innerText();
  const status = await page.evaluate(async (sessionId) => {
    const url =
      `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/sessions/` +
      sessionId;
    const who = await (
      await fetch(
        `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
      )
    ).json();
    const headers = {
      "X-CSRF-Token": who.csrfToken,
      "X-Yiwo-Device": who.deviceId,
      "Content-Type": "application/json",
    };
    const state = await (await fetch(url + "/snapshot", { headers })).json();
    return (
      await fetch(url + "/commands", {
        method: "POST",
        headers,
        body: JSON.stringify({
          kind: "command",
          version: 1,
          type: "queue.add",
          sessionId,
          id: "queued-message",
          expectedRevision: state.revision,
          payload: {
            bindingId: state.binding.bindingId,
            content: [{ type: "text", text: "queue fixture" }],
          },
        }),
      })
    ).status;
  }, sid);
  expect(status).toBe(202);
  await expect(page.getByText(/queue.added/)).toBeVisible();
  await expect(page.getByText(/turn.completed/)).toBeVisible();
  await expect(page.getByText(/tool.delta/)).toBeVisible();
  await page.reload();
  await expect(page.getByText(/queue.dispatched/)).toBeVisible();
  await expect(page.getByText(/tool.delta/)).toBeVisible();
  await expect(page.getByText("queue fixture", { exact: true })).toHaveCount(1);
});
