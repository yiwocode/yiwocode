import { test, expect, type Page } from "@playwright/test";
import { access, choose, account } from "./desk";

function button(page: Page, name: string) {
  return page.getByRole("button", { name, exact: true });
}
function message(page: Page) {
  return page.getByRole("textbox", { name: "Message", exact: true });
}

async function begin(page: Page, url = process.env.YIWO_INTERACTIVE!) {
  await access(page, "member", url);
  await choose(page);
  await page.getByText("Create private session").click();
  await message(page).fill("test request");
  await button(page, "Send").click();
}

test("separate input, approval, queue editing and cancellation", async ({
  page,
}) => {
  const writes: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) writes.push(req.postDataJSON().type);
  });
  await begin(page);
  await expect(button(page, "Allow once")).toBeEnabled();
  await expect(button(page, "Steer current turn")).toHaveCount(0);
  await expect(button(page, "Native follow-up")).toHaveCount(0);
  await page.getByLabel(/Requested input/).fill("ordinary");
  await message(page).fill("queue draft");
  await button(page, "Add to queue").click();
  await button(page, "Edit item").click();
  await expect(page.getByLabel(/Replacement text/)).toBeFocused();
  await page.getByLabel(/Replacement text/).fill("changed");
  await button(page, "Save replacement").click();
  await expect(page.getByText(/queue.updated/)).toBeVisible();
  await button(page, "Cancel item").click();
  await expect(page.getByText(/queue.cancelled/)).toBeVisible();
  await expect(page.getByText(/Session queue/)).toHaveCount(0);
  await expect(page.getByLabel(/Requested input/)).toHaveValue("ordinary");
  await button(page, "Submit input").click();
  await expect(page.getByLabel(/Requested input/)).toHaveCount(0);
  await button(page, "Allow once").click();
  await expect(page.getByText(/turn.completed/)).toBeVisible();
  expect(writes).toEqual([
    "turn.start",
    "queue.add",
    "queue.update",
    "queue.cancel",
    "input.respond",
    "approval.respond",
  ]);
});

test("stale browser refreshes without replay after a second device edits", async ({
  page,
  browser,
}) => {
  await begin(page);
  await message(page).fill("queued");
  await button(page, "Add to queue").click();
  await expect(button(page, "Cancel item")).toBeEnabled();
  const other = await browser.newPage();
  try {
    await access(other, "member", process.env.YIWO_INTERACTIVE!);
    await expect(other.getByRole("link", { name: "Studio" })).toBeVisible();
    const sid = await page.getByTestId("session-id").innerText();
    let cancels = 0;
    await page.route("**/sessions/*/commands", async (route) => {
      if (
        route.request().postDataJSON().type === "queue.cancel" &&
        ++cancels === 1
      ) {
        const status = await other.evaluate(async (id) => {
          const url =
            `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/sessions/` +
            id;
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
          const state = await (
            await fetch(url + "/snapshot", { headers })
          ).json();
          return (
            await fetch(url + "/commands", {
              method: "POST",
              headers,
              body: JSON.stringify({
                kind: "command",
                version: 1,
                id: "second-device",
                sessionId: id,
                expectedRevision: state.revision,
                type: "queue.update",
                payload: {
                  entryId: state.queue[0].entryId,
                  content: [{ type: "text", text: "other device" }],
                },
              }),
            })
          ).status;
        }, sid);
        expect(status).toBe(202);
      }
      await route.continue();
    });
    await button(page, "Cancel item").click();
    await expect(page.getByRole("alert")).toContainText("Conflict");
    await expect(page.getByText(/queue.updated/)).toBeVisible();
    await expect(button(page, "Cancel item")).toBeEnabled();
    expect(cancels).toBe(1);
    await button(page, "Cancel item").click();
    await expect(page.getByText(/queue.cancelled/)).toBeVisible();
    expect(cancels).toBe(2);
    await button(page, "Interrupt").click();
    await expect(page.getByText(/turn.interrupted/)).toBeVisible();
    await expect(button(page, "Allow once")).toHaveCount(0);
  } finally {
    await other.close();
  }
});

test("deny in Chinese dark mode invalidates the pending input", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await begin(page);
  await expect(button(page, "Deny")).toBeEnabled();
  await account(page);
  await page.getByText("中文", { exact: true }).click();
  await expect(page.getByLabel(/请求输入/)).toBeVisible();
  await button(page, "拒绝").click();
  await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  await expect(page.getByLabel(/请求输入/)).toHaveCount(0);
  await expect(button(page, "允许一次")).toHaveCount(0);
});

for (const [label, operation] of [
  ["Steer current turn", "turn.steer"],
  ["Native follow-up", "turn.follow_up"],
] as const) {
  test(label + " only targets the current stream", async ({ page }) => {
    const writes: string[] = [];
    page.on("request", (req) => {
      if (req.url().endsWith("/commands")) writes.push(req.postDataJSON().type);
    });
    await begin(page, process.env.YIWO_LIVE!);
    await message(page).fill("live message");
    await button(page, label).click();
    await expect(button(page, label)).toHaveCount(0);
    await expect(page.getByText(/turn.completed/)).toBeVisible();
    await expect(message(page)).toHaveValue("");
    expect(writes).toEqual(["turn.start", operation]);
  });
}

test("a shared controller answers input without authority to approve", async ({
  page,
  browser,
}) => {
  await begin(page);
  await expect(button(page, "Allow once")).toBeEnabled();
  const sid = await page.getByTestId("session-id").innerText();
  expect(
    await page.evaluate(async (id) => {
      const who = await (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
        )
      ).json();
      return (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/sessions/` +
            id +
            "/members/peer",
          {
            method: "PUT",
            headers: {
              "X-CSRF-Token": who.csrfToken,
              "X-Yiwo-Device": who.deviceId,
              "Content-Type": "application/json",
              "Idempotency-Key": "grant-control",
              "If-Match": '"1"',
            },
            body: JSON.stringify({ scope: "control", approve: false }),
          },
        )
      ).status;
    }, sid),
  ).toBe(200);
  const controller = await browser.newPage();
  try {
    await access(controller, "peer", process.env.YIWO_INTERACTIVE!);
    await controller
      .getByRole("button", { name: new RegExp(sid.slice(0, 10)) })
      .click();
    await expect(button(controller, "Submit input")).toBeDisabled();
    await expect(button(controller, "Allow once")).toHaveCount(0);
    await expect(button(controller, "Deny")).toHaveCount(0);
    await expect(button(controller, "Add to queue")).toHaveCount(0);
    await expect(button(controller, "Interrupt")).toBeDisabled();
    await controller.getByLabel(/Requested input/).fill("shared response");
    await controller.getByLabel(/Requested input/).press("Tab");
    await expect(button(controller, "Submit input")).toBeFocused();
    const receipt = controller.waitForResponse(
      (r) => r.url().endsWith("/commands") && r.status() === 202,
    );
    await controller.keyboard.press("Enter");
    const key = (await (await receipt).json()).requestId;
    await expect
      .poll(() =>
        controller.evaluate(
          async ({ sid, key }) => {
            const who = await (
              await fetch(
                `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
              )
            ).json();
            const saved = await fetch(
              `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/sessions/` +
                sid +
                "/commands/" +
                key,
              { headers: { "X-Yiwo-Device": who.deviceId } },
            );
            return (await saved.json()).state;
          },
          { sid, key },
        ),
      )
      .toBe("completed");
    await expect(controller.getByLabel(/Requested input/)).toHaveCount(0);
    await expect(page.getByLabel(/Requested input/)).toHaveCount(0);
    await expect(button(page, "Allow once")).toBeEnabled();
    await button(page, "Interrupt").click();
    await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  } finally {
    await controller.close();
  }
});

test("an unrelated acknowledgement cannot consume the draft or block the next action", async ({
  page,
}) => {
  await begin(page);
  await expect(button(page, "Allow once")).toBeEnabled();
  let adds = 0;
  await page.route("**/sessions/*/commands", async (route) => {
    if (route.request().postDataJSON().type !== "queue.add")
      return route.continue();
    adds++;
    const response = await route.fetch({ maxRedirects: 0 });
    const ack = await response.json();
    await route.fulfill({
      response,
      json: { ...ack, revision: ack.revision + 100 },
    });
  });
  await message(page).fill("uncertain add");
  await button(page, "Add to queue").click();
  await expect(page.getByRole("alert")).toContainText("Check the result");
  await expect(message(page)).toHaveValue("uncertain add");
  await button(page, "Cancel item").click();
  await expect(page.getByText(/queue.cancelled/)).toBeVisible();
  await button(page, "Interrupt").click();
  await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  expect(adds).toBe(1);
});

test("reset overrides during another device's turn and queue an unmodified draft", async ({
  page,
  browser,
}) => {
  await access(page, "member", process.env.YIWO_INTERACTIVE!);
  await choose(page);
  await page.getByText("Create private session").click();
  await page.getByText("This turn only", { exact: true }).click();
  await page.getByLabel("Turn reasoning").selectOption("high");
  await message(page).fill("preserved");
  const sid = await page.getByTestId("session-id").innerText();
  const other = await browser.newPage();
  try {
    await access(other, "member", process.env.YIWO_INTERACTIVE!);
    await other
      .getByRole("button", { name: new RegExp(sid.slice(0, 10)) })
      .click();
    await message(other).fill("separate turn");
    await button(other, "Send").click();
    await expect(button(page, "Allow once")).toBeEnabled();
    await expect(page.getByLabel("Turn reasoning")).toBeDisabled();
    await expect(button(page, "Add to queue")).toBeDisabled();
    await expect(button(page, "Reset this turn")).toBeEnabled();
    await button(page, "Reset this turn").click();
    await expect(message(page)).toHaveValue("preserved");
    const sent = page.waitForRequest((req) => req.url().endsWith("/commands"));
    await button(page, "Add to queue").click();
    const body = (await sent).postDataJSON();
    expect(body.type).toBe("queue.add");
    expect(body.payload).not.toHaveProperty("overrides");
    expect(body.payload.content).toEqual([{ type: "text", text: "preserved" }]);
    await button(page, "Cancel item").click();
    await expect(page.getByText(/queue.cancelled/)).toBeVisible();
    await button(page, "Interrupt").click();
    await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  } finally {
    await other.close();
  }
});

test("blocked history survives a new explicit turn", async ({ page }) => {
  await access(page, "admin", process.env.YIWO_INTERACTIVE!);
  await page.getByRole("button", { name: /Blocked history/ }).click();
  const item = page.locator(".decision li");
  await expect(item).toContainText("blocked");
  const before = await item.innerText();
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/commands")) writes.push(r.postDataJSON().type);
  });
  await message(page).fill("new explicit request");
  await expect(button(page, "Send")).toBeEnabled();
  await button(page, "Send").click();
  await expect(button(page, "Allow once")).toBeEnabled();
  await expect(item).toHaveText(before, { useInnerText: true });
  await button(page, "Interrupt").click();
  await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  expect(writes).toEqual(["turn.start", "turn.interrupt"]);
});
