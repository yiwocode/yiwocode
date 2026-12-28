import { account } from "./desk";
import { expect, test, type Page } from "@playwright/test";
import { access } from "./desk";
const url = process.env.YIWO_SETTINGS!;
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
async function open(page: Page) {
  await account(page);
  await button(page, "Server settings").click();
  await expect(page.getByLabel("Active turns", { exact: true })).toBeVisible();
  await expect(
    page.getByText(
      "Last successful settings check · Service ready · Browser connection HTTP",
      {
        exact: true,
      },
    ),
  ).toBeVisible();
}
async function confirm(page: Page) {
  await button(page, "Review changes").click();
  await expect(
    page.getByRole("heading", { name: "Review impact" }),
  ).toBeFocused();
  await page
    .getByLabel("Current password", { exact: true })
    .fill("fixture-password");
  const password = page.getByLabel("Current password", { exact: true });
  let proofs = 0;
  const monitor = (r: import("@playwright/test").Request) => {
    if (r.url().endsWith("/auth/reauth")) proofs++;
  };
  page.on("request", monitor);
  await password.focus();
  await password.dispatchEvent("compositionstart");
  await page.keyboard.press("Enter");
  expect((await password.inputValue()).length > 0).toBe(true);
  expect(proofs).toBe(0);
  await password.dispatchEvent("compositionend");
  page.off("request", monitor);
  await button(page, "Confirm and save").click();
}
if (process.env.YIWO_SETTINGS_STAGE === "reset") {
  test("reset overrides after service restart", async ({ page }) => {
    await access(page, "admin", url);
    await open(page);
    await expect(page.getByLabel("Active turns", { exact: true })).toHaveValue(
      "6",
    );
    await expect(
      page.getByText("Effective · History only", { exact: true }),
    ).toBeVisible();
    for (const label of [
      "Active turns",
      "Resident agents",
      "Idle minutes",
      "Restart policy",
    ])
      await button(page, "Reset " + label).click();
    await button(page, "Review changes").click();
    await expect(
      page.getByText("Projected limit · 16", { exact: true }),
    ).toBeVisible();
    await button(page, "Edit draft").click();
    await confirm(page);
    await expect(
      page.getByText("Effective · 16", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText("Settings saved", { exact: true }),
    ).toBeVisible();
    await expect(page.getByLabel("Active turns", { exact: true })).toHaveValue(
      "4",
    );
    await expect(
      page.getByLabel("Restart policy", { exact: true }),
    ).toHaveValue("resumeRecoverable");
    await expect(
      page.getByText("Effective · History only", { exact: true }),
    ).toBeVisible();
  });
} else {
  test("review server policy and retain stale tab edits without replay", async ({
    page,
    context,
  }) => {
    await access(page, "admin", url);
    await open(page);
    await expect(page.getByText("Server · Revision 1")).toBeVisible();
    await expect(
      page.getByText("Default 4 · Range 1–8 · Host limit 2"),
    ).toBeVisible();
    await expect(page.getByText("Next restart", { exact: true })).toBeVisible();
    const other = await context.newPage();
    await other.goto(url);
    await open(other);
    const idle = other.getByLabel("Idle minutes", { exact: true });
    await idle.fill("41");
    await expect(
      page.getByText("Effective · 16", { exact: true }),
    ).toBeVisible();
    await button(page, "Use default as limit · Resident agents").click();
    await page.getByLabel("Active turns", { exact: true }).fill("6");
    await page.getByLabel("Idle minutes", { exact: true }).fill("0");
    await button(page, "Review changes").click();
    await expect(
      page.getByLabel("Idle minutes", { exact: true }),
    ).toBeFocused();
    await page.getByLabel("Idle minutes", { exact: true }).fill("25");
    await page
      .getByLabel("Restart policy", { exact: true })
      .selectOption("historyOnly");
    await button(page, "Review changes").click();
    await expect(
      page.getByText("Projected limit · 8", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText("Projected limit · 2", { exact: true }),
    ).toBeVisible();
    await expect(page.getByText(/Pending work will stay paused/)).toBeVisible();
    await button(page, "Edit draft").click();
    await expect(button(page, "Review changes")).toBeFocused();
    await confirm(page);
    await expect(
      page.getByText("Settings saved", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText("Effective · 2", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText("Effective · Resume recoverable work", { exact: true }),
    ).toBeVisible();
    let writes = 0;
    other.on("request", (r) => {
      if (r.method() === "PATCH") writes++;
    });
    await confirm(other);
    await expect(other.getByRole("alert")).toContainText("Conflict");
    await expect(other.getByText("Server · Revision 2")).toBeVisible();
    await expect(idle).toHaveValue("41");
    await expect(other.getByText("Saved · 25", { exact: true })).toBeVisible();
    await expect(other.locator('input[type="password"]')).toHaveCount(0);
    expect(writes).toBe(1);
    await other.close();
    await page.keyboard.press("Escape");
    await expect(button(page, "Server settings")).toBeFocused();
  });
  test("non-administrators cannot inspect or edit settings", async ({
    page,
  }) => {
    await access(page, "member", url);
    await account(page);
    await button(page, "Server settings").click();
    await expect(page.getByRole("alert")).toContainText(
      "Administrator access required",
    );
    await expect(page.getByRole("dialog").locator("input, select")).toHaveCount(
      0,
    );
  });
  test("Chinese dark mode and keyboard review on a small screen", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 320, height: 640 });
    await access(page, "admin", url);
    await page
      .getByRole("button", { name: "Menu", exact: true })
      .press("Enter");
    await expect(button(page, "Server settings")).toBeVisible();
    await page.getByLabel("Theme").selectOption("dark");
    await button(page, "中文").click();
    const launch = button(page, "服务器设置");
    await launch.focus();
    await page.keyboard.press("Enter");
    await page
      .getByLabel("最后一个控制端离开", { exact: true })
      .selectOption("interrupt");
    const dialog = page.getByRole("dialog");
    await expect(dialog).toContainText(
      "上次成功读取设置时 · 服务就绪 · 浏览器连接 HTTP",
    );
    expect(await dialog.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(
      true,
    );
    await button(page, "复核更改").click();
    await expect(dialog).toContainText("宽限期结束");
    await page.keyboard.press("Escape");
    await expect(launch).toBeFocused();
  });
  test("a lost save response requires a fresh read and never replays the write", async ({
    page,
  }) => {
    await access(page, "admin", url);
    await open(page);
    await page.getByLabel("Grace seconds", { exact: true }).fill("55");
    let count = 0;
    await page.route("**/api/v1/settings", async (route) => {
      if (route.request().method() !== "PATCH") return route.continue();
      count++;
      const response = await route.fetch({
        headers: {
          ...route.request().headers(),
          "Sec-Fetch-Site": "same-origin",
        },
      });
      expect(response.status()).toBe(200);
      await route.abort();
    });
    await confirm(page);
    await expect(page.getByRole("alert")).toContainText("Save outcome unknown");
    await expect(button(page, "Confirm and save")).toHaveCount(0);
    await button(page, "Reload settings").click();
    await expect(page.getByText("Saved · 55", { exact: true })).toBeVisible();
    expect(count).toBe(1);
  });
}
