import { test, expect } from "@playwright/test";
import { access } from "./desk";
for (const key of ["approve", "deny", "input", "steer", "follow"]) {
  test("Interactive service · " + key, async ({ page }) => {
    page.setDefaultTimeout(4500);
    const live = key === "steer" || key === "follow";
    const id = process.env["YIWO_CASE_" + key.toUpperCase()]!;
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    const send = async (text: string, action: string) => {
      await page.locator(".box textarea").fill(text);
      await button(action).click();
    };
    const writes: string[] = [];
    page.on("request", (req) => {
      if (req.url().endsWith("/commands")) writes.push(req.postDataJSON().type);
    });
    await access(
      page,
      "admin",
      live ? process.env.YIWO_LIVE! : process.env.YIWO_INTERACTIVE!,
    );
    await page.locator('[data-thread="' + id + '"] .entry').click();
    await expect(
      page.locator(".bar").getByText(/^(mock|mock-[-a-z0-9]+)$/),
    ).toBeVisible();
    await expect(page.locator(".bar")).not.toContainText("Codex");
    await send("test request", "Send message");
    if (live) {
      const steer = key === "steer";
      const tooLong = "x".repeat(4097);
      await button(steer ? "Steer" : "Follow up").click();
      const submit = page.locator("button.send:not(.stop)");
      await expect(submit).toHaveCount(0);
      await page.locator(".box textarea").fill(tooLong);
      await expect(submit).toHaveAccessibleName(
        steer ? "Send steering message" : "Send follow-up",
      );
      await expect(submit).toBeEnabled();
      await submit.click();
      await expect(page.locator("#notice")).toContainText("4096");
      await expect(page.locator(".box textarea")).toHaveValue(tooLong);
      await page.locator(".box textarea").fill("live message");
      await expect(page.locator(".box textarea")).toHaveValue("live message");
      expect(writes).toEqual(["turn.start"]);
      await page.locator("button.send:not(.stop)").click();
      await expect(page.locator(".box textarea")).toHaveValue("");
      await expect(button("Steer")).toHaveCount(0);
      expect(writes).toEqual([
        "turn.start",
        steer ? "turn.steer" : "turn.follow_up",
      ]);
      return;
    }
    const input = page.getByLabel("Requested input");
    await expect(input).toBeVisible();
    if (key === "deny") {
      await button("Deny").click();
      await expect(input).toHaveCount(0);
      return;
    }
    await input.fill("ordinary");
    if (key === "approve") {
      await send("queue draft", "Queue message");
      await button("Edit queued message").click();
      await page.getByRole("dialog").locator("textarea").fill("updated");
      const receipt = page.waitForResponse(
        (r) =>
          r.url().endsWith("/commands") &&
          r.request().postDataJSON().type === "queue.update",
      );
      await button("Save").click();
      expect((await receipt).status()).toBe(202);
      await button("Cancel queued message").click();
      await expect(button("Cancel queued message")).toHaveCount(0);
      await expect(input).toHaveValue("ordinary");
    }
    await button("Reply").click();
    await expect(input).toHaveCount(0);
    if (key === "approve") await button("Allow once").click();
    else {
      await button("Stop run").click();
      await button("Confirm stop").click();
    }
    await expect(button("Allow once")).toHaveCount(0);
  });
}
