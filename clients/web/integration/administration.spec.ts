import { expect, test, type Page } from "@playwright/test";
import { access, refresh } from "./desk";
const origin = process.env.YIWO_ADMINISTRATION!;
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
async function directory(page: Page) {
  await page.locator("#nav footer .navitem").last().click();
  await page.locator(".sections").getByText("Members and audit").click();
}
test("member changes reach another browser and the same page shows their audit", async ({
  page,
  browser,
}) => {
  let member = await browser.newPage();
  try {
    await access(member, "member", origin);
    await expect(member.locator(".project")).toContainText("Studio");
    await access(page, "admin", origin);
    await directory(page);
    const scope = page.getByLabel("Access scope");
    for (const [before, after] of [
      ["execute", ""],
      ["", "view"],
    ] as const) {
      await button(page, "Edit access").click();
      await page
        .getByRole("dialog")
        .getByRole("combobox", { name: "Member", exact: true })
        .selectOption({ label: "member" });
      await expect(scope).toHaveValue(before);
      await scope.selectOption(after);
      await button(page, "Apply changes").click();
      await expect(page.getByRole("dialog")).toHaveCount(0);
      await refresh(member);
      await expect(member.locator(".project")).toHaveCount(after ? 1 : 0);
    }
    await expect(
      page.getByText("Revoke project access", { exact: true }).first(),
    ).toBeVisible();
    await button(page, "Manage account · member").click();
    await page.getByLabel("Role", { exact: true }).selectOption("Viewer");
    await page.getByLabel("Current password").fill("fixture-password");
    await button(page, "Confirm").click();
    await expect(
      page.getByText("Change account role", { exact: true }).first(),
    ).toBeVisible();
    await member.close();
    member = await browser.newPage();
    await access(member, "member", origin);
    await directory(member);
    await expect(member.getByText(/Only administrators/)).toBeVisible();
    await expect(button(member, "Edit access")).toHaveCount(0);
  } finally {
    await member.close();
  }
});
