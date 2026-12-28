import { test, expect, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { access } from "./desk";

const origin = process.env.YIWO_CONTROLS!;
const repo = process.env.YIWO_REPO!;
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
function git(...args: string[]) {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
  );
  return execFileSync("git", args, {
    cwd: repo,
    timeout: 8000,
    encoding: "utf8",
    env: {
      ...env,
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : "/dev/null",
    },
  }).trim();
}
async function select(page: Page, user = "admin") {
  await access(page, user, origin);
  await page.getByRole("link", { name: /Controls ·/ }).click();
  await expect(button(page, "Browse workspace files")).toBeVisible();
}
test("read-only members cannot open Git controls", async ({ page }) => {
  await select(page, "member");
  await expect(button(page, "Manage Git")).toHaveCount(0);
});
test("managed registrations survive reopening and dirty removal is rejected", async ({
  page,
}) => {
  await select(page);
  const open = button(page, "Manage Git");
  await open.press("Enter");
  await page.getByLabel("Worktree branch", { exact: true }).fill("clean");
  await page.getByLabel("Expected commit").fill(git("rev-parse", "HEAD"));
  await button(page, "Review creation").click();
  await button(page, "Confirm creation").click();
  await expect(
    page.getByText("Worktree created", { exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(open).toBeFocused();
  await open.click();
  const list = page.getByRole("combobox", {
    name: "Managed worktree",
    exact: true,
  });
  await list.selectOption({ label: "clean" });
  await button(page, "Review removal").click();
  await button(page, "Confirm removal").click();
  await expect(
    page.getByText("Worktree removed", { exact: true }),
  ).toBeVisible();
  await button(page, "Refresh Git").click();
  await list.selectOption({ label: "dirty" });
  await button(page, "Review removal").click();
  await button(page, "Confirm removal").click();
  await expect(page.getByRole("alert")).toContainText("Check for changes");
  expect(readFileSync(process.env.YIWO_MARKER!, "utf8")).toBe("preserve");
  expect(git("worktree", "list", "--porcelain")).toContain("refs/heads/dirty");
});
test("confirm exact plans, discard stale consent and query a lost commit response", async ({
  page,
}) => {
  await select(page);
  await button(page, "Manage Git").click();
  const click = (name: string) => button(page, name).click();
  const confirm = () => click("Confirm Git change");
  const refresh = async () => {
    await expect(
      page.getByText("Git change completed", { exact: true }),
    ).toBeVisible();
    await click("Refresh Git");
  };
  const branch = page.getByLabel("Local branch", { exact: true });
  await branch.fill("topic");
  await click("Preview creation");
  await confirm();
  await refresh();
  expect(git("branch", "--show-current")).toBe("main");
  await branch.fill("topic");
  await click("Preview switch");
  await confirm();
  await refresh();
  expect(git("branch", "--show-current")).toBe("topic");
  writeFileSync(join(repo, "file"), "approved\n");
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "Refresh Git" })
    .click();
  await page.getByLabel("Worktree · file", { exact: true }).check();
  await click("Preview stage");
  await expect(page.getByRole("dialog")).toContainText("+approved");
  await confirm();
  await refresh();
  await page.getByLabel("Staged · file", { exact: true }).check();
  await click("Preview unstage");
  await confirm();
  await refresh();
  expect(git("diff", "--cached", "--name-only")).toBe("");
  await page.getByLabel("Worktree · file", { exact: true }).check();
  await click("Preview stage");
  await confirm();
  await refresh();
  const message = page.getByLabel("Commit message");
  await message.fill("first");
  await page.getByLabel("Staged · file", { exact: true }).check();
  await click("Preview commit");
  await expect(page.getByRole("dialog")).toContainText("web@example.invalid");
  writeFileSync(join(repo, "other"), "external\n");
  git("add", "other");
  const before = git("rev-parse", "HEAD");
  await confirm();
  await expect(page.getByRole("alert")).toContainText("Check for changes");
  await expect(button(page, "Confirm Git change")).toHaveCount(0);
  expect(git("rev-parse", "HEAD")).toBe(before);
  await click("Refresh Git");
  await message.fill("exact\n\nline 2");
  await page.getByLabel("Staged · file", { exact: true }).check();
  await expect(button(page, "Preview commit")).toBeDisabled();
  await page.getByLabel("Staged · other", { exact: true }).check();
  await click("Preview commit");
  await expect(page.getByRole("dialog")).toContainText("+external");
  let writes = 0;
  let queries = 0;
  page.on("request", (r) => {
    if (r.url().includes("/git/actions/")) queries++;
  });
  await page.route("**/git/actions", async (route) => {
    writes++;
    const reply = await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    expect(reply.status()).toBe(200);
    await route.abort();
  });
  await confirm();
  await expect(
    page.getByText("Git change completed", { exact: true }),
  ).toBeVisible();
  await expect(page.getByRole("dialog")).toContainText(
    git("rev-parse", "HEAD"),
  );
  expect(git("rev-parse", "HEAD^")).toBe(before);
  expect(git("log", "-1", "--format=%B")).toBe("exact\n\nline 2");
  expect(writes).toBe(1);
  expect(queries).toBe(1);
});

test("revocation during preview clears the dialog and cannot arm confirmation", async ({
  page,
  browser,
}) => {
  const admin = await browser.newPage();
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  try {
    await select(admin);
    await select(page, "peer");
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 360, height: 780 });
    await page
      .getByRole("button", { name: "Menu", exact: true })
      .press("Enter");
    await button(page, "中文").click();
    await button(page, "管理 Git").press("Enter");
    await page.getByLabel("本地分支", { exact: true }).fill("private-topic");
    let acquired!: () => void;
    const ready = new Promise<void>((resolve) => {
      acquired = resolve;
    });
    await page.route("**/git/preview", async (route) => {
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
    await page.evaluate(() => {
      const dialog = document.querySelector(".git-controls")!;
      new MutationObserver(() => {
        if (dialog.querySelector("button.primary"))
          dialog.setAttribute("data-exposed", "true");
      }).observe(dialog, { childList: true, subtree: true });
    });
    await button(page, "预览创建分支").click();
    await ready;
    const code = await admin.evaluate(async (project) => {
      const who = await (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
        )
      ).json();
      const result = await fetch(
        `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/projects/` +
          project +
          "/members/peer",
        {
          method: "DELETE",
          headers: {
            "X-CSRF-Token": who.csrfToken,
            "X-Yiwo-Device": who.deviceId,
            "If-Match": '"3"',
            "Idempotency-Key": "revoke-peer",
          },
        },
      );
      return result.status;
    }, process.env.YIWO_CONTROLS_PROJECT!);
    expect(code).toBe(204);
    release();
    await expect(page.getByRole("alert")).toContainText("无法确认权限");
    await expect(page.locator("[data-exposed]")).toHaveCount(0);
    await expect(button(page, "确认 Git 操作")).toHaveCount(0);
    await expect(page.getByText("private-topic")).toHaveCount(0);
  } finally {
    release();
    await admin.close();
  }
});

for (const state of ["completed", "unknown"]) {
  test(
    "an explicit unknown triggers one original-key read returning " + state,
    async ({ page }) => {
      await select(page);
      await button(page, "Manage Git").click();
      await page
        .getByLabel("Local branch", { exact: true })
        .fill("sample-receipt");
      await button(page, "Preview creation").click();
      let requestId = "";
      let revision = 0;
      const calls: string[] = [];
      await page.route("**/git/actions**", async (route) => {
        const request = route.request();
        calls.push(request.method());
        if (request.method() === "POST") {
          requestId = request.headers()["idempotency-key"]!;
          revision = request.postDataJSON().plan.revision;
          await route.fulfill({
            json: { requestId, revision, state: "unknown" },
          });
        } else {
          expect(
            requestId.length > 0 &&
              request.url().endsWith("/actions/" + requestId),
          ).toBe(true);
          await route.fulfill({ json: { requestId, revision, state } });
        }
      });
      await button(page, "Confirm Git change").click();
      if (state === "completed")
        await expect(
          page.getByText("Git change completed", { exact: true }),
        ).toBeVisible();
      else
        await expect(page.getByRole("alert")).toContainText("Outcome unknown");
      expect(calls).toEqual(["POST", "GET"]);
      await expect(button(page, "Confirm Git change")).toHaveCount(0);
    },
  );
}
