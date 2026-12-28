import { account } from "./desk";
import { expect, test, type Page } from "@playwright/test";
import { access } from "./desk";

const url = process.env.YIWO_ADMINISTRATION!;
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const member = "2".padStart(32, "0");
const admin = "1".padStart(32, "0");
async function open(page: Page) {
  await access(page, "admin", url);
  await account(page);
  await button(page, "Administration").click({ timeout: 4000 });
  await expect(
    page.getByText(/shared host requires mutual trust/i),
  ).toBeVisible();
  await page
    .getByRole("combobox", { name: "Account", exact: true })
    .selectOption(member);
}
async function confirm(page: Page, pointer = false) {
  await expect(
    page.getByRole("heading", { name: "Review impact" }),
  ).toBeFocused();
  const password = page.getByLabel("Current password", { exact: true });
  await password.fill("fixture-password");
  await password.dispatchEvent("compositionstart");
  await password.press("Enter");
  expect((await password.inputValue()).length > 0).toBe(true);
  await password.dispatchEvent("compositionend");
  if (pointer) {
    const save = button(page, "Confirm change");
    await page.mouse.move(1, 1);
    const before = await save.boundingBox();
    await save.hover();
    expect(await save.boundingBox()).toEqual(before);
    await save.click();
    return;
  }
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await expect(button(page, "Confirm change")).toBeFocused();
  await page.keyboard.press("Enter");
}
test("review membership removal, restore access, change role and inspect audit", async ({
  page,
}) => {
  await open(page);
  await page
    .getByRole("combobox", { name: "Project", exact: true })
    .selectOption({ index: 1 });
  await button(page, "Remove access").click();
  await expect(page.getByText(/ends active subscriptions/)).toBeVisible();
  await button(page, "Confirm change").click();
  await expect(page.getByText("Change saved", { exact: true })).toBeVisible();
  await expect(button(page, "Remove access")).toHaveCount(0);
  await page
    .getByRole("combobox", { name: "Project access", exact: true })
    .selectOption("view");
  await button(page, "Apply access").click();
  await button(page, "Confirm change").click();
  await expect(button(page, "Remove access")).toBeVisible();
  await page
    .getByRole("combobox", { name: "Account role", exact: true })
    .selectOption("Viewer");
  await button(page, "Change role").click();
  await confirm(page);
  await expect(
    page.getByRole("combobox", { name: "Account role", exact: true }),
  ).toHaveValue("Viewer");
  await button(page, "Audit").click();
  await expect(page.getByText("project.revoke", { exact: true })).toBeVisible();
  await expect(page.getByText("account.role", { exact: true })).toBeVisible();
  await expect(page.getByRole("dialog")).not.toContainText("fixture-password");
  await page.keyboard.press("Escape");
  await expect(button(page, "Administration")).toBeFocused();
});
test("viewer sees only personal devices in Chinese dark mode", async ({
  page,
}) => {
  await page.setViewportSize({ width: 375, height: 700 });
  await access(page, "peer", url);
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await expect(button(page, "Administration")).toBeVisible();
  await page.getByLabel("Theme").selectOption("dark");
  await button(page, "中文").click();
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET") writes.push(r.method());
  });
  await button(page, "管理").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("当前设备", { exact: true })).toBeVisible();
  await expect(dialog.getByText("审计", { exact: true })).toHaveCount(0);
  await expect(dialog.getByRole("combobox")).toHaveCount(0);
  expect(await dialog.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(
    true,
  );
  expect(writes).toEqual([]);
});
test("a second administrator login revokes the device with a pending role change", async ({
  page,
  browser,
}) => {
  await open(page);
  await page
    .getByRole("combobox", { name: "Account role", exact: true })
    .selectOption("Admin");
  await button(page, "Change role").click();
  let writes = 0;
  page.on("request", (r) => {
    if (r.method() === "PATCH") writes++;
  });
  const device = await page.evaluate(async () => {
    const response = await fetch(
      `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
    );
    const state: unknown = await response.json();
    if (
      !state ||
      typeof state !== "object" ||
      !("deviceId" in state) ||
      typeof state.deviceId !== "string"
    )
      throw new Error("Missing test device");
    return state.deviceId;
  });
  // Hold the next device check until the stale form is submitted.
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/v1/auth/browser", async (route) => {
    await gate;
    await route.continue();
  });
  const other = await browser.newPage();
  other.setDefaultTimeout(4500);
  page.setDefaultTimeout(4500);
  try {
    await open(other);
    await other
      .getByRole("combobox", { name: "Account", exact: true })
      .selectOption(admin);
    await button(other, "Account devices").click();
    const row = other.getByRole("listitem").filter({ hasText: device });
    await expect(row).toHaveCount(1);
    const login = await row.getByText(/^Login · /).innerText();
    await row.getByRole("button", { name: "Revoke login" }).click();
    await confirm(other, true);
    await expect(
      other.getByText("Change saved", { exact: true }),
    ).toBeVisible();
    await button(other, "Audit").click();
    const audit = other
      .getByRole("listitem")
      .filter({ hasText: "device.revoke" })
      .filter({ hasText: login });
    await expect(audit).toHaveCount(1);
    await page.bringToFront();
    await expect(button(page, "Confirm change")).toBeVisible();
    await page
      .getByLabel("Current password", { exact: true })
      .fill("fixture-password");
    await button(page, "Confirm change").click();
    release();
    await expect(button(page, "Reload")).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(page.getByText(member, { exact: true })).toHaveCount(0);
    expect(writes).toBe(0);
  } finally {
    release();
    await other.close();
  }
});

test("a lost disable reply clears the form and never repeats the mutation", async ({
  page,
}) => {
  await open(page);
  const target = "4".padStart(32, "0");
  await page
    .getByRole("combobox", { name: "Account", exact: true })
    .selectOption(target);
  await button(page, "Disable account").click();
  let writes = 0;
  await page.route("**/api/v1/users/" + target, async (route) => {
    writes++;
    const result = await route.fetch({ maxRetries: 0 });
    expect(result.status()).toBe(200);
    await route.abort();
  });
  await confirm(page);
  await expect(page.getByRole("alert")).toContainText("Check the latest state");
  await expect(page.getByLabel("Current password")).toHaveCount(0);
  await button(page, "Reload directory").click();
  await page
    .getByRole("combobox", { name: "Account", exact: true })
    .selectOption(target);
  await expect(page.getByText("Disabled", { exact: true })).toBeVisible();
  expect(writes).toBe(1);
});
