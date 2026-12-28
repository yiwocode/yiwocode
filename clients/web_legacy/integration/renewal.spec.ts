import { account } from "./desk";
import { DatabaseSync } from "node:sqlite";
import { chromium, expect, test } from "@playwright/test";
import { access } from "./desk";

test("the same browser profile survives service restart and rotates once across tabs", async () => {
  const context = await chromium.launchPersistentContext(
    process.env.YIWO_PROFILE!,
    {
      executablePath: process.env.YIWO_CHROMIUM!,
    },
  );
  async function verifyLifetime() {
    const cookies = (await context.cookies()).filter((c) =>
      ["yiwo_session", "yiwo_refresh"].includes(c.name),
    );
    expect(cookies.length).toBe(2);
    for (const c of cookies) {
      expect(c.httpOnly && c.sameSite === "Strict").toBeTruthy();
      const remaining = c.expires - Date.now() / 1000;
      const lifetime = c.name === "yiwo_refresh" ? 400 * 86400 : 900;
      expect(remaining).toBeGreaterThan(lifetime - 120);
      expect(remaining).toBeLessThanOrEqual(lifetime + 5);
    }
  }
  try {
    const page = await context.newPage();
    const url = process.env.YIWO_SETTINGS!;
    if (process.env.YIWO_SETTINGS_STAGE === "edit") {
      await access(page, "peer", url);
      await expect(page.locator(".desk")).toBeVisible();
      await verifyLifetime();
      return;
    }
    const other = await context.newPage();
    let rotations = 0;
    context.on("request", (request) => {
      if (request.url().endsWith("/auth/refresh")) rotations++;
    });
    await Promise.all([page.goto(url), other.goto(url)]);
    for (const tab of [page, other])
      await expect(tab.locator(".desk")).toBeVisible();
    expect(rotations).toBe(1);
    const draft = page.getByLabel("Draft", { exact: true });
    await draft.fill("unsent");
    await context.setOffline(true);
    await page.getByText("Refresh projects").click();
    await expect(page.getByRole("alert").first()).toBeVisible();
    await context.setOffline(false);
    await page.getByText("Refresh projects").click();
    await expect(draft).toHaveValue("unsent");
    await context.clearCookies({ name: "yiwo_session" });
    await page.getByText("Refresh projects").click();
    await expect.poll(() => rotations).toBe(2);
    await expect(page.getByText("Refresh projects")).toBeEnabled();
    await expect(draft).toHaveValue("unsent");
    await verifyLifetime();
    const closing = await context.newPage();
    await closing.goto(url);
    await expect(closing.locator(".desk")).toBeVisible();
    await context.clearCookies({ name: "yiwo_session" });
    const db = new DatabaseSync(process.env.YIWO_PROFILE_DB!);
    try {
      db.exec("BEGIN IMMEDIATE");
      const pending = closing.waitForRequest("**/auth/refresh");
      await closing.getByText("Refresh projects").click();
      await pending;
      await closing.close();
    } finally {
      db.close();
    }
    await expect
      .poll(async () =>
        (await context.cookies()).some((c) => c.name === "yiwo_session"),
      )
      .toBe(true);
    await verifyLifetime();
    await account(other);
    await other.getByText("Sign out").click();
    for (const tab of [page, other])
      await expect(tab.getByLabel("Username")).toBeVisible();
    await page.reload();
    await expect(page.getByLabel("Username")).toBeVisible();
  } finally {
    await context.close();
  }
});
