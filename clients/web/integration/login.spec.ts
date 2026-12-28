import { test, expect } from "@playwright/test";
const a = process.env.YIWO_A!;
test("paste a password without displaying it", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"], {
    origin: a,
  });
  await page.goto(a);
  await page.getByLabel("Username").fill("member");
  const password = page.getByLabel("Password", { exact: true });
  await expect(password).toHaveAttribute("type", "password");
  await password.focus();
  await page.evaluate(() => navigator.clipboard.writeText("fixture-password"));
  await page.keyboard.press("ControlOrMeta+v");
  await expect(password).toHaveValue("fixture-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.locator("#desk #nav")).toBeVisible();
  await page.locator(".account").click();
  await page.getByText("Sign out").click();
});
