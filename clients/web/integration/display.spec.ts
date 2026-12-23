import { test, expect, type Page } from "@playwright/test";
import { access, choose } from "./desk";

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
async function begin(page: Page) {
  await access(page, "member", process.env.YIWO_SWITCH);
  await choose(page);
  await button(page, "Create private session").click();
  await page.getByText("Connected", { exact: true }).waitFor();
  return page.locator(".display-panel");
}
test("snapshot opt-in distinguishes missing, zero and scope across a switch", async ({
  page,
}) => {
  const panel = await begin(page);
  await expect(panel.locator("summary")).toContainText("Unknown");
  await page
    .getByRole("textbox", { name: "Message", exact: true })
    .fill("sample");
  await button(page, "Send").click();
  await expect(panel.locator("summary")).toContainText("84 tokens");
  await panel.locator("summary").press("Enter");
  const list = panel.getByRole("list");
  await expect(list).toContainText("0 USD");
  await expect(list).toContainText("Binding");
  await expect(list).toContainText("Turn");
  await button(page, "Switch provider").click();
  await page.getByLabel("Target profile").selectOption("mock-other");
  await button(page, "Preview transfer").click();
  await button(page, "Confirm switch").click();
  await expect(page.getByText(/Transfer received/)).toBeVisible();
  await expect(panel.locator("summary")).toContainText("Unknown");
  await expect(panel).not.toContainText("84 tokens");
});
test("layout stays local, extensions remain text and snapshots replace atomically", async ({
  page,
}) => {
  let mode = "complete";
  const label = '<img src=x onerror="throw 1">\nfixture';
  const tool = {
    key: "context.part.tools",
    kind: "metric",
    source: "estimated",
    scope: "binding",
    value: 123,
    unit: "tokens",
  };
  await page.route("**/api/v1/sessions/*/snapshot", async (route) => {
    const response = await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    const data = await response.json();
    if (data.display) {
      data.display.items = [
        { ...tool, key: "context.used" },
        tool,
        {
          key: "ext.unfamiliar.notes",
          kind: "widget",
          text: mode === "unsafe" ? "\u001b[1m" : label,
        },
      ];
      if (mode === "complete") data.display.contextCoverage = "complete";
      if (mode === "unsupported") delete data.display;
      if (mode === "stale") data.display.serial = 1;
      if (mode === "clear") data.display.items = [];
    }
    await route.fulfill({ response, json: data });
  });
  const panel = await begin(page);
  const summary = panel.locator("summary");
  await expect(summary).toContainText("Estimated");
  await summary.press("Enter");
  await expect(panel).toContainText("Complete composition");
  const rows = panel.getByRole("listitem");
  const widget = rows.filter({ hasText: "ext.unfamiliar.notes" });
  await expect(widget).toContainText(label);
  await expect(panel.locator("img")).toHaveCount(0);
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET") writes.push(r.method());
  });
  const up = widget.getByRole("button", { name: /Move up/ });
  await up.press("Enter");
  await expect(up).toBeFocused();
  await expect(rows.nth(1)).toContainText("ext.unfamiliar.notes");
  await widget.getByRole("button", { name: /Hide/ }).press("Space");
  await expect(widget.getByRole("button", { name: /Show/ })).toBeFocused();
  await expect(panel).not.toContainText(label);
  expect(writes).toEqual([]);
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toMatch(
    /fixture|unfamiliar|123 tokens/,
  );
  await page.reload();
  await summary.press("Enter");
  await expect(rows.nth(1)).toContainText("ext.unfamiliar.notes");
  await expect(panel).not.toContainText(label);
  await widget.getByRole("button", { name: /Show/ }).click();
  await expect(widget).toContainText(label);
  mode = "partial";
  await expect(panel).toContainText("Partial composition");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 800 });
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await page.getByText("中文", { exact: true }).click();
  await expect(panel).toContainText("估算");
  await expect(panel).toContainText("部分组成");
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(
    360,
  );
  mode = "clear";
  await expect(panel).toContainText("未知");
  await expect(panel).not.toContainText(label);
  mode = "stale";
  await expect(panel).toHaveCount(0);
  mode = "partial";
  await expect(panel).toBeVisible();
  mode = "unsafe";
  await expect(panel).toHaveCount(0);
  mode = "partial";
  await expect(panel).toBeVisible();
  mode = "unsupported";
  await expect(panel).toHaveCount(0);
  await expect(page.getByText("已连接", { exact: true })).toBeVisible();
});

test("room seeds never request private display, disconnect drops it and handoff cannot restore it", async ({
  page,
}) => {
  const reads: boolean[] = [];
  const posts: string[] = [];
  let binding: string | undefined;
  let available = true;
  const marker = "private-widget-fixture";
  page.on("request", (r) => {
    if (r.method() !== "GET") posts.push(r.postData() ?? "");
  });
  await page.route("**/sessions/*/snapshot", async (route) => {
    reads.push(!!route.request().headers()["yiwo-display-kinds"]);
    const response = await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    const data = await response.json();
    binding ??= data.binding.bindingId;
    if (available && data.display && binding === data.binding.bindingId)
      data.display.items = [
        { kind: "widget", key: "ext.private.status", text: marker },
      ];
    await route.fulfill({ response, json: data });
  });
  const panel = await begin(page);
  await expect(panel).toContainText(marker);
  expect(reads.slice(0, 2)).toEqual([false, true]);
  reads.length = 0;
  await page.reload();
  await expect(panel).toContainText(marker);
  expect(reads).toContain(false);
  available = false;
  await page.context().setOffline(true);
  await expect(panel).toHaveCount(0);
  await page.context().setOffline(false);
  await expect(panel).toContainText("Unknown");
  await expect(panel).not.toContainText(marker);
  available = true;
  await expect(panel).toContainText(marker);
  await button(page, "Switch provider").click();
  await page.getByLabel("Target profile").selectOption("mock-other");
  await page.getByLabel("Transfer mode").selectOption("Empty");
  await button(page, "Preview transfer").click();
  await button(page, "Confirm switch").click();
  await expect(page.getByText(/Transfer received/)).toBeVisible();
  await expect(panel).toContainText("Unknown");
  await expect(page.locator("body")).not.toContainText(marker);
  expect(posts.every((p) => !p.includes(marker))).toBe(true);
});
