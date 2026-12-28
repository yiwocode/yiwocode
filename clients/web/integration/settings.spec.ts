import { expect, test } from "@playwright/test";
import { access } from "./desk";

const reset = process.env.YIWO_SETTINGS_STAGE === "reset";
test(
  reset
    ? "inspect persistent policy and restore host defaults"
    : "review policy edits, cancel, then explicitly save",
  async ({ page }) => {
    await access(page, "admin", process.env.YIWO_SETTINGS!);
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    await page.locator("#nav footer .navitem").nth(1).click();
    await page.locator(".sections").getByText("Run policy").click();
    const turns = page.getByLabel("Concurrent turns", { exact: true });
    const idle = page.getByLabel("Idle timeout (minutes)", { exact: true });
    const recovery = page.getByLabel("Restart recovery", { exact: true });
    await expect(turns).toHaveValue(reset ? "6" : "4");
    if (reset) {
      await expect(idle).toHaveValue("25");
      await expect(recovery).toHaveValue("historyOnly");
      for (const field of [turns, idle, recovery]) {
        await page
          .locator(".pref")
          .filter({ has: field })
          .getByRole("button", { name: /^Reset/ })
          .click();
      }
    } else {
      await turns.fill("0");
      await button("Review changes").click();
      await expect(turns).toBeFocused();
      await expect(page.locator("#notice")).toContainText("Concurrent turns");
      await button("Undo edits").click();
      await expect(turns).toHaveValue("4");
      await turns.fill("6");
      await idle.fill("25");
      await recovery.selectOption("historyOnly");
    }
    await button("Review changes").click();
    const review = page.getByRole("dialog");
    await expect(review).toContainText(new URL(page.url()).host);
    await expect(review).toContainText("all members");
    await expect(review).toContainText("Limit concurrent turns");
    await button("Cancel").click();
    await expect(turns).toHaveValue(reset ? "4" : "6");
    await button("Review changes").click();
    await page
      .getByLabel("Current password", { exact: true })
      .fill("fixture-password");
    await button("Confirm").click();
    await expect(button("Review changes")).toBeDisabled();
    await page.reload();
    await page.locator("#nav footer .navitem").nth(1).click();
    await page.locator(".sections").getByText("Run policy").click();
    await expect(turns).toHaveValue(reset ? "4" : "6");
  },
);
