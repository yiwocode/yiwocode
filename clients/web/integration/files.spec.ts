import { writeFileSync, readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { access } from "./desk";

const origin = process.env.YIWO_REVIEW!;
const button = (p: Page, name: string) =>
  p.getByRole("button", { name, exact: true });
const item = (p: Page, name: string) =>
  p.locator("#right .option").filter({ hasText: name });
test("content search stays in scope across pages and both Git patches remain distinct", async ({
  page,
}) => {
  await access(page, "admin", origin);
  await page
    .locator(".thread .entry")
    .filter({ hasText: "Other session" })
    .click();
  await button(page, "Branches and worktrees").click();
  const menu = page.getByRole("dialog");
  await expect(menu).toContainText("Available worktrees");
  await expect(
    menu.getByRole("button", { name: /^New independent worktree/ }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await page.getByLabel("Branch name", { exact: true }).fill("cancelled");
  await button(page, "Cancel").click();
  await expect(menu).toHaveCount(0);
  await expect(button(page, "Branches and worktrees")).toBeFocused();
  await button(page, "Workspace files").click();
  const panel = page.locator("#right");
  await panel.getByText("Search", { exact: true }).click();
  await button(page, "Contents").click();
  const query = page.getByPlaceholder("Search contents");
  await query.fill("sample");
  await query.press("Enter");
  await expect(item(page, "row-00.txt")).toBeVisible();
  await panel.getByText("More", { exact: true }).click();
  await expect(item(page, "row-79.txt")).toBeVisible();
  await expect(item(page, "row-00.txt")).toHaveCount(0);
  await panel.locator("button.tab").first().click();
  await expect(panel).toContainText("+fn staged");
  await expect(panel).toContainText("+fn private_marker");
  await expect(panel.locator("img")).toHaveCount(0);
});
test("a held file from a withdrawn project cannot reappear after revocation", async ({
  page,
  browser,
}) => {
  const admin = await browser.newPage();
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  try {
    await access(admin, "admin", origin);
    await admin.locator("#nav footer .navitem").last().click();
    await admin.locator(".sections").getByText("Members and audit").click();
    await button(admin, "Edit access").click();
    await admin
      .getByRole("combobox", { name: "Member", exact: true })
      .selectOption({ label: "member" });
    const scope = admin.getByLabel("Access scope");
    await expect(scope).toHaveValue("view");
    await scope.selectOption("");
    await access(page, "member", origin);
    await page.locator(".project button").last().click();
    await button(page, "Workspace files").click();
    await item(page, "code").click();
    let received!: () => void;
    const snapshot = new Promise<void>((resolve) => {
      received = resolve;
    });
    await page.route("**/workspaces/*/file?*", async (route) => {
      const response = await route.fetch({
        headers: {
          ...route.request().headers(),
          "Sec-Fetch-Site": "same-origin",
        },
      });
      expect(response.status()).toBe(200);
      received();
      await gate;
      await route.fulfill({ response });
    });
    await item(page, "a + b.rs").click();
    await snapshot;
    await page.evaluate(() => {
      const watch = new MutationObserver(() => {
        if (document.body.textContent?.includes("private_marker"))
          document.body.dataset.exposed = "true";
      });
      watch.observe(document.body, { subtree: true, childList: true });
    });
    await button(admin, "Apply changes").click();
    await expect(admin.getByRole("dialog")).toHaveCount(0);
    release();
    await expect(page.locator("#right")).not.toContainText("a + b.rs");
    await expect(page.locator(".project")).toHaveCount(0, { timeout: 12000 });
    await expect(page.locator("body[data-exposed]")).toHaveCount(0);
  } finally {
    release();
    await admin.close();
  }
});

test("a verified file returns to the same lines and scroll until its version changes", async ({
  page,
}) => {
  const file = process.env.YIWO_READING!;
  const original = readFileSync(file);
  try {
    await access(page, "member", process.env.YIWO_UPLOADS!);
    await page.locator(".thread .entry").first().click();
    await button(page, "Workspace files").click();
    const verified = page.waitForResponse(
      (r) => r.url().includes("/inputs/review?") && r.status() === 200,
    );
    await item(page, "reading.txt").click();
    await verified;
    const panel = page.locator("#right"),
      scroll = panel.locator(".inside");
    await panel.locator(".loc").nth(70).click();
    await panel
      .locator(".loc")
      .nth(72)
      .click({ modifiers: ["Shift"] });
    await expect(panel.locator(".chosen")).toHaveCount(3);
    const y = await scroll.evaluate((el) => el.scrollTop);
    expect(y).toBeGreaterThan(300);
    for (const close of [false, true]) {
      if (close) {
        await button(page, "Close panel").click();
        await button(page, "Workspace files").click();
      } else {
        await panel.locator(".tab").filter({ hasText: "Output" }).click();
        await panel.locator(".tab").filter({ hasText: "Files" }).click();
      }
      await expect(panel.locator(".chosen")).toHaveCount(3);
      await expect.poll(() => scroll.evaluate((el) => el.scrollTop)).toBe(y);
    }
    await button(page, "Close panel").click();
    writeFileSync(file, "updated\n" + original.toString());
    await button(page, "Workspace files").click();
    await expect(panel.locator(".loc").first()).toContainText("updated");
    await panel
      .locator(".loc")
      .first()
      .click({ modifiers: ["Shift"] });
    await expect(panel.locator(".chosen")).toHaveCount(1);
    await expect(panel).toContainText("reading.txt:1–1");
    expect(await scroll.evaluate((el) => el.scrollTop)).toBe(0);
  } finally {
    writeFileSync(file, original);
  }
});
test("read-only mode disables direct branch and worktree creation", async ({
  page,
}) => {
  await access(page, "admin", origin);
  await page
    .locator(".thread .entry")
    .filter({ hasText: "Other session" })
    .click();
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET" && /git|worktree/.test(r.url()))
      writes.push(r.url());
  });
  await button(page, "Session permissions").click();
  await page.locator("#layer .option").filter({ hasText: "Read only" }).click();
  await button(page, "Branches and worktrees").click();
  await page
    .getByText("Manage branches and worktrees", { exact: true })
    .click();
  await page.getByPlaceholder("Branch name").fill("forbidden");
  await expect(button(page, "Create branch")).toBeDisabled();
  await expect(button(page, "Create worktree").first()).toBeDisabled();
  expect(writes).toEqual([]);
});

test("a search beyond the first page selects the verified full line", async ({
  page,
}) => {
  const file = process.env.YIWO_READING!;
  const original = readFileSync(file);
  try {
    writeFileSync(
      file,
      "待处理 shipment item\n".repeat(1249) + "row 1250: confirmed shipment\n",
    );
    await access(page, "member", process.env.YIWO_UPLOADS!);
    await page.locator(".thread .entry").first().click();
    await button(page, "Workspace files").click();
    const panel = page.locator("#right");
    await panel.getByText("Search", { exact: true }).click();
    await button(page, "Contents").click();
    const query = page.getByPlaceholder("Search contents");
    await query.fill("confirmed");
    await query.press("Enter");
    await item(page, "reading.txt").click();
    const line = panel.locator(".loc.match");
    await expect(line).toContainText("row 1250: confirmed shipment");
    await expect(line.locator("mark")).toHaveText("confirmed");
    await expect(line).toBeInViewport();
    await line.click();
    await expect(panel).toContainText("reading.txt:1250–1250");
    await expect(panel.locator(".loc").first().locator(".ln")).toHaveText(
      "1231",
    );
  } finally {
    writeFileSync(file, original);
  }
});
