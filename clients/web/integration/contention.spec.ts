import { test, expect } from "@playwright/test";
import { execFile } from "node:child_process";

import { promisify } from "node:util";
import { access } from "./desk";

async function keyboard(operation: string, revision: number) {
  await promisify(execFile)(
    process.env.YIWO_RACE_PYTHON!,
    ["-B", process.env.YIWO_RACE_DRIVER!, operation, String(revision)],
    { timeout: 20000 },
  );
}

test("keyboard and browser contend at the same revision and recover historical actors", async ({
  page,
  browser,
}) => {
  test.skip(process.platform === "win32", "Needs a Unix pseudo-terminal");
  test.setTimeout(60000);
  page.setDefaultTimeout(8000);
  const sid = process.env.YIWO_RACE_SESSION!;

  const path = "**/sessions/" + sid + "/commands";
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const message = page.locator(".box textarea");
  const sent: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) sent.push(req.postDataJSON().type);
  });
  async function race(operation: string, submit: string) {
    // Hold the real Web command at its original revision until the TUI
    // confirms a write at exactly that revision. Never rewrite the request.
    await page.route(
      path,
      async (route) => {
        const body = route.request().postDataJSON();
        expect(body.type).toBe(operation);
        await keyboard(operation, body.expectedRevision);
        await route.continue();
      },
      { times: 1 },
    );
    const response = page.waitForResponse(path);
    await button(submit).click();
    expect((await response).status()).toBe(409);
    await expect(page.getByRole("alert").first()).toBeVisible();
    await page.reload();
    await expect(page.locator("[data-pane]")).toHaveAttribute("data-pane", sid);
  }

  const origin = "http://127.0.0.1:" + process.env.YIWO_RACE_PORT;
  await access(page, "admin", origin);
  await page.locator("#nav").getByText("Contended").click();
  await message.fill("browser message");
  await race("turn.start", "Send message");
  await expect(page.locator(".conversation")).toContainText("keyboard message");
  await expect(button("Allow once")).toBeEnabled();
  await message.fill("queued");
  await button("Queue message").click();
  await button("Edit queued message").click();
  await page.getByRole("dialog").locator("textarea").fill("browser update");
  await race("queue.update", "Save");
  await button("Cancel queued message").click();
  await expect(button("Cancel queued message")).toHaveCount(0);
  await race("approval.respond", "Allow once");
  await expect(button("Allow once")).toHaveCount(0);
  expect(sent).toEqual([
    "turn.start",
    "queue.add",
    "queue.update",
    "queue.cancel",
    "approval.respond",
  ]);
  await keyboard("inspect", 0);
  const shared = await browser.newPage();
  try {
    await access(shared, "member", origin);
    await shared.locator("#nav").getByText("Contended").click();
    await expect(shared.locator(".conversation")).toContainText(
      "keyboard message",
    );
    await expect(shared.locator(".conversation")).not.toContainText(
      process.env.YIWO_RACE_BINDING!,
    );
  } finally {
    await shared.close();
  }
});
