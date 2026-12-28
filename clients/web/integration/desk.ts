import type { Page } from "@playwright/test";
export async function access(page: Page, name: string, url: string) {
  await page.goto(url);
  await page.getByLabel("Username").fill(name);
  await page.getByLabel("Password", { exact: true }).fill("fixture-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
}
export async function account(page: Page) {
  const nav = page.locator("#nav");
  if (!(await nav.isVisible()))
    await page.locator("#main .topbar .ic").first().click();
  await page.locator(".account").click();
}
export async function refresh(page: Page) {
  await account(page);
  await page.getByText("Refresh projects").click();
}
