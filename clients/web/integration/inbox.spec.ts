import { account } from "./desk";
import { test, expect, type Page } from "@playwright/test";
import { access, choose } from "./desk";

const url = process.env.YIWO_INBOX!;
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const inbox = (page: Page) =>
  page.getByRole("button", { name: /^Notifications/ });

async function begin(page: Page) {
  await choose(page);
  await button(page, "Create private session").click();
  await page
    .getByLabel("Message", { exact: true })
    .fill("private fixture message");
  await button(page, "Send").click();
  await expect(button(page, "Allow once")).toBeEnabled();
  return page.getByTestId("session-id").innerText();
}

// Capture delivery without posting to the host desktop.
async function permission(page: Page, value: NotificationPermission) {
  await page.addInitScript((result) => {
    class Notice {
      static permission = "default";
      static async requestPermission() {
        Notice.permission = result;
        document.body.dataset.asked = "yes";
        return result;
      }
      onclick?: () => void;
      constructor(title: string, options?: NotificationOptions) {
        document.body.dataset.notice = JSON.stringify({ title, options });
        document.body.dataset.sent = String(
          Number(document.body.dataset.sent ?? 0) + 1,
        );
        window.addEventListener("follow-notice", () => this.onclick?.(), {
          once: true,
        });
      }
      close() {}
    }
    Object.defineProperty(window, "Notification", { value: Notice });
  }, value);
}

test("denied system permission keeps the inbox and stale approval checks", async ({
  page,
  browser,
}) => {
  await permission(page, "denied");
  await access(page, "member", url);
  const sid = await begin(page);
  await button(page, "Back to projects").click();
  await button(page, "Inbox").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).not.toContainText("private fixture message");
  await button(page, "Enable system notifications").click();
  await expect(dialog).toContainText(
    "In-app notifications are still available",
  );
  await button(page, "Open approval").first().click();
  await expect(page.getByTestId("session-id")).toHaveText(sid);
  await expect(button(page, "Allow once")).toBeEnabled();
  await button(page, "Back to projects").click();
  const other = await browser.newPage();
  try {
    await access(other, "member", url);
    await other
      .getByRole("button", { name: new RegExp(sid.slice(0, 10)) })
      .click();
    await page.context().setOffline(true);
    await button(other, "Deny").click();
    await expect(other.getByText(/turn.interrupted/)).toBeVisible();
    await page.context().setOffline(false);
    let writes = 0;
    page.on("request", (r) => {
      if (r.url().endsWith("/commands")) writes++;
    });
    await button(page, "Inbox").click();
    await button(page, "Open approval").first().click();
    await expect(dialog).toContainText("This request is no longer pending");
    await expect(button(page, "Allow once")).toHaveCount(0);
    expect(writes).toBe(0);
    await page.keyboard.press("Escape");
    await expect(button(page, "Inbox")).toBeFocused();
  } finally {
    await other.close();
  }
});

test("opt-in posts only a generic update and follows a freshly authorized target", async ({
  page,
}) => {
  await permission(page, "granted");
  await access(page, "peer", url);
  await account(page);
  await inbox(page).click();
  await expect(page.locator("body")).not.toHaveAttribute("data-asked", "yes");
  await button(page, "Enable system notifications").click();
  await expect(button(page, "Disable system notifications")).toBeVisible();
  await page.keyboard.press("Escape");
  const sid = await begin(page);
  await button(page, "Back to projects").click();
  await expect(page.locator("body")).toHaveAttribute(
    "data-notice",
    JSON.stringify({ title: "YiwoCode · New activity" }),
    { timeout: 9000 },
  );
  await page.evaluate(() => window.dispatchEvent(new Event("follow-notice")));
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog).not.toContainText("private fixture message");
  await expect(dialog).not.toContainText(sid);
  let attempts = 0;
  await page.route("**/notifications/*/read", async (route) => {
    attempts++;
    const response = await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    expect(response.status()).toBe(200);
    await route.abort();
  });
  await dialog
    .getByRole("listitem")
    .filter({ hasText: "Approval needed" })
    .getByRole("button", { name: "Mark read" })
    .click();
  await expect(
    dialog.getByRole("listitem").filter({ hasText: "Approval needed" }),
  ).toContainText("Read");
  await expect(dialog.getByRole("alert")).toContainText(
    "Read status uncertain",
  );
  expect(attempts).toBe(1);
  await button(page, "Refresh notifications").click();
  await expect(page.locator("body")).toHaveAttribute("data-sent", "1");
  await button(page, "Open approval").click();
  await expect(page.getByTestId("session-id")).toHaveText(sid);
  await expect(button(page, "Allow once")).toBeEnabled();
});

test("Chinese keyboard inbox in dark mode on a narrow screen", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 640 });
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/auth/login", async (route) => {
    await pending;
    await route.continue();
  });
  const sent = page.waitForRequest("**/auth/login");
  try {
    await access(page, "admin", url);
    await sent;
    await page
      .getByRole("button", { name: "Menu", exact: true })
      .press("Enter");
    await expect(page.getByLabel("Theme")).toBeDisabled();
    await expect(button(page, "中文")).toBeDisabled();
  } finally {
    release();
  }
  await page.getByLabel("Theme").selectOption("dark");
  await button(page, "中文").click();
  await expect(page.locator("html")).toHaveCSS(
    "background-color",
    "rgb(30, 31, 33)",
  );
  const launch = page.getByRole("button", { name: /^通知/ });
  await launch.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("暂无通知");
  expect(await dialog.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(
    true,
  );
  await page.keyboard.press("Escape");
  await expect(launch).toBeFocused();
});

const sample = Array.from({ length: 50 }, (_, i) => ({
  id: (i + 1).toString(16).padStart(32, "0"),
  kind: "auth",
  read: false,
  recordedAt: 1700000000,
}));

test("a revoked inbox cursor refreshes from the head only once", async ({
  page,
}) => {
  let stale = 0;
  await page.route("**/api/v1/notifications*", (route) => {
    if (route.request().url().includes("?cursor=")) {
      stale++;
      return route.fulfill({ status: 404 });
    }
    return route.fulfill({
      json: stale
        ? { items: [], nextCursor: null }
        : { items: sample, nextCursor: sample.at(-1)!.id },
    });
  });
  await access(page, "admin", url);
  await account(page);
  await inbox(page).click();
  await button(page, "Older notifications").click();
  await expect(
    page.getByText("No notifications", { exact: true }),
  ).toBeVisible();
  expect(stale).toBe(1);
});

test("polling distinguishes resource and network errors from a lost login", async ({
  page,
}) => {
  let status = 403;
  await page.route("**/api/v1/notifications", (route) =>
    status === 0 ? route.abort() : route.fulfill({ status }),
  );
  await access(page, "admin", url);
  await account(page);
  await inbox(page).click();
  const problem = page.getByRole("dialog").getByRole("alert");
  await expect(problem).toContainText("Unable to verify access");
  status = 0;
  await button(page, "Refresh notifications").click();
  await expect(problem).toContainText("Unable to verify access");
  status = 401;
  await button(page, "Refresh notifications").click();
  await expect(button(page, "Sign out")).toHaveCount(0);
  await expect(page.locator(".desk")).toHaveCount(0);
});

test("marking under a replaced login clears the old desk without posting", async ({
  page,
}) => {
  await page.route("**/api/v1/notifications", (route) =>
    route.fulfill({ json: { items: sample.slice(0, 1), nextCursor: null } }),
  );
  await access(page, "admin", url);
  await account(page);
  await inbox(page).click();
  await expect(button(page, "Mark read")).toBeVisible();
  let writes = 0;
  page.on("request", (req) => {
    if (req.url().endsWith("/read")) writes++;
  });
  await page.route("**/api/v1/auth/browser", async (route) => {
    const response = await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    const identity = await response.json();
    await route.fulfill({
      response,
      json: { ...identity, deviceId: "f".repeat(32) },
    });
  });
  await button(page, "Mark read").click();
  await expect(page.locator(".desk")).toHaveCount(0);
  expect(writes).toBe(0);
});

test("polling never advances the displayed mark-all boundary", async ({
  page,
}) => {
  let arrival = false;
  const first = sample[0]!;
  const newest = {
    ...first,
    id: "a".repeat(32),
    recordedAt: first.recordedAt + 60,
  };
  let posted = "";
  await page.route("**/api/v1/notifications*", (route) => {
    const items = arrival ? [newest, ...sample.slice(0, 49)] : sample;
    return route.fulfill({ json: { items, nextCursor: items.at(-1)!.id } });
  });
  await page.route("**/notifications/*/read-through", (route) => {
    posted = route.request().url();
    return route.fulfill({ json: { through: first.id, read: true } });
  });
  await access(page, "admin", url);
  await account(page);
  await inbox(page).click();
  const scope = page.locator("#read-scope");
  await expect(scope).toContainText("All pages for this account");
  const initial = await scope.innerText();
  const leading = page.locator(".inbox li span").first();
  const incomingTime = await page.evaluate(
    (timestamp) =>
      new Intl.DateTimeFormat("en-US", {
        dateStyle: "short",
        timeStyle: "medium",
      }).format(timestamp * 1000),
    newest.recordedAt,
  );
  arrival = true;
  await expect(leading).toHaveText("Unread · " + incomingTime);
  expect(await scope.innerText()).toBe(initial);
  await button(page, "Mark all read").click();
  await expect.poll(() => posted).toContain("/" + first.id + "/read-through");
});

test("an initially empty inbox excludes the first arrival until refresh", async ({
  page,
}) => {
  let arrived = false;
  await page.route("**/api/v1/notifications*", (route) =>
    route.fulfill({
      json: { items: arrived ? sample.slice(0, 1) : [], nextCursor: null },
    }),
  );
  await access(page, "admin", url);
  await account(page);
  await inbox(page).click();
  await expect(
    page.getByText("No notifications", { exact: true }),
  ).toBeVisible();
  arrived = true;
  await expect(button(page, "Mark read")).toBeVisible();
  await expect(button(page, "Mark all read")).toHaveCount(0);
  await button(page, "Refresh notifications").click();
  await expect(button(page, "Mark all read")).toBeVisible();
});
