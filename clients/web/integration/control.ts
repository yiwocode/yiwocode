// A disposable browser device driven by the local PTY integration harness.
// Only synthetic commands and public IDs cross the pipe.
import { createInterface } from "node:readline";
import { chromium, expect, type Page } from "@playwright/test";

const origin = process.env.YIWO_ORIGIN!;
if (!/^http:\/\/127\.0\.0\.1:\d+$/.test(origin))
  throw new Error("Invalid test origin");
const browser = await chromium.launch({
  executablePath: process.env.YIWO_CHROMIUM!,
});
const context = await browser.newContext({ locale: "en-US" });
let page: Page;
async function attach(id: string) {
  page = await context.newPage();
  page.setDefaultTimeout(6000);
  await page.goto(origin);
  await page.locator("main h2").first().waitFor();
  if (await page.getByLabel("Username").count()) {
    await page.getByLabel("Username").fill("admin");
    await page.getByLabel("Password", { exact: true }).fill("fixture-password");
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
  }
  await page.getByRole("button", { name: new RegExp(id.slice(0, 10)) }).click();
  await expect(page.getByTestId("session-id")).toHaveText(id);
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}
async function revoke() {
  let release!: () => void;
  const barrier = new Promise<void>((done) => {
    release = done;
  });
  let entered!: () => void;
  const held = new Promise<void>((done) => {
    entered = done;
  });
  let reads = 0;
  await page.route("**/sessions/*/events?*", async (route) => {
    reads++;
    entered();
    await barrier;
    await route.continue();
  });
  await page.getByText("Reconnect", { exact: true }).click();
  await Promise.race([
    held,
    new Promise((_, reject) =>
      setTimeout(() => reject(new Error("No recovery read")), 5000).unref(),
    ),
  ]);
  const status = await page.evaluate(async () => {
    const data = await (await fetch("/api/v1/auth/browser")).json();
    return (
      await fetch("/api/v1/auth/logout", {
        method: "POST",
        headers: {
          "X-CSRF-Token": data.csrfToken,
          "X-Yiwo-Device": data.deviceId,
        },
      })
    ).status;
  });
  const response = page.waitForResponse(
    (r) => r.url().includes("/events?") && r.status() === 401,
  );
  release();
  expect(status).toBe(204);
  await response;
  await expect(page.getByTestId("session-id")).toHaveCount(0);
  await expect(page.getByText("Sign out")).toHaveCount(0);
  const count = reads;
  await page.waitForTimeout(1600);
  expect(reads).toBe(count);
}
async function command(op: string, arg: string) {
  switch (op) {
    case "attach":
      await attach(arg);
      break;
    case "send":
      await page
        .getByRole("textbox", { name: "Message", exact: true })
        .fill(arg);
      await page.getByRole("button", { name: "Send", exact: true }).click();
      await expect(
        page.getByRole("button", { name: "Interrupt" }),
      ).toBeEnabled();
      break;

    case "interrupt":
      await page
        .getByRole("button", { name: "Interrupt", exact: true })
        .click();
      break;
    case "cursor":
      await expect(page.getByTestId("cursor")).toHaveText(
        "Through event " + arg,
      );
      return page
        .locator("[data-item]")
        .evaluateAll((rows) =>
          rows.map((row) => row.getAttribute("data-item")),
        );
    case "close":
      await page.close();
      break;
    case "read": {
      await expect(page.getByTestId("cursor")).toHaveText(
        "Through event " + arg,
      );
      const count = Number(arg) / 17;
      await expect(page.getByTestId("messages").locator("pre")).toHaveText(
        ["first", "Mock reply.", "second", "Mock reply."].slice(0, count * 2),
      );
      await expect(
        page.locator("[data-seq]").filter({ hasText: "turn.completed" }),
      ).toHaveCount(count);
      return page
        .locator("[data-item]")
        .evaluateAll((rows) =>
          rows.map((row) => row.getAttribute("data-item")),
        );
    }
    case "revoke":
      await revoke();
      break;
    default:
      throw new Error("Unknown test action");
  }
  return true;
}
try {
  for await (const line of createInterface({ input: process.stdin })) {
    const [op, ...parts] = line.split(" ");
    const arg = parts.join(" ");
    if (op === "exit") break;
    process.stdout.write(
      JSON.stringify(await command(op ?? "", arg ?? "")) + "\n",
    );
  }
} catch {
  process.exitCode = 1;
} finally {
  process.stdin.destroy();
  await browser.close();
}
