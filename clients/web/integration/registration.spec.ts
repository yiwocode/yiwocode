import { test, expect } from "@playwright/test";
import { access } from "./desk";
test("invalid host path preserves project name for recovery", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_REGISTRATION!);
  for (const [name, dir] of [
    ["Plain", "private-plain"],
    ["Recovered", "private-lost"],
  ] as const) {
    await page.locator("#nav").getByText("Add project").click();
    const dialog = page.getByRole("dialog");
    await dialog.locator("summary").click();
    const input = dialog.getByLabel("Project name", { exact: true });
    await input.fill(name);
    const path = dialog.getByLabel("Project directory");
    await path.fill("../outside-private");
    await path.press("Enter");
    await expect(dialog.getByRole("alert")).not.toBeEmpty();
    await expect(input).toHaveValue(name);
    await path.fill(dir);
    await path.press("Enter");
    await expect(dialog).toHaveCount(0);
    await expect(
      page.locator("#nav .project").filter({ hasText: name }),
    ).toBeVisible();
  }
});
