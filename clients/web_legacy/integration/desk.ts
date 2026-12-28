import type { Page } from "@playwright/test";
const origin = process.env.YIWO_C!;
export async function access(page: Page, user: string, url = origin) {
  await page.goto(url);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password", { exact: true }).fill("fixture-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
}
export async function choose(page: Page) {
  await page.getByRole("link", { name: "Studio" }).click();
  await page.getByRole("button", { name: "Offline fixtures" }).click();
  await page
    .getByRole("combobox", { name: "Workspace", exact: true })
    .selectOption({ index: 1 });
  await page
    .getByRole("combobox", { name: "Profile and model" })
    .selectOption({ label: "mock · deterministic" });
}

export async function account(page: Page) {
  const site = page.locator('.site[data-workbench="true"]');
  await site.waitFor({ state: "attached" });
  await page.locator('.desk[aria-busy="false"]').waitFor({ state: "attached" });
  if ((await site.locator("nav").getAttribute("data-expanded")) === "true")
    return;
  await page
    .locator(
      ".rail-account:visible, .site[data-workbench=true] .site-menu:visible",
    )
    .first()
    .click();
}
