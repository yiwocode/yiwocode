import { test, expect, type Page } from "@playwright/test";
import { access } from "./desk";

async function imported(page: Page) {
  const pane = page.locator("[data-pane]");
  await expect(pane).toContainText("Imported question");
  await expect(pane).toContainText("Imported reply");
  await expect(pane).toContainText("Imported history · Read only");
  await expect(pane.locator(".box textarea")).toHaveCount(0);
}
test("return to imported history without enabling execution", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_HISTORY!);
  await page
    .locator(".thread .entry")
    .filter({ hasText: "Imported history" })
    .click();
  await imported(page);
  await page.reload();
  await imported(page);
});
test("a shared reader can inspect but cannot send", async ({ page }) => {
  await access(page, "member", process.env.YIWO_HISTORY!);
  await page
    .locator(".thread .entry")
    .filter({ hasText: "Review notes" })
    .click();
  await expect(page.locator("[data-pane] .banner")).toContainText("Read only");
  await expect(page.locator(".box textarea")).toHaveCount(0);
});
test("native history identifies unavailable sources and reuses an existing import", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_IMPORT!);
  const history = page
    .locator(".thread .entry")
    .filter({ hasText: "Imported history" });
  for (let i = 0; i < 2; i++) {
    await page.getByLabel("Research project options").click();
    await page.getByText("Discover native history").click();
    const options = page.locator("#right .option");
    for (const text of [
      "In use elsewhere",
      "Occupancy unknown",
      "Unsupported format",
    ]) {
      await expect(options.filter({ hasText: text })).toBeDisabled();
    }
    await options.filter({ hasText: "Available" }).first().click();
    await page.getByRole("button", { name: "Import", exact: true }).click();
    await imported(page);
    await expect(history).toHaveCount(1);
  }
});
