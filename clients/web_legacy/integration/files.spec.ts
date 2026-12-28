import { expect, test, type Page } from "@playwright/test";
import { access } from "./desk";

const origin = process.env.YIWO_REVIEW!;
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

test("review paged files, search, evidence and both sides of a change", async ({
  page,
}) => {
  await access(page, "admin", origin);
  await page.getByRole("button", { name: /Origins/ }).click();
  await button(page, "Review unknown attempt").click();
  const open = button(page, "Browse workspace files");
  await open.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Workspace files" });
  await button(page, "Next page").click();
  await expect(dialog).toContainText("row-79.txt");
  await button(page, "Root").click();
  await button(page, "large.bin").click();
  await expect(dialog).toContainText("Binary file");
  await expect(dialog).toContainText("2097152");
  await expect(dialog.locator("pre")).toHaveCount(0);
  await button(page, "Root").click();
  await button(page, "code/").click();
  await button(page, "a + b.rs").click();
  await expect(dialog.locator("pre")).toContainText("<img src=x>");
  await expect(dialog.locator("img")).toHaveCount(0);
  await expect(dialog.locator("pre strong").first()).toHaveText("fn");
  await button(page, "Next page").click();
  await expect(dialog.locator("pre")).toContainText("tail_marker");
  await dialog.getByRole("searchbox").fill("private_marker");
  await button(page, "Search").click();
  await button(page, "code/a + b.rs").click();
  await expect(dialog.locator("mark")).toHaveText("private_marker");
  await button(page, "Git changes").click();
  await button(page, "Staged · code/a + b.rs").click();
  await expect(dialog.locator("pre")).toContainText("+fn staged");
  await button(page, "Git changes").click();
  await button(page, "Working tree · code/a + b.rs").click();
  await expect(dialog.locator("pre")).toContainText("+fn private_marker");
  await button(page, "Change evidence").click();
  for (const value of [
    "Tool reported",
    "External",
    "Unknown",
    "mixed.txt",
    "Fixture",
  ])
    await expect(dialog).toContainText(value);
  await page.keyboard.press("Escape");
  await expect(open).toBeFocused();
  await expect(button(page, "Close without retry")).toBeDisabled();
});
test("search result pages stay in their original scope", async ({ page }) => {
  await access(page, "admin", origin);
  await page.getByRole("button", { name: /Other session/ }).click();
  await button(page, "Browse workspace files").click();
  await page.getByRole("searchbox").fill("sample");
  await button(page, "Search").click();
  await expect(button(page, "row-00.txt")).toBeVisible();
  await button(page, "Next page").click();
  await expect(button(page, "row-79.txt")).toBeVisible();
  await expect(button(page, "row-00.txt")).toHaveCount(0);
});

test("review inside an unknown attempt without submitting a decision", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_RECOVERY!);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 780 });
  await page.getByRole("button", { name: /Stale generation/ }).click();
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await button(page, "中文").click();
  await button(page, "核对未知尝试").click();
  await button(page, "浏览工作区文件").click();
  await button(page, "same.txt").click();
  await expect(
    page.getByRole("dialog", { name: "工作区文件" }).locator("pre"),
  ).toHaveText("project");
  await page.keyboard.press("Escape");
  await expect(button(page, "关闭跟踪且不重试")).toBeDisabled();
  await expect(button(page, "浏览工作区文件")).toBeFocused();
});

test("a delayed file response cannot restore access after real membership revocation", async ({
  page,
  browser,
}) => {
  await access(page, "member", origin);
  await page.getByRole("link", { name: /Review project/ }).click();
  await button(page, "Browse workspace files").click();
  const search = await page.context().newPage();
  const diff = await page.context().newPage();
  const readers = [page, search, diff];
  for (const tab of [search, diff]) {
    await tab.goto(origin);
    await tab.getByRole("link", { name: /Review project/ }).click();
    await button(tab, "Browse workspace files").click();
    await expect(button(tab, "code/")).toBeVisible();
  }
  await button(page, "code/").click();
  await button(diff, "Git changes").click();
  await search.getByRole("searchbox").fill("private_marker");
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  async function capture(tab: Page, routeName: string, action: string) {
    let acquired!: () => void;
    const ready = new Promise<void>((resolve) => {
      acquired = resolve;
    });
    await tab.route("**/workspaces/*/" + routeName + "?*", async (route) => {
      const response = await route.fetch({
        headers: {
          ...route.request().headers(),
          "Sec-Fetch-Site": "same-origin",
        },
      });
      expect(response.status()).toBe(200);
      acquired();
      await held;
      await route.fulfill({ response });
    });
    await button(tab, action).click();
    await ready;
    await tab.evaluate(() => {
      const view = document.querySelector(".file-review")!;
      const guard = new MutationObserver(() => {
        if (view.querySelector("pre,.review-list"))
          view.setAttribute("data-exposed", "true");
      });
      guard.observe(view, { childList: true, subtree: true });
    });
  }
  await capture(page, "file", "a + b.rs");
  await capture(search, "search", "Search");
  await capture(diff, "git/diff", "Working tree · code/a + b.rs");
  const admin = await browser.newPage();
  try {
    await access(admin, "admin", origin);
    await expect(
      admin.getByRole("link", { name: /Review project/ }),
    ).toBeVisible();
    const status = await admin.evaluate(async (project) => {
      const who = await (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
        )
      ).json();
      return (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/projects/` +
            project +
            "/members/member",
          {
            method: "DELETE",
            headers: {
              "X-CSRF-Token": who.csrfToken,
              "X-Yiwo-Device": who.deviceId,
              "If-Match": '"2"',
              "Idempotency-Key": "remove",
            },
          },
        )
      ).status;
    }, process.env.YIWO_REVIEW_PROJECT!);
    expect(status).toBe(204);
  } finally {
    release();
    await admin.close();
  }
  for (const tab of readers) {
    await expect(tab.getByRole("alert")).toBeVisible();
    await expect(tab.locator("[data-exposed]")).toHaveCount(0);
    await expect(tab.getByText(/private_marker|a \+ b.rs/)).toHaveCount(0);
    await expect(button(tab, "Git changes")).toHaveCount(0);
    await expect(tab.getByRole("searchbox")).toHaveCount(0);
  }
});
