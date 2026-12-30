import { expect, test, type Page } from "@playwright/test";
import { returningAgents } from "../e2e/enrollment";
import { access } from "./desk";

const button = (p: Page, name: string) =>
  p.getByRole("button", { name, exact: true });
test("recover one lost upload, verify shared visibility after dispatch refusal and delete the unused file", async ({
  page,
  browser,
}) => {
  const origin = process.env.YIWO_UPLOADS!;
  const reader = await browser.newPage();
  try {
    const signedIn = page.waitForResponse(
      async (r) =>
        r.url().endsWith("/auth/browser") &&
        r.ok() &&
        (await r.json()).state === "authenticated",
    );
    await access(page, "member", origin);
    const { serverId, username } = await (await signedIn).json();
    await page.locator(".thread .entry").first().waitFor();
    await returningAgents(page, { serverId, username }, ["codex"]);
    await page.reload();
    await page.locator(".thread .entry").first().click();
    async function audience(expected: string, close = true) {
      await page.locator(".thread .entry").first().click({ button: "right" });
      const menu = page.locator(".menu");
      await expect(menu.getByText(expected, { exact: true })).toBeVisible();
      if (close) await page.keyboard.press("Escape");
    }
    await audience("Private session", false);
    await page.getByText("Sharing and permissions", { exact: true }).click();
    await page.getByPlaceholder("Member ID").fill("first");
    await button(page, "Share read-only").click();
    await button(page, "Confirm sharing").click();
    await expect(button(page, "Revoke")).toBeVisible();
    await audience("Shared · Members with access · 1");
    let refused = false;
    await page.route("**/sessions/*/members", (r) => {
      refused = true;
      return r.fulfill({ status: 403 });
    });
    await audience("Check who has access", false);
    await expect.poll(() => refused).toBe(true);
    await expect(page.locator(".menu")).not.toContainText("Private session");
    await page.keyboard.press("Escape");
    await page.unroute("**/sessions/*/members");
    await expect(button(page, "Revoke")).toBeVisible();
    await access(reader, "admin", origin);
    await reader.locator(".thread .entry").first().click();
    await expect(reader.locator(".compose")).toContainText("Read only");
    let uploads = 0,
      lookups = 0,
      commands = 0,
      attachment = "";
    const sample = "shared fixture";
    page.on("request", (r) => {
      if (r.url().endsWith("/attachments/lookup")) lookups++;
    });
    await page.route("**/sessions/*/attachments", async (route) => {
      uploads++;
      const response = await route.fetch({
        headers: {
          ...route.request().headers(),
          "Sec-Fetch-Site": "same-origin",
        },
      });
      expect(response.status()).toBe(201);
      attachment =
        route.request().url() +
        "/" +
        (await response.json()).attachmentId +
        "?offset=0";
      await route.abort();
    });
    await page.route("**/sessions/*/commands", async (route) => {
      commands++;
      const body = route.request().postDataJSON();
      const response = await route.fetch({
        headers: {
          ...route.request().headers(),
          "Sec-Fetch-Site": "same-origin",
        },
        postData: { ...body, expectedRevision: body.expectedRevision + 1 },
      });
      expect(response.status()).toBe(409);
      await route.fulfill({ response });
    });
    const read = async (p: Page) =>
      p.evaluate(async (path) => {
        const auth = await (
          await fetch(path.split("/sessions/")[0] + "/auth/browser", {
            headers: { "X-Yiwo-Renewal": "1" },
          })
        ).json();
        const r = await fetch(path, {
          headers: { "X-Yiwo-Device": auth.deviceId },
        });
        return r.ok ? atob((await r.json()).data) : r.status;
      }, attachment);
    await page.locator("input[type=file]").setInputFiles({
      name: "sample.txt",
      mimeType: "text/plain",
      buffer: Buffer.from(sample),
    });
    const draft = page.locator(".box textarea");
    await draft.fill("Check attachment");
    async function send() {
      await button(page, "Send message").click();
      const dialog = page.getByRole("dialog");
      await expect(dialog).toContainText("first");
      await expect(dialog).toContainText("even if sending fails");
      await button(page, "Send to this audience").click();
    }
    await send();
    const recover = page.getByText(/Check upload receipt/);
    await recover.click();
    await expect(recover).toHaveCount(0);
    expect(lookups).toBe(1);
    await send();
    await expect.poll(() => commands).toBe(1);
    await expect(draft).toHaveValue("Check attachment");
    expect(uploads).toBe(1);
    expect(lookups).toBe(2);
    expect(await read(reader)).toBe(sample);
    await button(page, "Revoke").click();
    await button(page, "Confirm revocation").click();
    await expect(button(page, "Revoke")).toHaveCount(0);
    expect(await read(reader)).toBe(404);
    await audience("Private session");
    expect(await read(page)).toBe(sample);
    await page.locator(".chips button").click();
    await expect(page.locator(".chips button")).toHaveCount(0);
    expect(await read(page)).toBe(404);
    expect(uploads).toBe(1);
  } finally {
    await reader.close();
  }
});
