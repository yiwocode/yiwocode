import { test, expect } from "@playwright/test";
import { access } from "./desk";
test("review one attempt without retrying, keep other attempts blocked", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_RECOVERY!);
  const action = (name: string) =>
    page.getByRole("button", { name, exact: true });
  await page.locator("#nav").getByText("Review attempt").first().click();
  const outcome = page.locator(".unresolved");
  await expect(outcome).toHaveCSS("padding-inline-start", "0px");
  await expect(outcome).toHaveCSS("padding-inline-end", "0px");
  await action("Review unknown attempt").click();
  await expect(action("Close without retry")).toBeDisabled();
  await action("Go back").click();
  await action("Review unknown attempt").click();
  await page.getByRole("checkbox").check();
  await action("Close without retry").click();
  await expect(page.locator(".decision")).toBeHidden();
  await expect(action("Cancel queued message")).toHaveCount(2);
  await action("Cancel queued message").first().click();
  await expect(action("Cancel queued message")).toHaveCount(1);
  await page.locator("#nav").getByText("Stale generation").first().click();
  await action("Review unknown attempt").click();
  await page.getByRole("checkbox").check();
  await action("Close without retry").click();
  await expect(
    page
      .locator("[role=alert]")
      .filter({ hasText: /refused|changed|conflict/i }),
  ).toBeVisible();
  await expect(action("Review unknown attempt")).toBeVisible();
});
