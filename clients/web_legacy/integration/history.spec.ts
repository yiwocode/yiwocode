import { account } from "./desk";
import { test, expect } from "@playwright/test";
import { access } from "./desk";

test("imported text opens read-only without invented attribution", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_HISTORY!);
  await page.getByRole("button", { name: /Imported history/ }).click();
  const messages = page.getByTestId("messages");
  await expect(messages.locator("pre")).toHaveText([
    "Imported question",
    "Imported reply",
  ]);
  await expect(messages.locator("small")).toHaveCount(0);
  await expect(page.getByRole("textbox", { name: "Message" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Send" })).toBeDisabled();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
});

test("a shared session never enables the composer", async ({ page }) => {
  await access(page, "member", process.env.YIWO_HISTORY!);
  await page.getByRole("button", { name: /Review notes/ }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeDisabled();
  await expect(page.getByText("Shared session · mock")).toBeVisible();
});

test("the owner sees no privacy claim on a shared session", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_HISTORY!);
  await page.getByRole("button", { name: /Review notes/ }).click();
  await expect(
    page.getByRole("heading", { name: "Session · mock", exact: true }),
  ).toBeVisible();
  await account(page);
  await page.getByRole("button", { name: "中文" }).click();
  await expect(
    page.getByRole("heading", { name: "会话 · mock", exact: true }),
  ).toBeVisible();
});

test("import twice, archive, share and revoke an open viewer", async ({
  page,
  browser,
}) => {
  test.setTimeout(30000);
  const origin = process.env.YIWO_IMPORT!;
  await access(page, "admin", origin);
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  async function discover() {
    await page.getByRole("link", { name: /Research/ }).click();
    await page.getByRole("button", { name: "Offline fixtures" }).click();
    await button("Discover histories").click();
    await expect(page.getByText("In use elsewhere · View only")).toBeVisible();
    await expect(page.getByText("Occupancy unknown · View only")).toBeVisible();
    await expect(page.getByText("Unsupported format")).toBeVisible();
    await expect(button("Import history")).toBeDisabled();
    await page.getByLabel("Import into workspace").selectOption({ index: 1 });
    await button("Import history").press("Enter");
    await expect(page.getByTestId("messages").locator("pre")).toHaveText([
      "Imported question",
      "Imported reply",
    ]);
  }
  await discover();
  const sid = await page.getByTestId("session-id").innerText();
  await button("Back to projects").click();
  await expect(
    page.getByRole("button", { name: /Imported history/ }),
  ).toHaveCount(1);
  await discover();
  await expect(page.getByTestId("session-id")).toHaveText(sid);
  await button("Manage session").click();
  await button("Archive").click();
  await expect(
    page.getByText("Archived session", { exact: true }),
  ).toBeVisible();
  await button("Reopen").click();
  await button("Resume history").click();
  await expect(page.getByText("History position verified")).toBeVisible();
  await expect(page.getByLabel("Message", { exact: true })).toBeDisabled();
  await page.getByLabel("Project member ID").fill("member");
  await expect(page.getByText(/even before you send a message/)).toBeVisible();
  await button("Grant view").press("Enter");
  await expect(button("Revoke member")).toBeVisible();
  const recipient = await browser.newContext();
  const other = await recipient.newPage();
  const list = await other.context().newPage();
  try {
    await access(other, "member", origin);
    await other.getByRole("button", { name: /Imported history/ }).waitFor();
    await list.goto(origin);
    await expect(
      list.getByRole("button", { name: /Imported history/ }),
    ).toBeVisible();
    await other.getByRole("button", { name: /Imported history/ }).click();
    await expect(other.getByTestId("messages")).toContainText("Imported reply");
    await expect(
      other.getByRole("button", { name: "Manage session" }),
    ).toHaveCount(0);
    await button("Revoke member").click();
    await expect(page.getByText("No viewers")).toBeVisible();
    await expect(other.getByRole("alert")).toBeVisible();
    await expect(other.getByTestId("messages")).toHaveCount(0);
    await expect(list.getByText("No sessions")).toBeVisible();
    await other.getByText("Refresh access").click();
    await expect(other.getByText("No sessions")).toBeVisible();
  } finally {
    await recipient.close();
  }
  await button("Back to projects").click();
  await expect(
    page.getByRole("button", { name: /Imported history/ }),
  ).toHaveCount(1);
});

test("lost grant response and a stale owner are reconciled without retry", async ({
  page,
  browser,
}) => {
  const origin = process.env.YIWO_HISTORY!;
  const second = await browser.newPage();
  try {
    for (const owner of [page, second]) {
      await access(owner, "admin", origin);
      await owner.getByRole("button", { name: /Imported history/ }).click();
      await owner.getByText("Manage session", { exact: true }).click();
      await expect(owner.getByText("No viewers")).toBeVisible();
      await owner.getByLabel("Project member ID").fill("member");
    }
    let writes = 0;
    await page.route("**/sessions/*/members/member", async (route) => {
      if (route.request().method() !== "PUT") return route.continue();
      writes++;
      const reply = await route.fetch();
      expect(reply.status()).toBe(200);
      await route.abort();
    });
    await page.getByText("Grant view", { exact: true }).click();
    await expect(page.getByRole("alert")).toContainText("Result unknown");
    await expect(
      page.getByRole("button", { name: "Revoke member" }),
    ).toBeEnabled();
    await second.getByText("Grant view", { exact: true }).click();
    await expect(second.getByRole("alert")).toContainText("Conflict");
    await expect(
      second.getByRole("button", { name: "Revoke member" }),
    ).toBeEnabled();
    expect(writes).toBe(1);
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 360, height: 800 });
    await page
      .getByRole("button", { name: "Menu", exact: true })
      .press("Enter");
    await account(page);
    await page.getByRole("button", { name: "中文" }).click();
    await expect(page.getByLabel("项目成员 ID")).toBeVisible();
    await page.getByRole("button", { name: "撤销 member" }).click();
    await expect(page.getByText("暂无查看者")).toBeVisible();
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
  } finally {
    await second.close();
  }
});

test("an import conflict never opens a guessed session", async ({ page }) => {
  await access(page, "admin", process.env.YIWO_IMPORT!);
  await page.getByRole("link", { name: /Research/ }).click();
  await page.getByRole("button", { name: "Offline fixtures" }).click();
  const find = page.getByRole("button", { name: "Discover histories" });
  await expect(find).toHaveCount(1);
  await page.getByText("Refresh projects").click();
  await expect(find).toHaveCount(0);
  await page.getByRole("link", { name: /Research/ }).click();
  await page.getByRole("button", { name: "Offline fixtures" }).click();
  await expect(find).toHaveCount(1);
  await find.click();
  await expect(find).toBeFocused();
  await page.getByLabel("Import into workspace").selectOption({ index: 1 });
  let writes = 0;
  await page.route("**/histories/*", async (route) => {
    writes++;
    await route.fulfill({ status: 409, body: "{}" });
  });
  await page.getByRole("button", { name: "Import history" }).click();
  await expect(page.getByRole("alert")).toContainText("Conflict");
  await expect(page.getByTestId("messages")).toHaveCount(0);
  expect(writes).toBe(1);
});
