import { test, expect, type Page } from "@playwright/test";
import { preview } from "vite";

const project = {
  id: "1".repeat(32),
  name: "Atlas",
  workspaceId: "2".repeat(32),
};
const auth = {
  state: "authenticated",
  serverId: "a".repeat(32),
  deviceId: "b".repeat(32),
  csrfToken: "c".repeat(64),
  username: "lin",
};
const sessions = ["Local checks", "Second session"].map((title, i) => ({
  title,
  id: String(i + 3).repeat(32),
  workspaceId: project.workspaceId,
  lastSeq: 0,
  profileId: "codex",
  profileRevision: 1,
  model: "Example",
}));
const native = {
  provider: "codex",
  git: true,
  host: "worker",
  root: "atlas",
  workspaceId: project.workspaceId,
  canManage: false,
  status: "ready",
  profiles: [],
  models: ["Example", "Second"].map((id) => ({
    id,
    efforts: ["low", "high"],
    inputs: ["text"],
    defaultEffort: "low",
  })),
};
async function run(
  page: Page,
  verify: (writes: string[]) => Promise<void>,
  handoff?: object,
) {
  const web = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  const calls: string[] = [];
  try {
    const addr = web.httpServer.address();
    if (!addr || typeof addr === "string") throw Error("Missing preview");
    await page.route("**/api/v1/**", async (route) => {
      const req = route.request(),
        path = new URL(req.url()).pathname.split("/api/v1/")[1]!;
      const json = (data: object) => route.fulfill({ json: data });
      if (!["GET", "HEAD"].includes(req.method())) calls.push(path);
      if (path === "auth/browser") return json(auth);
      if (path === "projects")
        return json({ items: [project], nextCursor: null });
      if (path === "sessions")
        return json({ items: sessions, nextCursor: null });
      if (path.endsWith("/native")) return json(native);
      const s = sessions.find((s) => path.startsWith("sessions/" + s.id));
      if (s) {
        const frame = {
          serverId: auth.serverId,
          sessionId: s.id,
          epoch: "e",
          throughSeq: 0,
        };
        if (path.endsWith("/snapshot"))
          return json({
            ...frame,
            revision: 1,
            binding: {
              ...s,
              host: native.host,
              root: native.root,
              provider: "codex",
              bindingId: "binding" + s.id,
              effort: "low",
            },
            handoff,
            activeTurn: null,
            openItems: [],
            recentItems: [],
          });
        if (path.endsWith("/events"))
          return json({ ...frame, highSeq: 0, items: [] });
        if (path === "sessions/" + s.id) return json(s);
      }
      return json({ items: [], nextCursor: null });
    });
    await page.goto("http://127.0.0.1:" + addr.port);
    await expect(page.locator("#main .modelName")).toContainText("Example");
    await verify(calls);
  } finally {
    await web.close();
  }
}
test.use({ locale: "zh-CN" });
// Geometry from workbench/html 37b2878, captured with the same font scale.
for (const width of [1440, 390])
  for (const colorScheme of ["light", "dark"] as const) {
    test(
      "prototype geometry and controls " + width + " " + colorScheme,
      async ({ page }) => {
        const small = width === 390;
        await page.setViewportSize({ width, height: small ? 844 : 900 });
        await page.emulateMedia({ colorScheme });
        await run(page, async (writes) => {
          const rect = async (selector: string) =>
            page
              .locator(selector)
              .first()
              .evaluate((el) => {
                const { x, y, width, height } = el.getBoundingClientRect();
                return [x, y, width, height].map(Math.round);
              });
          expect(await rect("#main")).toEqual(
            small ? [0, 0, 390, 844] : [256, 0, 1184, 900],
          );
          expect(await rect(".topbar")).toEqual(
            small ? [0, 0, 390, 57] : [256, 0, 1184, 57],
          );
          expect(await rect(".box")).toEqual(
            small ? [12, 422, 366, 108] : [480, 414, 736, 123],
          );
          expect(await rect(".box textarea")).toEqual(
            small ? [23, 433, 344, 44] : [494, 428, 708, 55],
          );
          expect(await rect(".meta")).toEqual(
            small ? [12, 530, 366, 41] : [480, 537, 736, 36],
          );
          await expect(page.locator("html")).toHaveClass(
            colorScheme === "dark" ? "dark" : "",
          );
          await page.locator(".cluster.paper button").first().click();
          const draft = page.locator(".box textarea");
          await expect(draft).toHaveValue("了解项目结构");
          await draft.press("Control+Shift+m");
          const dialog = page.getByRole("dialog");
          await expect(dialog.locator("#modelList .option")).toHaveCount(2);
          await dialog.locator(".intensity button").last().click();
          await page.keyboard.press("Escape");
          await expect(draft).toBeFocused();
          await expect(page.locator(".bar")).toContainText("低");
          await page.locator(".modelName").click();
          await dialog.locator(".intensity button").last().click();
          await dialog.locator("#modelList .option").nth(1).click();
          await expect(dialog).toHaveCount(0);
          await expect(page.locator(".bar")).toContainText("高");
          await expect(page.locator(".modelName")).toContainText("Second");
          await expect(draft).toHaveValue("了解项目结构");
          if (small) await page.locator("#main [aria-label=展开侧栏]").click();
          await page.locator("#nav footer .navitem").last().click();
          await page.locator(".sections .navitem").nth(1).click();
          expect(await rect("#settings nav")).toEqual(
            small ? [0, 0, 390, 94] : [0, 0, 256, 900],
          );
          await page.locator(".designPanel .segments button").nth(1).click();
          await expect(page.locator(".flowBody")).toBeVisible();
          await page.locator(".designPanel .segments button").last().click();
          await expect(page.locator(".flowBody")).toHaveCount(0);
          await page.keyboard.press("Escape");
          await expect(draft).toHaveValue("了解项目结构");
          expect(writes).toEqual([]);
        });
      },
    );
  }
test("return, open alongside, focus and close without losing drafts", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    const draft = page.locator("#main [data-pane] textarea");
    await draft.fill("Local");
    await page
      .locator(".thread .entry")
      .nth(1)
      .click({ modifiers: ["Shift"] });
    const other = page.locator("#right [data-pane] textarea");
    await other.fill("Other");
    await other.press("F6");
    await expect(draft).toBeFocused();
    await draft.press("Escape");
    await expect(other).toHaveCount(0);
    await draft.press("Control+k");
    await page.locator("#query").fill("Second");
    await page.locator("#query").press("Enter");
    await expect(draft).toHaveValue("Other");
    await page.goBack();
    await expect(draft).toHaveValue("Local");
    await page.reload();
    await expect(draft).toHaveValue("Local");
    expect(writes).toEqual([]);
  });
});
test("run details follow the session that opened them from a split", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("#main [data-pane]").waitFor();
    await page
      .locator(".thread .entry")
      .nth(1)
      .click({ modifiers: ["Shift"] });
    const other = page.locator("#right [data-pane]");
    const id = await other.getAttribute("data-pane");
    await other.locator(".runDetails").click();
    await expect(page.locator("#main [data-pane]")).toHaveAttribute(
      "data-pane",
      id!,
    );
    await expect(page.locator("#right .tab.active")).toBeVisible();
    expect(writes).toEqual([]);
  });
});

test("new session receives the first keystroke and exposes all six composer actions", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("[data-pane]").waitFor();
    await page.locator(".project button").last().click();
    const input = page.locator("#main .box textarea");
    await expect(input).toBeFocused();
    await page.keyboard.type("x");
    await expect(input).toHaveValue("x");
    await page.locator(".bar button").first().click();
    await expect(page.locator(".menu .option")).toHaveCount(6);
    await page.locator(".menu .option").last().click();
    await expect(input).toHaveValue("x /");
    expect(writes).toEqual([]);
  });
});
test("capabilities search navigates without submitting or replacing the draft", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    const input = page.locator("[data-pane] .box textarea");
    await input.fill("check");
    await page.locator(".bar button").first().click();
    await page.locator(".menu .option").nth(1).click();
    await expect(page.getByRole("dialog")).toHaveCSS("width", "470px");
    await expect(page.locator("#findCap")).toHaveCSS("width", "424px");
    await page.locator("#findCap").fill("thinking");
    await expect(page.locator("#matches .option")).toHaveCount(1);
    await page.locator("#matches .option").click();
    await expect(page.locator(".menu .segments")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(input).toHaveValue("check");
    expect(writes).toEqual([]);
  });
});
test("slow local file reads cannot replace a newer selection or send early", async ({
  page,
}) => {
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("[data-pane] .box textarea").fill("draft");
    await page.evaluate(() => {
      const read = File.prototype.arrayBuffer;
      File.prototype.arrayBuffer = async function () {
        if (this.name === "first.txt")
          await new Promise<void>((resolve) =>
            window.addEventListener("finish-read", () => resolve(), {
              once: true,
            }),
          );
        return read.call(this);
      };
    });
    const attach = async (name: string) =>
      page.locator("input[type=file]").setInputFiles({
        name,
        mimeType: "text/plain",
        buffer: Buffer.from(name),
      });
    await attach("first.txt");
    await attach("second.txt");
    await expect(page.locator(".chips")).toContainText("second.txt");
    await expect(page.locator(".send")).toBeDisabled();
    await page.evaluate(() => window.dispatchEvent(new Event("finish-read")));
    await expect(page.locator(".chips .pill")).toHaveCount(2);
    await expect(page.locator(".chips")).toContainText("first.txt");
    await expect(page.locator(".chips")).toContainText("second.txt");
    expect(writes).toEqual([]);
  });
});

test("an unknown handoff survives reload without a retry or an implicit resolution", async ({
  page,
}) => {
  await run(
    page,
    async (writes) => {
      await page.locator(".thread .entry").first().click();
      await page.locator("[data-pane]").waitFor();
      await page.reload();
      await page.getByText("核对结果未知的交接", { exact: true }).click();
      await expect(page.getByRole("dialog")).toContainText("claude");
      await page.getByText("返回", { exact: true }).click();
      await expect(page.getByRole("dialog")).toHaveCount(0);
      await page.locator(".box textarea").fill("unsubmitted");
      await expect(page.locator(".send")).toBeDisabled();
      expect(writes).toEqual([]);
    },
    {
      state: "unknown",
      mode: "Summary",
      targetProfileId: "claude",
      attemptId: "a".repeat(32),
    },
  );
});

test("oversized escaped text stays editable and never becomes an unknown write", async ({
  page,
}) => {
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    const input = page.locator("[data-pane] textarea").first();
    const draft = '"'.repeat(8400);
    await input.fill(draft);
    await page.locator(".send").click();
    await expect(page.getByText("消息过长，请缩短后重试。")).toBeVisible();
    await expect(input).toHaveValue(draft);
    expect(writes).toEqual([]);
  });
});

test("returning from settings checks access before rendering, even when the list fails", async ({
  page,
}) => {
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("#main [data-pane] textarea").fill("protected source");
    await page
      .locator(".thread .entry")
      .nth(1)
      .click({ modifiers: ["Shift"] });
    await page.locator("#right [data-pane] textarea").fill("protected second");
    await page.locator("#nav footer .navitem").last().click();
    await page.locator("#settings nav").waitFor();
    await page.route("**/api/v1/sessions?*", (r) => r.fulfill({ status: 503 }));
    await page.route("**/api/v1/sessions", (r) => r.fulfill({ status: 503 }));
    await page.route("**/api/v1/sessions/*/snapshot*", async (r) => {
      await expect(page.locator("[data-pane]")).toHaveCount(0);
      await r.fulfill({ status: 404, json: {} });
    });
    await page.keyboard.press("Escape");
    await expect(page.getByText("此会话已无法访问")).toBeVisible();
    await expect(page.locator(".thread .entry")).toHaveCount(0);
    expect(
      await page.evaluate(() => JSON.stringify(sessionStorage)),
    ).not.toContain("protected");
    await expect(page.locator("[data-pane]")).toHaveCount(0);
    expect(new URL(page.url()).hash).toBe("");
    expect(writes).toEqual([]);
  });
});

test("a delayed one-time recovery response survives identity invalidation until acknowledged", async ({
  page,
}) => {
  await run(page, async () => {
    const codes = Array.from({ length: 8 }, (_, i) => "example-" + i);
    await page.route("**/api/v1/auth/factor", async (route) => {
      if (route.request().method() === "GET")
        return route.fulfill({ json: { available: true, enabled: false } });
      if (route.request().postDataJSON().action === "enroll")
        return route.fulfill({
          json: {
            challengeId: "test",
            provisioningUri: "otpauth://totp/example?secret=EXAMPLE",
          },
        });
      await expect(page.getByRole("status")).toContainText("正在验证");
      const refreshed = page.waitForResponse("**/api/v1/auth/browser");
      await page.evaluate(() => {
        const b = new BroadcastChannel("yiwo-auth");
        b.postMessage("invalidate");
        b.close();
      });
      await refreshed;
      await route.fulfill({
        json: { state: "loginRequired", recoveryCodes: codes },
      });
    });
    await page.locator("#nav footer .navitem").last().click();
    await page
      .locator(".sections .navitem")
      .filter({ hasText: "账号与设备" })
      .click();
    await page
      .locator("#settings")
      .getByRole("button", { name: "设置", exact: true })
      .click();
    const dialog = page.getByRole("dialog");
    await dialog.locator("input[name=password]").fill("example");
    await dialog.locator(".primary").click();
    await dialog.locator("input[name=code]").fill("000000");
    await dialog.locator(".primary").click();
    await expect(page.locator("pre.terminal")).toHaveText(codes.join("\n"));
    await page.keyboard.press("Escape");
    await expect(page.locator("#nav, #settings")).toHaveCount(0);
    await expect(page.locator("pre.terminal")).toHaveText(codes.join("\n"));
    await page.getByText("已保存，重新登录").click();
    await expect(page.locator("pre.terminal")).toHaveCount(0);
  });
});

test("rename labels without moving the project or switching the session", async ({
  page,
}) => {
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("[data-pane]").waitFor();
    const hash = new URL(page.url()).hash;
    await page.locator(".thread button.more").first().click();
    await page.getByText("重命名", { exact: true }).click();
    await page.locator("#name").fill("Example title");
    await page.locator("#name").press("Enter");
    await expect(page.locator(".thread").first()).toContainText(
      "Example title",
    );
    await page.getByLabel("Atlas 项目选项").click();
    await page.getByText("重命名项目", { exact: true }).click();
    await page.locator("#name").fill("Team project");
    await page.locator("#name").press("Enter");
    await expect(page.locator(".project").first()).toContainText(
      "Team project",
    );
    expect(new URL(page.url()).hash).toBe(hash);
    expect(writes).toEqual([]);
  });
});

test("switching between a turn and the workspace updates the reload target", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const turn = "d".repeat(32);
    await page.route("**/git/status", (route) =>
      route.fulfill({
        json: {
          revision: 1,
          changes: [],
          staged: [],
          head: null,
          branch: "main",
        },
      }),
    );
    await page.route("**/changes?view=turns", (route) =>
      route.fulfill({
        json: {
          partial: false,
          items: [
            {
              turnId: turn,
              source: "toolReported",
              seq: 1,
              bindingId: "e".repeat(32),
              files: [],
            },
          ],
        },
      }),
    );
    await page.locator(".thread .entry").first().click();
    await page.locator("[data-pane]").waitFor();
    await page.keyboard.press("Alt+d");
    const change = page.locator("#right .diffhead .strong");
    await expect(change).toHaveText("工作区");
    await change.click();
    await expect(page).toHaveURL(new RegExp("review/turn/" + turn + "$"));
    await page.reload();
    await expect(change).toHaveText("本轮变更");
    await change.click();
    await expect(page).toHaveURL(/review\/all$/);
    await page.reload();
    await expect(change).toHaveText("工作区");
    expect(writes).toEqual([]);
  });
});

test("rechecking a failed default selection changes the actual new session target", async ({
  page,
}) => {
  await run(page, async () => {
    let available = false;
    const model = "claude-sonnet-4-6";
    await page.route("**/native?provider=claude", (route) =>
      available
        ? route.fulfill({
            json: {
              ...native,
              provider: "claude",
              models: [
                {
                  id: model,
                  inputs: ["text"],
                  efforts: ["default"],
                  defaultEffort: "default",
                },
              ],
            },
          })
        : route.fulfill({ status: 503 }),
    );
    await page.locator("#nav footer .navitem").last().click();
    await page.locator("#settings nav").getByText("Agent 与模型").click();
    await page.getByLabel("默认 Agent", { exact: true }).selectOption("claude");
    const failed = page
      .locator("#settings .banner")
      .filter({ hasText: "尚未更改默认 Agent" });
    await expect(failed).toBeVisible();
    available = true;
    await failed.getByText("重新检查").click();
    await expect(page.getByLabel("默认模型", { exact: true })).toHaveValue(
      model,
    );
    await page.keyboard.press("Escape");
    await expect(page.locator("#main .modelName")).toContainText(model);
    const creation = page.waitForRequest(
      (r) =>
        r.method() === "POST" &&
        new URL(r.url()).pathname.endsWith("/sessions"),
    );
    const box = page.locator("#main textarea").first();
    await box.fill("test selection");
    await box.press("Enter");
    expect((await creation).postDataJSON()).toMatchObject({
      profileId: "claude",
      model,
      effort: "default",
    });
  });
});

test("default view and planning choices cannot send unguarded commands or change older rooms", async ({
  page,
}) => {
  await run(page, async (writes) => {
    for (const permission of ["view", "plan"]) {
      await page.locator("#nav footer .navitem").last().click();
      await page.getByLabel("默认权限").selectOption(permission);
      await page.keyboard.press("Escape");
      await page.locator(".project button").last().click();
      const input = page.locator("#main textarea").first();
      await input.fill("private unsent");
      await input.press("Enter");
      await expect(page.locator(".send")).toBeDisabled();
      await expect(input).toHaveValue("private unsent");
      await expect(page.getByLabel("会话权限")).toContainText(
        permission === "view" ? "只读" : "规划模式",
      );
    }
    await page.locator(".thread .entry").first().click();
    await expect(page.getByLabel("会话权限")).toContainText("需要时询问");
    await page.getByLabel("会话权限").click();
    await page.locator("#layer .option").filter({ hasText: "只读" }).click();
    const area = page.locator(".box textarea");
    await area.fill("protected text");
    await page.reload();
    await expect(area).toHaveValue("protected text");
    await area.press("Enter");
    await expect(page.locator(".send")).toBeDisabled();
    await page.getByText("切回需要时询问", { exact: true }).click();
    await expect(page.locator(".send")).toBeEnabled();
    expect(writes).toEqual([]);
  });
});

test("literal escape stays in the command envelope until provider dispatch", async ({
  page,
}) => {
  await run(page, async () => {
    const sid = sessions[0]!.id;
    await page.route("**/sessions/*/capabilities*", (route) =>
      route.fulfill({
        json: {
          sessionId: sid,
          bindingId: "binding" + sid,
          profileId: "codex",
          profileRevision: 1,
          model: "Example",
          effort: "low",
          revision: 1,
          state: "idle",
          version: null,
          generation: "a".repeat(64),
          status: "ready",
          literal: true,
          capabilityCatalog: { mode: "native", features: {} },
        },
      }),
    );
    const ready = page.waitForResponse((r) =>
      r.url().includes("/capabilities"),
    );
    await page.locator(".thread .entry").first().click();
    await ready;
    const draft = page.locator(".box textarea");
    await draft.fill("//literal-marker");
    const actual = page.waitForRequest(
      (r) => r.method() === "POST" && r.url().endsWith("/commands"),
    );
    await page.locator(".send").click();
    expect((await actual).postDataJSON().payload.content[0].text).toBe(
      "//literal-marker",
    );
  });
});

for (const grant of ["denied", "granted"]) {
  test("system notices are private and opt-in · " + grant, async ({ page }) => {
    await page.addInitScript((result) => {
      class BrowserNotice {
        static permission = "default";
        static async requestPermission() {
          document.body.dataset.asked = "yes";
          BrowserNotice.permission = result;
          return result;
        }
        constructor(title: string, options?: NotificationOptions) {
          document.body.dataset.notice = JSON.stringify({ title, options });
        }
        close() {}
      }
      Object.defineProperty(window, "Notification", { value: BrowserNotice });
    }, grant);
    await run(page, async () => {
      const body = page.locator("body");
      let arriving = false;
      const item = {
        kind: "auth",
        id: "b".repeat(32),
        recordedAt: 1000000,
        read: false,
      };
      await page.route("**/api/v1/notifications", (route) =>
        route.fulfill({
          json: { items: arriving ? [item] : [], nextCursor: null },
        }),
      );
      await page.locator("#nav footer .navitem").nth(1).click();
      await page
        .locator(".sections")
        .getByText("通知", { exact: true })
        .click();
      await expect(body).not.toHaveAttribute("data-asked", "yes");
      const first =
        grant === "granted"
          ? page.waitForResponse("**/api/v1/notifications")
          : undefined;
      await page.getByText("开启系统通知").click();
      await expect(body).toHaveAttribute("data-asked", "yes");
      if (grant === "denied") {
        await expect(page.getByText(/仍可查看站内通知/)).toBeVisible();
        await page.getByText("打开收件箱").click();
        await expect(page.getByRole("dialog")).toBeVisible();
        await expect(body).not.toHaveAttribute("data-notice", /.+/);
        return;
      }
      await first;
      arriving = true;
      await expect(body).toHaveAttribute(
        "data-notice",
        JSON.stringify({ title: "YiwoCode · 有新动态" }),
        { timeout: 7000 },
      );
      await page.getByText("关闭系统通知").click();
      await expect(page.getByText("开启系统通知")).toBeVisible();
    });
  });
}

test("explicit read-only launch survives Settings with the composition", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const mode = page.getByLabel("会话权限");
    await mode.click();
    await page.locator("#layer .option").filter({ hasText: "只读" }).click();
    const draft = page.locator(".box textarea");
    await draft.fill("keep protected");
    await page.locator("#nav footer .navitem").last().click();
    await page.keyboard.press("Escape");
    await expect(draft).toHaveValue("keep protected");
    await expect(mode).toContainText("只读");
    await draft.press("Enter");
    await expect(page.locator(".send")).toBeDisabled();
    await page.getByText("切回需要时询问", { exact: true }).click();
    await expect(page.locator(".send")).toBeEnabled();
    expect(writes).toEqual([]);
  });
});

test("grouped keyboard commands target the focused split and retain its draft", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("#main [data-pane]").waitFor();
    await page
      .locator(".thread .entry")
      .nth(1)
      .click({ modifiers: ["Shift"] });
    const other = page.locator("#right [data-pane]"),
      draft = other.locator(".box textarea");
    await draft.fill("right");
    const id = await other.getAttribute("data-pane");
    const command = async (name: string) => {
      await draft.press("Control+k");
      await expect(page.locator(".results")).toContainText("会话");
      await expect(page.locator(".results")).toContainText("操作");
      await page.locator("#query").fill(name);
      await page.locator("#query").press("Enter");
    };
    await command("会话权限");
    await page.locator("#layer .option").filter({ hasText: "只读" }).click();
    await expect(other.getByLabel("会话权限")).toContainText("只读");
    await expect(page.locator("#main").getByLabel("会话权限")).toContainText(
      "需要时询问",
    );
    await command("会话能力");
    await expect(page.locator("#findCap")).toBeVisible();
    await page.keyboard.press("Escape");
    await command("运行详情");
    await expect(page.locator("#main [data-pane]")).toHaveAttribute(
      "data-pane",
      id!,
    );
    await expect(page.locator("#main textarea")).toHaveValue("right");
    await expect(page.locator("#right .tab.active")).toBeVisible();
    await page.keyboard.press("Control+k");
    await page.locator("#query").fill("快捷键");
    await page.locator("#query").press("Enter");
    await expect(page.locator(".sections")).toBeVisible();
    expect(writes).toEqual([]);
  });
});

test("a revoked inbox cursor retires stale items and fetches the head once", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const items = Array.from({ length: 50 }, (_, i) => ({
      kind: "auth",
      recordedAt: 1,
      read: false,
      id: (i + 1).toString(16).padStart(32, "0"),
    }));
    let expired = 0,
      heads = 0;
    await page.route("**/api/v1/notifications*", (route) => {
      if (route.request().url().includes("?cursor=")) {
        expired++;
        return route.fulfill({ status: 404 });
      }
      if (expired) heads++;
      return route.fulfill({
        json: expired
          ? { items: [], nextCursor: null }
          : { items, nextCursor: items.at(-1)!.id },
      });
    });
    await page
      .locator("#nav .navitem")
      .filter({ hasText: "收件箱" })
      .first()
      .click();
    await page.getByRole("dialog").getByText("更多", { exact: true }).click();
    await expect(page.getByRole("dialog")).toContainText(
      "暂时没有待处理的通知",
    );
    expect([expired, heads]).toEqual([1, 1]);
    expect(writes).toEqual([]);
  });
});

test("a profile edited elsewhere during review requires a fresh choice before saving", async ({
  page,
}) => {
  await run(page, async (writes) => {
    let revision = 1,
      updates = 0;
    await page.route("**/projects/*/native", (route) => {
      if (route.request().method() !== "GET") updates++;
      return route.fulfill({
        json: {
          ...native,
          canManage: true,
          profiles: [
            {
              slot: 1,
              revision,
              name: "Target " + revision,
              model: "Example",
              effort: "low",
            },
          ],
        },
      });
    });
    await page.locator("#nav footer .navitem").last().click();
    await page.locator(".sections").getByText("Agent 与模型").click();
    await page.getByLabel("编辑配置").click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("配置名称").fill("local edit");
    await dialog.getByText("探测配置", { exact: true }).click();
    await expect(dialog.getByRole("status")).toContainText("可用");
    revision++;
    await dialog.getByText("保存配置", { exact: true }).click();
    await expect(dialog.getByRole("status")).toContainText("配置已变化");
    await expect(dialog.getByText("保存配置", { exact: true })).toBeDisabled();
    await page.keyboard.press("Escape");
    await expect(page.getByText("Target 2", { exact: true })).toBeVisible();
    expect(updates).toBe(0);
    expect(writes).toEqual([]);
  });
});

test("narrow shortcut help returns typing to the protected launch editor", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await run(page, async (writes) => {
    await page.getByLabel("会话权限").click();
    await page.locator("#layer .option").filter({ hasText: "只读" }).click();
    const draft = page.locator(".box textarea");
    await draft.fill("note");
    await draft.press("Control+k");
    await page.locator("#query").fill("快捷键");
    await page.locator("#query").press("Enter");
    await page.getByText("返回工作台", { exact: true }).click();
    await expect(draft).toBeFocused();
    await page.keyboard.type("x");
    await expect(draft).toHaveValue(/x/);
    await expect(page.locator(".send")).toBeDisabled();
    expect(writes).toEqual([]);
  });
});
test("turn parameters have an explicit apply and reset independent of the session model", async ({
  page,
}) => {
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    const draft = page.locator("[data-pane] .box textarea");
    await draft.fill("next");
    await draft.press("Control+k");
    await page.locator("#query").fill("仅本轮参数");
    await page.locator("#query").press("Enter");
    await expect(page.getByRole("dialog")).toContainText(
      "下一条消息发送后，自动恢复会话设置",
    );
    await expect(page.locator("#onceModel")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(draft).toBeFocused();
    await draft.press("Control+k");
    await page.locator("#query").fill("仅本轮参数");
    await page.locator("#query").press("Enter");
    await expect(page.locator("#onceModel")).toBeFocused();
    await page.locator("#onceModel").selectOption("Second");
    await page.locator("#onceEffort").selectOption("high");
    await page.getByText("应用到下一条", { exact: true }).click();
    const pill = page.locator(".box .pill.accent");
    await expect(pill).toContainText("Second");
    await pill.click();
    await page.getByText("恢复默认", { exact: true }).click();
    await expect(pill).toHaveCount(0);
    await expect(page.locator(".modelName")).toContainText("Example");
    await expect(draft).toHaveValue("next");
    expect(writes).toEqual([]);
  });
});
