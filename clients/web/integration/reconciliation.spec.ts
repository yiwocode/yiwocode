import { test, expect, type Page } from "@playwright/test";
import { access } from "./desk";

function button(page: Page, name: string) {
  return page.getByRole("button", { name, exact: true });
}
async function open(page: Page, title: string) {
  await access(page, "admin", process.env.YIWO_RECOVERY!);
  await page.getByRole("button", { name: new RegExp(title) }).click();
  await expect(page.getByTestId("session-id")).toBeVisible();
}

test("review is separate, bound to the original revision and never resends", async ({
  page,
  browser,
}) => {
  const commands: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) commands.push(req.postDataJSON().type);
  });
  await open(page, "Review attempt");
  const review = button(page, "Review unknown attempt");
  const dialog = page.getByRole("dialog");
  await expect(review).toBeEnabled();
  await review.press("Enter");
  await expect(dialog).toContainText("turn.start");
  await expect(dialog).toContainText("dispatch.unknown");
  await expect(dialog).toContainText("may already have run");
  await expect(button(page, "Close without retry")).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(review).toBeFocused();
  await review.click();
  const risk = dialog.getByRole("checkbox");
  await risk.check();
  const other = await browser.newPage();
  try {
    await open(other, "Review attempt");
    await button(other, "Cancel item").first().click();
    await expect(button(other, "Cancel item")).toHaveCount(1);
    await expect(dialog).toContainText("Review expired");
    await expect(button(page, "Close without retry")).toBeDisabled();
    await button(page, "Go back").click();
  } finally {
    await other.close();
  }
  expect(commands).toEqual([]);
  await review.click();
  await expect(risk).not.toBeChecked();
  await risk.press("Space");
  const receipt = page.waitForResponse("**/sessions/*/commands");
  await button(page, "Close without retry").press("Enter");
  const result = await receipt;
  expect(result.status()).toBe(202);
  expect(result.request().postDataJSON().payload).toEqual({
    attemptId: expect.stringMatching(/^[a-f0-9]{32}$/),
    decision: "closeWithoutRetry",
    acknowledgeRisk: true,
  });
  await expect(page.getByText(/dispatch.resolved/)).toBeVisible();
  await expect(review).toHaveCount(0);
  await page.reload();
  await expect(page.getByText(/dispatch.resolved/)).toBeVisible();
  await expect(page.locator(".decision li")).toContainText("blocked");
  expect(commands).toEqual(["dispatch.resolve"]);
});

test("a newer lease generation leaves the old attempt frozen", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 800 });
  const commands: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) commands.push(req.postDataJSON().type);
  });
  await open(page, "Stale generation");
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await button(page, "中文").click();
  const review = button(page, "核对未知尝试");
  await review.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("不会重发");
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await dialog.getByRole("checkbox").check();
  const denied = page.waitForResponse("**/sessions/*/commands");
  await button(page, "关闭跟踪且不重试").click();
  expect((await denied).status()).toBe(409);
  await expect(page.getByRole("alert")).toContainText("冲突");
  await expect(review).toBeEnabled();
  await page.reload();
  await expect(page.locator(".decision li")).toContainText("blocked");
  await expect(page.getByText(/^unknown ·/)).toBeVisible();
  expect(commands).toEqual(["dispatch.resolve"]);
});

test("a fresh snapshot alone cannot arm review or preserve consent after a gap", async ({
  page,
}) => {
  let gap = true;
  let gaps = 0;
  let posts = 0;
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) posts++;
  });
  await page.route("**/sessions/*/events?*", (route) => {
    if (!gap) return route.continue();
    gaps++;
    return route.fulfill({ status: 410, json: {} });
  });
  await open(page, "Stale generation");
  const review = button(page, "Review unknown attempt");
  await expect.poll(() => gaps).toBeGreaterThan(1);
  await expect(review).toBeDisabled();
  gap = false;
  await review.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("dispatch.unknown");
  await dialog.getByRole("checkbox").check();
  await expect(button(page, "Close without retry")).toBeEnabled();
  gap = true;
  await expect(dialog).toHaveCount(0);
  await expect(review).toBeDisabled();
  gap = false;
  await review.click();
  await expect(dialog).toContainText("dispatch.unknown");
  await expect(dialog.getByRole("checkbox")).not.toBeChecked();
  await expect(button(page, "Close without retry")).toBeDisabled();
  await page.keyboard.press("Escape");
  expect(posts).toBe(0);
});
