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
  await page.locator("#nav, [name=username]").first().waitFor();
  if (await page.getByLabel("Username").count()) {
    await page.getByLabel("Username").fill(process.env.YIWO_VIEWER ?? "admin");
    await page.getByLabel("Password", { exact: true }).fill("fixture-password");
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
  }

  const session = page.locator('[data-pane="' + id + '"]');
  await page.locator('[data-thread="' + id + '"] .entry').click();
  await expect(session).toBeVisible();
  await expect(session.getByText("Connecting…")).toHaveCount(0);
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
  await expect(page.locator("[data-pane]")).toHaveCount(0);
  await expect(page.getByText("Sign out")).toHaveCount(0);
  const count = reads;
  await page.waitForTimeout(1600);
  expect(reads).toBe(count);
}

async function enterAccount(name: string) {
  await page.locator("[name=username]").fill(name);
  await page.locator("[name=password]").fill("fixture-password");
  await page.locator(".login .primary").click();
  await page.locator("#nav").waitFor();
}
async function leaveAccount() {
  await page.locator(".account").click();
  await page.getByText(/^(退出登录|Sign out)$/).click();
  await page.locator("[name=username]").waitFor();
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
    const confirm = page.getByRole("dialog").last().locator("button.primary");
    await confirm.click();
    if (drop) {
      await expect(confirm).toHaveCount(0);
      await expect(page.locator("#notice")).toContainText("completed");
    } else {
      await expect(
        page.getByRole("dialog").last().getByRole("alert"),
      ).toContainText("The checkout, index or write conditions changed");
      await expect(confirm).toBeDisabled();
      await page.getByRole("dialog").last().getByText("Cancel").click();
    }
    expect([status, writes, reads]).toEqual([
      drop ? 200 : 409,
      1,
      drop ? 1 : 0,
    ]);
    // Complete the post-action workspace refresh before the harness
    // starts a separate competing preview.
    await page.getByLabel("Close panel").click();
    await expect(page.locator("#right .inside")).toHaveCount(0);
    await page.waitForLoadState("networkidle");
    return digest;
  } finally {
    await page.unroute(actions);
    await page.unroute(receipts);
  }
}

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
  const panel = page.locator("[data-readings]");
  for (const [i, view] of views.entries()) {
    index = i;
    // The active turn polls on its own. Starting another refresh here can
    // supersede a request while the browser is still fulfilling it.
    const rows = panel.locator(
      ".card .row, [data-metric], .legend [data-context]",
    );
    await expect(rows).toHaveCount(view.items.length);
    for (const name of view.visible) await expect(panel).toContainText(name);
    for (const name of view.absent) await expect(panel).not.toContainText(name);
  }
  await page.unrouteAll({ behavior: "wait" });
  await page
    .getByRole("button", { name: "Refresh readings", exact: true })
    .click();
  await expect(panel).toContainText("Active");
}

async function readings() {
  if (!(await page.locator("[data-readings]").isVisible()))
    await page.getByLabel("Run details and context").click();
  return page.locator("[data-readings]");
}
async function gitPreview(action: string) {
  if (await page.getByLabel("Close panel").isVisible())
    await page.getByLabel("Close panel").click();
  await page.locator("#nav").waitFor();
  const reply = page.waitForResponse("**/git/preview");
  if (action.startsWith("branch")) {
    await page.getByLabel("Branches and worktrees").click();
    await page
      .getByRole("button", { name: "Manage branches and worktrees" })
      .click();
    if (action === "branchCreate") {
      await page.getByLabel("Start from").selectOption("managed");
      await page.getByPlaceholder("Branch name").fill("topic");
      await page
        .getByRole("button", { name: "Create branch", exact: true })
        .click();
    } else
      await page
        .getByText("topic", { exact: true })
        .filter({ visible: true })
        .first()
        .click();
  } else {
    await page.getByLabel("View changes").click();
    if (action === "commit") {
      await page.locator(".commitbar .neutral").click();
      await page
        .getByPlaceholder("Commit message")
        .fill("confirmed\n\nsecond line");
      await page.getByText("Review commit", { exact: true }).click();
    } else {
      const row = page
        .locator(".patchTop")
        .filter({ has: page.getByText("file", { exact: true }) });
      await row
        .getByLabel(action === "stage" ? "Stage file" : "Unstage", {
          exact: true,
        })
        .click();
    }
  }
  const view = await (await reply).json();
  const dialog = page.getByRole("dialog").last();
  await expect(dialog.locator("button.primary")).toBeEnabled();
  if (action === "commit") {
    await expect(dialog).toContainText(view.treeId);
    await expect(dialog).toContainText("+approved");
    await expect(dialog).not.toContainText("unapproved");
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
async function command(op: string, arg: string) {
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const policyField = (name: string) => page.getByLabel(name, { exact: true });
  const policyOpen = async () => {
    await page.locator("#nav footer .navitem").last().click();
    await page.locator(".sections").getByText("Run policy").click();
  };
  const policyConfirm = async () => {
    await policyField("Current password").fill("fixture-password");
    await button("Confirm").click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  };
  const policySave = async () => {
    await button("Review changes").click();
    await policyConfirm();
    await expect(button("Review changes")).toBeDisabled();
  };
  const limits = [
    "Concurrent turns",
    "Resident agents",
    "Idle timeout (minutes)",
    "Grace period (seconds)",
  ];
  const verifyLimits = async () => {
    for (const key of limits.slice(0, 3)) {
      const row = page.locator(".pref").filter({ has: policyField(key) });
      await expect(row).toContainText("Effective · 1");
      await expect(row).toContainText("Saved · 1");
    }
  };
  switch (op) {
    case "git-open":
      page = await context.newPage();
      page.setDefaultTimeout(4000);
      await page.goto(origin);
      await enterAccount("admin");
      break;
    case "git-protected": {
      await page.getByLabel("View changes").click();
      const row = page
        .locator(".patchTop")
        .filter({ has: page.getByText("file", { exact: true }) });
      await expect(row.getByLabel("Unstage", { exact: true })).toBeDisabled();
      await page.getByLabel("Close panel").click();
      await expect(page.locator("#right .inside")).toHaveCount(0);
      break;
    }
    case "git-preview":
      return gitPreview(arg);
    case "git-confirm":
      return gitConfirm(arg === "drop");
    case "policy-open":
      page = await context.newPage();
      page.setDefaultTimeout(4500);
      await page.goto(origin);
      await enterAccount("admin");
      await policyOpen();
      await expect(page.getByText("Server revision · 1")).toBeVisible();
      await policyField("Concurrent turns").fill("6");
      await button("Review changes").click();
      await expect(page.getByText("Projected limit · 2")).toBeVisible();
      break;
    case "policy-stale": {
      let writes = 0;
      page.on("request", (r) => {
        if (r.method() === "PATCH") writes++;
      });
      await policyConfirm();
      await expect(page.getByRole("alert")).toContainText("Conflict");
      await expect(policyField("Concurrent turns")).toHaveValue("6");
      await expect(
        page.locator(".pref").filter({ has: policyField("Concurrent turns") }),
      ).toContainText("Host limit 8");
      return writes;
    }
    case "policy-lower":
      for (const key of limits) await policyField(key).fill("1");
      await policySave();
      await verifyLimits();
      break;
    case "policy-reload":
      await page.keyboard.press("Escape");
      await policyOpen();
      await expect(page.getByText("Server revision · 2")).toBeVisible();
      await verifyLimits();
      await expect(policyField("On disconnect")).toHaveValue("continue");
      break;
    case "policy-interrupt":
      await policyField("On disconnect").selectOption("interrupt");
      await policySave();
      await expect(policyField("On disconnect")).toHaveValue("interrupt");
      await expect(policyField(limits[3]!)).toHaveValue("1");
      break;
    case "preferences-open": {
      page = await browser.newPage({
        locale: "en-US",
        timezoneId: "America/Los_Angeles",
        colorScheme: "light",
      });
      page.setDefaultTimeout(5000);
      await page.goto(origin);
      await enterAccount("admin");
      await page.locator("#nav footer .navitem").last().click();
      await page
        .getByLabel("Language", { exact: true })
        .selectOption("zh-Hans");
      await page.locator(".sections .navitem").nth(1).click();
      await page.locator(".swatch").nth(1).click();
      await expect(page.locator("html")).toHaveClass(/dark/);
      await page.keyboard.press("Escape");
      await page
        .locator("#nav .navitem")
        .filter({ hasText: "收件箱" })
        .press("Enter");
      const item = page.locator('[data-alert="success"]');
      const when = new Intl.DateTimeFormat("zh-CN", {
        dateStyle: "short",
        timeStyle: "medium",
        timeZone: "America/Los_Angeles",
      }).format(new Date(Number(arg) * 1000));
      await expect(item).toContainText("已完成 · 未读 · " + when);
      await page.context().setOffline(true);
      break;
    }
    case "preferences-online":
      await page.context().setOffline(false);
      await page.getByText("刷新通知").click();
      await button("全部动态").click();
      await expect(page.locator('[data-alert="success"]')).toContainText(
        "已读 ·",
      );
      await page.keyboard.press("Escape");
      await expect(
        page.locator("#nav .navitem").filter({ hasText: "收件箱" }),
      ).toBeFocused();
      await expect(page.locator("html")).toHaveClass(/dark/);
      break;
    case "preferences-switch":
      await leaveAccount();
      await enterAccount("peer");
      await expect(page.locator("html")).not.toHaveClass(/dark/);
      await page.getByText("Inbox", { exact: true }).click();
      await expect(page.getByText("No pending notifications.")).toBeVisible();
      await button("All activity").click();
      await expect(page.getByText("No notifications")).toBeVisible();
      await page.keyboard.press("Escape");
      await leaveAccount();
      await enterAccount("admin");
      await expect(page.locator("html")).toHaveClass(/dark/);
      await page.getByText("收件箱", { exact: true }).click();
      await button("全部动态").click();
      await expect(page.locator('[data-alert="success"]')).toContainText(
        "已读 ·",
      );
      await expect(page.locator('[data-alert="auth"]').first()).toContainText(
        "未读 ·",
      );
      break;
    case "private": {
      const panel = await readings();
      await expect(panel).toContainText("Private turn note");
      await expect(panel).toContainText("60000 tokens");
      await expect(panel).toContainText("Partial composition");
      break;
    }
    case "restricted": {
      const panel = await readings();
      await expect(panel).toContainText("Active");
      await expect(page.locator("body")).not.toContainText(
        /Private turn note|60000 tokens|ext.mock.note/,
      );
      break;
    }
    case "delay":
      await delaySnapshot();
      break;
    case "replacements":
      await replacements(arg);
      break;
    case "removed":
      await button("Refresh readings").click();
      await expect(page.locator("[data-pane]")).toHaveCount(0);
      if (!finish) throw Error("No held snapshot");
      await finish();
      await expect(page.locator("[data-pane],[data-readings]")).toHaveCount(0);
      break;
    case "totals": {
      const panel = await readings();
      await expect(panel).toContainText("84 tokens");
      const records = JSON.parse(arg) as string[][];
      const rows = page.locator("#right [data-seq]");
      await expect(rows).toHaveCount(records.length);
      for (const [i, record] of records.entries()) {
        const row = rows.nth(i);
        await row.locator("summary").click();
        for (const field of record.slice(0, 3))
          await expect(row).toContainText(field);
        const metrics = row.locator(".row");
        await expect(metrics).toHaveCount(record.length - 3);
        for (const field of record.slice(3)) {
          const [key, scope, count, unit, method] = field.split(" ");
          const metric = metrics.filter({
            hasText: new RegExp(key + " " + scope, "i"),
          });
          await expect(metric).toHaveCount(1);
          await expect(metric).toContainText(
            new RegExp(method + " · " + count + " " + unit, "i"),
          );
        }
      }
      await expect(page.locator("body")).not.toContainText("Private turn note");
      break;
    }
    case "switch": {
      await button("Switch provider").click();
      await page.locator(".option").filter({ hasText: "mock-alt" }).click();
      await button("Preview").click();
      const transfer = JSON.parse(
        await page.getByRole("dialog").locator("pre").innerText(),
      );
      expect(transfer.mode).toBe("Summary");
      expect(JSON.stringify(transfer)).not.toMatch(
        /Private turn note|ext.mock|60000/,
      );
      await button("Confirm handoff").click();
      await expect(page.getByRole("dialog")).toHaveCount(0);
      await expect(page.locator("[data-pane]")).toBeVisible();
      await expect(await readings()).toContainText("Unknown");
      return createHash("sha256")
        .update(JSON.stringify(transfer))
        .digest("hex");
    }
    case "attach":
      await attach(arg);
      break;
    case "send":
      await page.locator(".box textarea").fill(arg);
      await button("Send message").click();
      await expect(button("Stop run")).toBeEnabled();
      break;
    case "interrupt":
      {
        await button("Stop run").click();
        await button("Confirm stop").click();
      }
      break;
    case "close":
      await page.close();
      break;
    case "revoke":
      await revoke();
      break;
    case "cursor":
    case "read": {
      const count = Number(arg) / 17;
      if (op === "read") {
        await expect(
          page.locator(
            ".conversation .user .requestText,.conversation .replyText",
          ),
        ).toHaveText(
          ["first", "Mock reply.", "second", "Mock reply."].slice(0, count * 2),
        );
        await expect(
          page
            .locator(".responseActions small")
            .or(page.getByText("Completed", { exact: true })),
        ).toHaveCount(count);
      }
      await expect(page.locator("[data-pane]")).toHaveAttribute(
        "data-through",
        arg,
      );
      return page
        .locator("[data-item]")
        .evaluateAll((rows) =>
          rows.map((row) => row.getAttribute("data-item")),
        );
    }
    case "allow": {
      await button("Allow once").click();
      await expect(button("Allow once")).toHaveCount(0);
      const panel = page.locator("[data-readings]");
      if (await panel.isVisible()) {
        await expect(panel).toContainText("84 tokens");
        await expect(panel).not.toContainText("Private turn note");
        await expect(button("Switch provider")).toBeEnabled();
      }
      break;
    }
    case "answer":
      await page.getByLabel("Requested input").fill("ordinary");
      await button("Reply").click();
      await expect(button("Reply")).toHaveCount(0);
      break;
    default:
      throw new Error("Unknown test action");
  }
  return true;
}
try {
  for await (const line of createInterface({ input: process.stdin })) {
    const [op, ...parts] = line.split(" ");
    if (op === "exit") break;
    process.stdout.write(
      JSON.stringify(await command(op ?? "", parts.join(" "))) + "\n",
    );
  }
} catch (error) {
  console.error(error instanceof Error ? error.name : "Browser control failed");
  process.exitCode = 1;
} finally {
  process.stdin.destroy();
  await browser.close();
}
