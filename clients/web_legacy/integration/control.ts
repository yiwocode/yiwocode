import { account } from "./desk.ts";
// A disposable browser device driven by the local PTY integration harness.
// Only synthetic commands and public IDs cross the pipe.
import { createHash } from "node:crypto";
import { createInterface } from "node:readline";
import { chromium, expect, type Page } from "@playwright/test";

const origin = process.env.YIWO_ORIGIN!;
if (!/^http:\/\/127\.0\.0\.1:\d+$/.test(origin))
  throw new Error("Invalid test origin");
const browser = await chromium.launch({
  executablePath: process.env.YIWO_CHROMIUM!,
});
const context = await browser.newContext({ locale: "en-US" });
let page: Page;
async function attach(id: string) {
  page = await context.newPage();
  page.setDefaultTimeout(6000);
  await page.goto(origin);
  await page.locator("main h2").first().waitFor();
  if (await page.getByLabel("Username").count()) {
    await page.getByLabel("Username").fill(process.env.YIWO_VIEWER ?? "admin");
    await page.getByLabel("Password", { exact: true }).fill("fixture-password");
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
  }
  await page.getByRole("button", { name: new RegExp(id.slice(0, 10)) }).click();
  await expect(page.getByTestId("session-id")).toHaveText(id);
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}
async function revoke() {
  let release!: () => void;
  const barrier = new Promise<void>((done) => {
    release = done;
  });
  let entered!: () => void;
  const held = new Promise<void>((done) => {
    entered = done;
  });
  let reads = 0;
  await page.route("**/sessions/*/events?*", async (route) => {
    reads++;
    entered();
    await barrier;
    await route.continue();
  });
  await page.getByText("Reconnect", { exact: true }).click();
  await Promise.race([
    held,
    new Promise((_, reject) =>
      setTimeout(() => reject(new Error("No recovery read")), 5000).unref(),
    ),
  ]);
  const status = await page.evaluate(async () => {
    const data = await (
      await fetch(
        `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
      )
    ).json();
    return (
      await fetch(
        `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/logout`,
        {
          method: "POST",
          headers: {
            "X-CSRF-Token": data.csrfToken,
            "X-Yiwo-Device": data.deviceId,
          },
        },
      )
    ).status;
  });
  const response = page.waitForResponse(
    (r) => r.url().includes("/events?") && r.status() === 401,
  );
  release();
  expect(status).toBe(204);
  await response;
  await expect(page.getByTestId("session-id")).toHaveCount(0);
  await expect(page.getByText("Sign out")).toHaveCount(0);
  const count = reads;
  await page.waitForTimeout(1600);
  expect(reads).toBe(count);
}
// Intercept only the live read for this disposable device. Hold one real
// response past a replacement poll or a revocation to exercise cleanup.
const snapshots = "**/sessions/*/snapshot";
let finish: (() => Promise<void>) | undefined;
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
async function delaySnapshot() {
  const captured = deferred();
  const release = deferred();
  const done = deferred();
  await page.route(
    snapshots,
    async (route) => {
      const response = await route.fetch({
        headers: {
          ...route.request().headers(),
          "Sec-Fetch-Site": "same-origin",
        },
      });
      expect(response.status()).toBe(200);
      captured.resolve();
      await release.promise;
      try {
        await route.fulfill({ response });
      } finally {
        done.resolve();
      }
    },
    { times: 1 },
  );
  await captured.promise;
  finish = async () => {
    release.resolve();
    await done.promise;
    finish = undefined;
  };
}

async function replacements(arg: string) {
  const views = JSON.parse(arg) as {
    items: { text?: string }[];
    visible: string[];
    absent: string[];
  }[];
  let index = 0;
  await page.route(snapshots, async (route) => {
    const response = await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    const data = await response.json();
    const frame = views[index]!;
    data.display.items = frame.items;
    delete data.display.contextCoverage;
    await route.fulfill({ response, json: data });
  });
  const panel = page.locator(".display-panel");
  for (const [i, view] of views.entries()) {
    index = i;
    await page.getByRole("button", { name: "Reconnect", exact: true }).click();
    const rows = panel.locator("li");
    await expect(rows).toHaveCount(view.items.length);
    for (const name of view.visible) await expect(panel).toContainText(name);
    for (const name of view.absent) await expect(panel).not.toContainText(name);
  }
  await page.unroute(snapshots);
  await page.getByRole("button", { name: "Reconnect", exact: true }).click();
  await expect(panel).toContainText("Active");
}

async function gitPreview(action: string) {
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  await button("Refresh Git").click();
  const label = page.getByLabel("Local branch", { exact: true });
  await expect(label).toBeVisible();
  if (action === "branchCreate" || action === "branchSwitch") {
    await label.fill("topic");
    if (action === "branchCreate")
      await page.getByLabel("Start point").fill("managed");
  } else {
    const side = action === "stage" ? "Worktree" : "Staged";
    await page.getByLabel(side + " · file", { exact: true }).check();
    if (action === "commit")
      await page.getByLabel("Commit message").fill("confirmed\n\nsecond line");
  }
  const verb =
    action === "branchCreate"
      ? "creation"
      : action === "branchSwitch"
        ? "switch"
        : action;
  const response = page.waitForResponse("**/git/preview");
  await button("Preview " + verb).click();
  const view = await (await response).json();
  await expect(button("Confirm Git change")).toBeVisible();
  if (action === "commit") {
    const panel = page.getByRole("dialog");
    await expect(panel).toContainText(view.treeId);
    await expect(panel).toContainText("+approved");
    await expect(panel).not.toContainText("unapproved");
  }
  return {
    plan: view.plan,
    head: view.head,
    tree: view.treeId,
    author: view.author,
    index: view.indexDigest,
    worktree: view.worktreeDigest,
  };
}

async function gitConfirm(drop: boolean) {
  const actions = "**/git/actions";
  const receipts = "**/git/actions/*";
  let digest = "";
  let writes = 0;
  let reads = 0;
  let status = 0;
  const hash = (value: string) =>
    createHash("sha256").update(value).digest("hex");
  await page.route(actions, async (route) => {
    writes++;
    const headers = route.request().headers();
    digest = hash(headers["idempotency-key"]!);
    const response = await route.fetch({
      headers: { ...headers, "Sec-Fetch-Site": "same-origin" },
    });
    status = response.status();
    if (drop) await route.abort();
    else await route.fulfill({ response });
  });
  await page.route(receipts, async (route) => {
    reads++;
    expect(hash(route.request().url().split("/").at(-1)!)).toBe(digest);
    await route.continue();
  });
  try {
    const confirm = page.getByRole("button", {
      name: "Confirm Git change",
      exact: true,
    });
    await confirm.click();
    if (drop)
      await expect(
        page.getByText("Git change completed", { exact: true }),
      ).toBeVisible();
    else
      await expect(page.getByRole("alert")).toContainText("Check for changes");
    await expect(confirm).toHaveCount(0);
    expect([status, writes, reads]).toEqual([
      drop ? 200 : 409,
      1,
      drop ? 1 : 0,
    ]);
    return digest;
  } finally {
    await page.unroute(actions);
    await page.unroute(receipts);
  }
}

async function confirmPolicy() {
  await page
    .getByLabel("Current password", { exact: true })
    .fill("fixture-password");
  await page
    .getByRole("button", { name: "Confirm and save", exact: true })
    .click();
}

async function savePolicy() {
  await page
    .getByRole("button", { name: "Review changes", exact: true })
    .click();
  await confirmPolicy();
  await expect(page.getByText("Settings saved", { exact: true })).toBeVisible();
}

async function verifyLimits() {
  for (const key of ["activeTurns", "residentAgents", "idleMinutes"]) {
    const hint = page.locator("#policy-" + key);
    await expect(
      hint.getByText("Effective · 1", { exact: true }),
    ).toBeVisible();
    await expect(hint.getByText("Saved · 1", { exact: true })).toBeVisible();
  }
}

const exactButton = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function login(page: Page, name: string) {
  await page.getByLabel("Username").fill(name);
  await page.getByLabel("Password", { exact: true }).fill("fixture-password");
  await exactButton(page, "Sign in").click();
  await expect(page.locator(".site .avatar")).toHaveText(name);
}

async function beforeRead(page: Page, origin: string, seconds: number) {
  page.setDefaultTimeout(6000);
  await page.goto(origin);
  await login(page, "admin");
  await account(page);
  await exactButton(page, "中文").press("Enter");
  await page.getByLabel("主题", { exact: true }).selectOption("dark");
  await expect(page.locator("html")).toHaveCSS(
    "background-color",
    "rgb(30, 31, 33)",
  );
  await exactButton(page, "通知 · 1").press("Enter");
  const item = page.locator(".inbox li");
  await expect(item).toHaveCount(1);
  const when = new Intl.DateTimeFormat("zh-CN", {
    dateStyle: "short",
    timeStyle: "medium",
    timeZone: "America/Los_Angeles",
  }).format(new Date(seconds * 1000));
  await expect(item).toContainText("轮次已完成");
  await expect(item).toContainText("未读 · " + when);
  await page.context().setOffline(true);
}

async function afterRead(page: Page) {
  await page.context().setOffline(false);
  await exactButton(page, "刷新通知").click();
  await expect(page.locator(".inbox li")).toHaveCount(1);
  await expect(page.locator(".inbox li")).toContainText("已读 ·");
  await expect(exactButton(page, "标为已读")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(exactButton(page, "通知")).toBeFocused();
  await expect(page.getByLabel("主题", { exact: true })).toHaveValue("dark");
}

async function switchAccounts(page: Page) {
  await exactButton(page, "退出登录").click();
  await login(page, "peer");
  await account(page);
  await expect(page.getByLabel("Theme", { exact: true })).toHaveValue("system");
  await expect(page.locator("html")).toHaveCSS(
    "background-color",
    "rgb(255, 255, 255)",
  );
  await exactButton(page, "Notifications").click();
  await expect(
    page.getByText("No notifications", { exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await exactButton(page, "Sign out").click();
  await login(page, "admin");
  await account(page);
  await expect(page.getByLabel("主题", { exact: true })).toHaveValue("dark");
  // The explicit logout added one new auth alert. The old success stays read.
  await exactButton(page, "通知 · 1").click();
  const success = page.locator(".inbox li").filter({ hasText: "轮次已完成" });
  await expect(success).toContainText("已读 ·");
  await expect(success.getByRole("button", { name: "标为已读" })).toHaveCount(
    0,
  );
}

async function command(op: string, arg: string) {
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const panel = () => page.locator(".display-panel");
  switch (op) {
    case "preferences-open":
      page = await browser.newPage({
        locale: "en-US",
        timezoneId: "America/Los_Angeles",
        colorScheme: "light",
      });
      await beforeRead(page, origin, Number(arg));
      break;
    case "preferences-online":
      await afterRead(page);
      break;
    case "preferences-switch":
      await switchAccounts(page);
      break;
    case "policy-open":
    case "git-open":
      page = await context.newPage();
      page.setDefaultTimeout(6000);
      await page.goto(origin);
      await page.getByLabel("Username").fill("admin");
      await page
        .getByLabel("Password", { exact: true })
        .fill("fixture-password");
      await button("Sign in").click();
      if (op === "policy-open") {
        await account(page);
        await button("Server settings").click();
        await expect(page.getByText("Server · Revision 1")).toBeVisible();
        await page.getByLabel("Active turns", { exact: true }).fill("6");
        await button("Review changes").click();
        await expect(
          page.getByText("Projected limit · 2", { exact: true }),
        ).toBeVisible();
        break;
      }
      await page.getByRole("link", { name: /example ·/ }).click();
      await button("Manage Git").click();
      await expect(
        page.getByLabel("Local branch", { exact: true }),
      ).toBeVisible();
      break;
    case "policy-stale": {
      let writes = 0;
      page.on("request", (r) => {
        if (r.method() === "PATCH") writes++;
      });
      await confirmPolicy();
      await page
        .getByRole("alert")
        .or(page.getByText("Settings saved", { exact: true }))
        .waitFor();
      if (writes) return writes;
      await expect(page.getByRole("alert")).toContainText("Conflict");
      await expect(page.getByText("Server · Revision 1")).toBeVisible();
      await expect(
        page.getByLabel("Active turns", { exact: true }),
      ).toHaveValue("6");
      await expect(page.locator("#policy-activeTurns")).toContainText(
        "Host limit 8",
      );
      return writes;
    }
    case "policy-lower":
      for (const name of [
        "Active turns",
        "Resident agents",
        "Idle minutes",
        "Grace seconds",
      ]) {
        await page.getByLabel(name, { exact: true }).fill("1");
      }
      await savePolicy();
      await verifyLimits();
      break;
    case "policy-reload":
      await button("Close settings").click();
      await expect(button("Server settings")).toBeFocused();
      await account(page);
      await button("Server settings").click();
      await expect(page.getByText("Server · Revision 2")).toBeVisible();
      await verifyLimits();
      await expect(page.locator("#policy-disconnect")).toContainText(
        "Effective · Continue",
      );
      break;
    case "policy-interrupt":
      await page
        .getByLabel("Last controller leaves", { exact: true })
        .selectOption("interrupt");
      await savePolicy();
      await expect(page.locator("#policy-disconnect")).toContainText(
        "Effective · Interrupt after grace",
      );
      await expect(
        page.locator("#policy-disconnectGraceSeconds"),
      ).toContainText("Effective · 1");
      break;
    case "git-preview":
      return gitPreview(arg);
    case "git-confirm":
      return gitConfirm(arg === "drop");
    case "private":
      await expect(panel()).toContainText("Private turn note");
      await expect(panel()).toContainText("60000 tokens");
      await expect(panel()).toContainText("Partial composition");
      break;
    case "replacements":
      await replacements(arg);
      break;
    case "delay":
      await delaySnapshot();
      break;
    case "restricted":
      await expect(page.locator("[data-seq]")).not.toHaveCount(0);
      await expect(panel()).toContainText("Active");
      await expect(panel()).not.toContainText(
        /Private turn note|tokens|ext.mock.note/,
      );
      expect(await page.locator(".activity").innerText()).not.toContain(
        "tokens",
      );
      break;
    case "answer":
      await page.getByLabel(/Requested input/).fill("ordinary");
      await button("Submit input").click();
      await expect(page.getByLabel(/Requested input/)).toHaveCount(0);
      break;
    case "allow":
      await button("Allow once").click();
      await expect(button("Switch provider")).toBeEnabled();
      await expect(panel()).toContainText("84 tokens");
      await expect(panel()).not.toContainText("Private turn note");
      break;
    case "switch": {
      await button("Switch provider").click();
      await page.getByLabel("Target profile").selectOption("mock-alt");
      await button("Preview transfer").click();
      const transfer = JSON.parse(
        await page.getByTestId("transfer").innerText(),
      );
      expect(transfer.mode).toBe("Summary");
      expect(JSON.stringify(transfer)).not.toMatch(
        /Private turn note|ext.mock|60000/,
      );
      await button("Confirm switch").click();
      await expect(page.getByText(/Transfer received/)).toBeVisible();
      await expect(panel()).toContainText("Unknown");
      return createHash("sha256")
        .update(JSON.stringify(transfer))
        .digest("hex");
    }
    case "totals": {
      await button("Reconnect").click();
      await expect(panel()).toContainText("84 tokens");
      const records = JSON.parse(arg) as string[][];
      const rows = page
        .locator("[data-seq]")
        .filter({ hasText: "turn.completed" });
      await expect(rows).toHaveCount(records.length);
      for (const [i, record] of records.entries()) {
        for (const field of record)
          await expect(rows.nth(i)).toContainText(field);
      }
      await expect(page.locator(".activity")).not.toContainText(
        "Private turn note",
      );
      break;
    }
    case "removed":
      await button("Reconnect").click();
      await expect(page.getByTestId("session-id")).toHaveCount(0);
      if (!finish) throw new Error("No held response");
      await finish();
      await expect(page.getByTestId("session-id")).toHaveCount(0);
      await expect(panel()).toHaveCount(0);
      break;

    case "attach":
      await attach(arg);
      break;
    case "send":
      await page
        .getByRole("textbox", { name: "Message", exact: true })
        .fill(arg);
      await page.getByRole("button", { name: "Send", exact: true }).click();
      await expect(
        page.getByRole("button", { name: "Interrupt" }),
      ).toBeEnabled();
      break;

    case "interrupt":
      await page
        .getByRole("button", { name: "Interrupt", exact: true })
        .click();
      break;
    case "cursor":
      await expect(page.getByTestId("cursor")).toHaveText(
        "Through event " + arg,
      );
      return page
        .locator("[data-item]")
        .evaluateAll((rows) =>
          rows.map((row) => row.getAttribute("data-item")),
        );
    case "close":
      await page.close();
      break;
    case "read": {
      await expect(page.getByTestId("cursor")).toHaveText(
        "Through event " + arg,
      );
      const count = Number(arg) / 17;
      await expect(page.getByTestId("messages").locator("pre")).toHaveText(
        ["first", "Mock reply.", "second", "Mock reply."].slice(0, count * 2),
      );
      await expect(
        page.locator("[data-seq]").filter({ hasText: "turn.completed" }),
      ).toHaveCount(count);
      return page
        .locator("[data-item]")
        .evaluateAll((rows) =>
          rows.map((row) => row.getAttribute("data-item")),
        );
    }
    case "revoke":
      await revoke();
      break;
    default:
      throw new Error("Unknown test action");
  }
  return true;
}
try {
  for await (const line of createInterface({ input: process.stdin })) {
    const [op, ...parts] = line.split(" ");
    const arg = parts.join(" ");
    if (op === "exit") break;
    process.stdout.write(
      JSON.stringify(await command(op ?? "", arg ?? "")) + "\n",
    );
  }
} catch {
  process.exitCode = 1;
} finally {
  process.stdin.destroy();
  await browser.close();
}
