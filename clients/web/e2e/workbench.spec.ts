import { returningAgents } from "./enrollment";
import { report } from "./capabilities";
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
  composer: {
    catalogModels: true,
    profileSlots: true,
    device: true,
    project: true,
    plan: false,
    optionalReads: false,
  },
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
  agents = ["codex"],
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
      if (path.endsWith("/workspaces"))
        return json({
          items: [{ id: project.workspaceId, execute: true, default: true }],
          nextCursor: null,
        });
      if (path === "sessions")
        return json({ items: sessions, nextCursor: null });
      if (path.endsWith("/git/status"))
        return route.fulfill({
          json: {
            branch: "main",
            head: "f".repeat(40),
            staged: [],
            changes: [],
            revision: 1,
          },
        });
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
        if (path.endsWith("/capabilities")) {
          const binding = {
            ...s,
            provider: "codex",
            bindingId: "binding" + s.id,
            effort: "low",
          };
          const available = report(binding, s.id, 1);
          const features = available.capabilityCatalog.features;
          Object.assign(features, {
            "input.file": features["turn.start"],
            "input.projectFile": features["turn.start"],
          });
          return json({ ...available, composer: native.composer });
        }
        if (path.endsWith("/read-grants"))
          return json({
            sessionId: s.id,
            bindingId: "binding" + s.id,
            version: 0,
            revision: 1,
            policy: 1,
            acl: 1,
            project: 1,
            enabled: false,
            workspace: false,
            file: null,
            pending: null,
          });
        if (path.endsWith("/events"))
          return json({ ...frame, highSeq: 0, items: [] });
        if (path === "sessions/" + s.id) return json(s);
      }
      return json({ items: [], nextCursor: null });
    });
    await returningAgents(page, auth, agents);
    await page.goto("http://127.0.0.1:" + addr.port);
    if (agents.length)
      await expect(page.locator("#main .modelName")).toContainText("Example");
    else await expect(page.getByText("先加入 Agent，再开始会话")).toBeVisible();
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
          await expect(dialog).not.toContainText("思考显示");
          await expect(dialog.locator(".segments")).toHaveCount(1);
          const [, top, , height] = await rect(".intensity");
          const [, footer] = await rect(".currentModel");
          expect(footer! - top! - height!).toBeLessThan(24);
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
    const first = await page
      .locator("#main [data-pane]")
      .getAttribute("data-pane");
    await other.locator(".runDetails").click();
    await expect(page.locator("[data-run]")).toHaveAttribute("data-run", id!);
    await page.keyboard.press("Escape");
    await expect(other).toHaveAttribute("data-pane", id!);
    await expect(page.locator("#main [data-pane]")).toHaveAttribute(
      "data-pane",
      first!,
    );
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
    const choices = page.locator(".menu .option");
    await expect(choices.nth(0).locator("small")).toBeVisible();
    await expect(choices.nth(1).locator("small")).toBeVisible();
    await expect(choices.nth(2).locator("small")).toBeVisible();
    await choices.nth(1).click();
    await expect(page.locator(".menu")).toHaveCount(0);
    await page.locator(".thinkPref").click();
    await expect(choices.nth(1).locator("svg.accent")).toBeVisible();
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
      await expect(page.getByRole("dialog")).toContainText(
        "Claude Code · 摘要",
      );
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
    await page.reload();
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
    await expect(dialog.locator('a[href^="otpauth:"]')).toHaveAttribute(
      "href",
      "otpauth://totp/example?secret=EXAMPLE",
    );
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
  await run(
    page,
    async () => {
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
      await page.locator(".projectProfiles summary").click();
      await page
        .getByLabel("默认 Agent", { exact: true })
        .selectOption("claude");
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
      await expect(page.locator("#main .send")).toBeEnabled();
      await box.press("Enter");
      expect((await creation).postDataJSON()).toMatchObject({
        profileId: "claude",
        model,
        effort: "default",
      });
    },
    undefined,
    ["codex", "claude"],
  );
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
          capabilityCatalog: report({ provider: "codex" }, sid, 1)
            .capabilityCatalog,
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
    await expect(page.locator("[data-run]")).toHaveAttribute("data-run", id!);
    await page.keyboard.press("Escape");
    await expect(other.locator("textarea")).toHaveValue("right");
    await expect(page.locator("#main [data-pane]")).not.toHaveAttribute(
      "data-pane",
      id!,
    );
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
    await page.locator(".projectProfiles summary").click();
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
// Simulate another tab saving its agent list on the same origin.
async function peerList(page: Page) {
  const other = await page.context().newPage();
  await other.route("**/*", (r) =>
    r.fulfill({ contentType: "text/html", body: "<title>Settings</title>" }),
  );
  await other.goto(page.url());
  return async (agents: string[]) =>
    other.evaluate((agents) => {
      const key = Object.keys(localStorage).find((k) =>
        k.startsWith("yiwo.appearance."),
      )!;
      const current = JSON.parse(localStorage.getItem(key)!);
      localStorage.setItem(key, JSON.stringify({ ...current, agents }));
    }, agents);
}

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
    const update = await peerList(page);
    await pill.click();
    await expect(page.locator("#onceModel")).toBeFocused();
    await update(["rpi"]);
    await expect(page.locator("#onceModel")).toHaveCount(0);
    await expect(pill).toBeDisabled();
    await expect(page.locator(".send")).toBeDisabled();
    await draft.press("Control+k");
    await page.locator("#query").fill("仅本轮参数");
    await page.locator("#query").press("Enter");
    await expect(page.locator("#onceModel")).toHaveCount(0);
    await page.keyboard.press("Escape");
    await update(["codex"]);
    await expect(pill).toBeEnabled();
    await expect(page.locator("#onceModel")).toHaveCount(0);
    await pill.click();
    await page.getByText("恢复默认", { exact: true }).click();
    await expect(pill).toHaveCount(0);
    await expect(page.locator(".modelName")).toContainText("Example");
    await expect(draft).toHaveValue("next");
    expect(writes).toEqual([]);
  });
});

test("composer echo delay", async ({ page }) => {
  page.setDefaultTimeout(3000);
  await run(page, async () => {
    const s = sessions[0]!,
      binding = {
        ...s,
        host: native.host,
        root: native.root,
        provider: "codex",
        bindingId: "binding" + s.id,
        effort: "low",
      };
    await page.route("**/capabilities*", (r) =>
      r.fulfill({ json: report(binding, s.id, 1) }),
    );
    await page.route("**/commands", async (r) => {
      await new Promise((res) => setTimeout(res, 950));
      await r.fulfill({
        status: 404,
        json: {
          kind: "error",
          version: 1,
          code: "NOT_FOUND",
          message: "Not found",
          retryable: false,
          requestId: r.request().postDataJSON().id,
        },
      });
    });
    await page.locator(".thread .entry").first().click();
    const draft = page.locator("[data-pane] textarea").first();
    await draft.fill("sample text echo");
    await page.waitForTimeout(200);
    const sending = page.waitForRequest("**/commands", { timeout: 3000 });
    await page.locator("button.send").click();
    await sending;
    const pending = page.locator(".conversation [data-pending]");
    await expect(pending).toContainText("sample text echo", { timeout: 700 });
    await expect(pending).toHaveCount(0);
    await expect(draft).toHaveValue("sample text echo");
  });
});
test("switch paints history once and streamed deltas keep the composer stable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    const first = sessions[0]!,
      second = sessions[1]!;
    const entries = page.locator(".thread .entry");
    await entries.first().click();
    const draft = page.locator("#main textarea").first();
    await draft.fill("first draft");
    const turnId = "d".repeat(32);
    const attribution = { actor: { actorId: "lin", clientKind: "web" } };
    const frame = { serverId: auth.serverId, sessionId: second.id, epoch: "e" };
    let through = 2,
      streaming = false,
      ahead = false,
      reads = 0;
    let resume!: () => void;
    const backlog = new Promise<void>((resolve) => (resume = resolve));
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    const prefix = "**/sessions/" + second.id;
    const binding = {
      ...second,
      provider: "codex",
      bindingId: "binding" + second.id,
      effort: "low",
    };
    await page.route(prefix + "/capabilities*", (r) =>
      r.fulfill({
        json: {
          ...report(binding, second.id, 1, "running"),
          composer: { ...native.composer, optionalReads: true },
        },
      }),
    );
    await page.route(prefix + "/snapshot*", (r) => {
      if (streaming && through < 9) through++;
      if (ahead && through === 9) through += 101;
      return r.fulfill({
        json: {
          ...frame,
          throughSeq: through,
          revision: 1,
          binding: {
            ...binding,
            host: native.host,
            root: native.root,
          },
          activeTurn: { turnId, state: "running", attribution },
          recentItems: [],
          openItems: [
            {
              turnId,
              itemId: "answer",
              kind: "message",
              role: "assistant",
              text: "x".repeat(through - 1),
              attribution,
            },
          ],
        },
      });
    });
    await page.route(prefix + "/events?*", async (r) => {
      reads++;
      await gate;
      const params = new URL(r.request().url()).searchParams;
      const after = Number(params.get("afterSeq"));
      if (after === 109) await backlog;
      const end = Math.min(through, after + Number(params.get("limit")));
      const items = Array.from({ length: end - after }, (_, i) => {
        const seq = after + i + 1;
        return {
          kind: "event",
          version: 1,
          sessionId: second.id,
          turnId,
          requestId: "dispatch",
          itemId: "answer",
          attribution,
          timestamp: "2026-01-01T00:00:00Z",
          seq,
          ...(seq === 1
            ? { type: "message.started", payload: { role: "assistant" } }
            : { type: "message.delta", payload: { text: "x" } }),
        };
      });
      return r.fulfill({
        json: { ...frame, throughSeq: end, highSeq: through, items },
      });
    });
    await expect(page.getByLabel("会话权限")).toContainText("需要时询问");
    const labels = await page.evaluateHandle(() => {
      const values = new Set<string>();
      const observer = new MutationObserver(() => {
        const mode = document.querySelector("#main [data-act=mode]");
        if (mode?.textContent) values.add(mode.textContent);
      });
      observer.observe(document.querySelector("#main")!, {
        subtree: true,
        childList: true,
        characterData: true,
      });
      return () => {
        observer.disconnect();
        return [...values];
      };
    });
    await entries.nth(1).click();
    try {
      await expect.poll(() => reads).toBeGreaterThan(0);
      await expect(page.locator("#main[inert] [data-pane]")).toHaveAttribute(
        "data-pane",
        first.id,
      );
      await expect(draft).toHaveValue("first draft");
      await page.keyboard.press("Control+Shift+m");
      await expect(page.getByRole("dialog")).toHaveCount(0);
    } finally {
      release();
    }
    const answer = page.locator("article.answer .markdown");
    await expect(answer).toHaveText("x");
    await expect(draft).toHaveValue("");
    const stop = page.locator(".bar .stop");
    await expect(stop).toBeEnabled();
    await draft.fill("second draft");
    const observed = await stop.evaluateHandle((button) => {
      const changes: string[] = [];
      const observer = new MutationObserver(() => changes.push("disabled"));
      observer.observe(button, {
        attributes: true,
        attributeFilter: ["disabled"],
      });
      return () => {
        observer.disconnect();
        return { changes, attached: button.isConnected };
      };
    });
    streaming = true;
    await expect(answer).toHaveText("xxxxxxxx");
    expect(await observed.evaluate((read) => read())).toEqual({
      changes: [],
      attached: true,
    });
    await expect(draft).toBeFocused();
    expect(await labels.evaluate((read) => read())).toEqual(["需要时询问"]);
    // An unresolved gap still blocks commands, as does a real disconnect.
    ahead = true;
    try {
      await expect(stop).toBeDisabled();
      await expect(stop).toHaveCSS("opacity", "0.48");
      await draft.press("Enter");
    } finally {
      resume();
    }
    await expect(answer).toHaveText("x".repeat(109));
    await expect(stop).toBeEnabled();
    await page.context().setOffline(true);
    await expect(stop).toBeDisabled();
    await page.context().setOffline(false);
    await expect(stop).toBeEnabled();
    await expect(draft).toHaveValue("second draft");
    await entries.first().click();
    await expect(draft).toHaveValue("first draft");
    expect(writes.filter((path) => path.endsWith("/commands"))).toEqual([]);
  });
});
test("thinking and display", async ({ page }) => {
  page.setDefaultTimeout(3000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async () => {
    const s = sessions[0]!,
      sid = s.id,
      turnId = "d".repeat(32),
      bindingId = "binding" + sid,
      attribution = { actor: { actorId: "lin", clientKind: "web" } };
    let reporting = false;
    let updated = false;
    let splitCounts = false;
    let snapshotAhead = false,
      races = 0,
      answer = false,
      state = "active",
      serial = 0;
    await page.route("**/events?*", (r) => {
      if (snapshotAhead && !answer) races++;
      const after = Number(
        new URL(r.request().url()).searchParams.get("afterSeq"),
      );
      const event = {
        kind: "event",
        version: 1,
        sessionId: sid,
        turnId,
        requestId: "dispatch",
        itemId: "answer",
        attribution,
        timestamp: "2026-01-01T00:00:00Z",
      };
      return r.fulfill({
        json: {
          serverId: auth.serverId,
          sessionId: sid,
          epoch: "e",
          throughSeq: answer ? 2 : 0,
          highSeq: answer ? 2 : 0,
          items: answer
            ? [
                {
                  ...event,
                  seq: 1,
                  type: "message.started",
                  payload: { role: "assistant" },
                },
                {
                  ...event,
                  seq: 2,
                  type: "message.delta",
                  payload: { text: "body line\n".repeat(45) },
                },
              ].slice(after)
            : [],
        },
      });
    });
    await page.route("**/snapshot*", (r) =>
      r.fulfill({
        json: {
          serverId: auth.serverId,
          sessionId: sid,
          epoch: "e",
          throughSeq: answer || snapshotAhead ? 2 : 0,
          revision: 1,
          binding: {
            ...s,
            host: native.host,
            root: native.root,
            provider: "codex",
            bindingId,
            effort: "low",
          },
          activeTurn: { turnId, state: "running", attribution },
          recentItems: [],
          openItems:
            answer || snapshotAhead
              ? [
                  {
                    turnId,
                    itemId: "answer",
                    kind: "message",
                    role: "assistant",
                    text: "body line\n".repeat(45),
                    attribution,
                  },
                ]
              : [],
          display: {
            kind: "display",
            type: "display.updated",
            serial: ++serial,
            version: 1,
            sessionId: sid,
            bindingId,
            throughSeq: answer || snapshotAhead ? 2 : 0,
            items: !reporting
              ? []
              : [
                  {
                    key: "rate.output",
                    kind: "metric",
                    scope: "turn",
                    source: "native",
                    turnId,
                    value: updated ? 157.21 : 36.2,
                    unit: "tok/s",
                  },
                  ...(splitCounts
                    ? [
                        { key: "usage.input", value: 30100 },
                        { key: "usage.output", value: 300 },
                      ]
                    : [{ key: "usage.total", value: updated ? 1250000 : 15400 }]
                  ).map((count) => ({
                    ...count,
                    kind: "metric",
                    scope: "turn",
                    source: "native",
                    turnId,
                    unit: "tokens",
                  })),
                  {
                    key: "context.percent",
                    kind: "metric",
                    scope: "binding",
                    source: splitCounts ? "estimated" : "native",
                    value: splitCounts ? 3.1 : 45,
                    unit: "%",
                  },
                ],
            thinking: {
              status: state,
              text: "thought\n".repeat(20),
              revision: serial,
              turnId,
              limited: false,
            },
          },
        },
      }),
    );
    await page.locator(".thread .entry").first().click();
    await page.locator(".stream").waitFor();
    const statusOnly = async () => {
      await page.locator(".thinkPref").click();
      await page.locator(".menu .option").last().click();
    };
    await statusOnly();
    await expect(page.locator(".stream .flowStatus")).toBeVisible();
    await expect(page.locator(".stream")).not.toContainText("thought");
    await expect(page.locator(".stream .peek")).toHaveCount(0);
    await page.locator(".thinkPref").click();
    await page.locator(".menu .option").first().click();
    const meter = page.locator(".runDetails");
    await expect(meter).toContainText("等待用量上报");
    reporting = true;
    await expect(meter).toContainText("36.2 tok/s");
    await expect(meter).not.toContainText("等待用量上报");
    await expect(meter).toContainText("45%");
    await meter.locator(".meter").hover();
    await expect(page.locator("#tip")).toContainText("45%");
    await expect(page.locator("#tip")).toContainText("36.2 tok/s");
    await expect(meter).toContainText("15.4K tok");
    await expect(page.locator(".bar .stop")).toBeVisible();
    await expect(page.locator(".bar .stop + .send")).toHaveCount(0);
    updated = true;
    await expect(meter).toContainText("1.25M tok");
    await expect(meter).toContainText("157.21 tok/s");
    const bottom = () =>
      page
        .locator(".log")
        .evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop);
    await expect.poll(bottom).toBeLessThan(3);
    const peek = page.locator(".peek");
    if ((await peek.getAttribute("aria-expanded")) === "false")
      await peek.dispatchEvent("click");
    await expect.poll(bottom).toBeLessThan(3);
    const body = page.locator(".flowBody");
    await expect(body).toBeVisible();
    // Snapshot outruns the event page. Pause and the expanded body must survive.
    await body.press("Home");
    snapshotAhead = true;
    await expect(page.locator(".stream .follow")).toBeVisible();
    await expect.poll(() => races).toBeGreaterThan(1);
    await expect(peek).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(".stream .follow")).toBeVisible();
    answer = true;
    await expect(page.locator("article.answer .markdown")).toBeVisible();
    await expect(page.locator(".stream .flowState")).toHaveText("思考内容");
    await expect(page.locator(".stream .signal")).toHaveCSS(
      "animation-name",
      "none",
    );
    await expect(page.locator("article.answer .agent")).toHaveCount(1);
    await expect(page.locator("article.answer .agent ~ .stream")).toHaveCount(
      1,
    );
    expect(
      await page
        .locator("article.answer")
        .evaluate(
          (el) => getComputedStyle(el, "::before").borderInlineStartWidth,
        ),
    ).toBe("0px");
    await expect(peek).toHaveAttribute("aria-expanded", "true");
    await expect.poll(bottom).toBeLessThan(3);
    await body.press("Home");
    await expect(page.locator(".stream .follow")).toBeVisible();
    await body.press("End");
    await expect(page.locator(".stream .follow")).toHaveCount(0);
    await statusOnly();
    await expect(page.locator(".stream .flowState")).toHaveText("思考内容");
    await expect(peek).toHaveAttribute("aria-expanded", "false");
    await expect(body).toHaveCount(0);
    await expect(page.locator(".stream .latestFragment")).toHaveCount(0);
    await peek.click();
    await expect(body).toContainText("thought");
    const height = () =>
      page
        .locator(".stream")
        .evaluate((el) => el.getBoundingClientRect().height);
    const beforeEnd = await height();
    state = "ended";
    await expect(page.locator(".stream.settled .flowState")).toContainText(
      /· \d+/,
    );
    await expect(peek).toHaveAttribute("aria-expanded", "true");
    expect(await height()).toBe(beforeEnd);
    await expect.poll(bottom).toBeGreaterThan(100);
    await page.locator(".thinkPref").click();
    await page.locator(".menu .option").first().click();
    await expect(peek).toHaveAttribute("aria-expanded", "false");
    await expect(body).toHaveCount(0);
    await peek.click();
    await expect(body).toContainText("thought");
    reporting = false;
    await expect(meter).toContainText("已输出 450 个字符");
    await expect(meter).not.toContainText("tok");
    await meter.click();
    await expect(page.locator("[data-readings]")).toContainText(
      "已输出 450 个字符",
    );
    await page.keyboard.press("Escape");
    reporting = true;
    splitCounts = true;
    for (const width of [390, 320]) {
      await page.setViewportSize({ width, height: 844 });
      await expect(meter).toContainText("↑30.1K ↓300");
      await expect(meter).toContainText("≈3.1%");
      await expect(meter.getByText("运行详情")).toBeVisible();
      await expect(meter.locator("i")).toBeVisible();
      expect(
        await meter.evaluate((el) => el.scrollWidth - el.clientWidth),
      ).toBe(0);
    }
  });
});
test("suggestions follow caret and dismiss when focus leaves", async ({
  page,
}) => {
  page.setDefaultTimeout(3000);
  await run(page, async () => {
    const draft = page.locator("#main textarea").first();
    await draft.fill("start  end");
    await draft.press("Home");
    for (let i = 0; i < 6; i++) await draft.press("ArrowRight");
    await draft.press("/");
    await expect(page.locator(".suggest")).toBeVisible();
    await draft.press("Escape");
    await expect(page.locator(".suggest")).toHaveCount(0);
    await draft.press("Backspace");
    await draft.press("/");
    await page.locator(".thinkPref").click();
    await expect(page.locator(".suggest")).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(draft).toHaveValue("start / end");
  });
});

test("host setup rechecks sign-in and remembers the agent without creating a session", async ({
  page,
}) => {
  await run(
    page,
    async (writes) => {
      let ok = false;
      await page.route("**/projects/agents?provider=rpi", (r) =>
        r.fulfill({
          json: {
            provider: "rpi",
            status: ok ? "ready" : "signedOut",
            host: "worker",
            modelCount: ok ? 2 : 0,
            login: "rpi auth login <provider>",
          },
        }),
      );
      const open = async () => {
        await page.locator("#nav footer .navitem").last().click();
        await page.locator(".sections").getByText("Agent 与模型").click();
      };
      await open();
      await page.locator(".agentHub .primary").click();
      await page.locator(".modal .option").filter({ hasText: "RPi" }).click();
      const setup = page.getByRole("dialog").filter({ hasText: "worker" });
      await expect(setup).toContainText("lin");
      await expect(setup.locator("code")).toContainText("auth login");
      await expect(setup.locator(".primary")).toHaveCount(0);
      await setup.locator("input").fill("example");
      await expect(setup.locator("code")).toHaveText("rpi auth login example");
      const recheck = setup.getByRole("button", { name: "重新检查" });
      await recheck.click();
      await expect(recheck).toBeEnabled();
      await expect(recheck).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(setup).toHaveCount(0);
      await page.locator(".agentHub .primary").click();
      await page.locator(".modal .option").filter({ hasText: "RPi" }).click();
      await expect(setup.locator("code")).toContainText("auth login");
      ok = true;
      await recheck.click();
      await setup.getByText("添加并设为默认").click();
      await expect(page.locator(".agentHub .option")).toContainText("RPi");
      await page.reload();
      await open();
      await expect(page.locator(".agentHub .option")).toContainText("RPi");
      expect(writes).toEqual([]);
    },
    undefined,
    [],
  );
});

test("a launch rejects checkout drift and displays the new branch without losing input", async ({
  page,
}) => {
  await run(page, async (writes) => {
    let branch = "base";
    await page.route("**/git/status", (r) =>
      r.fulfill({
        json: {
          branch,
          head: "a".repeat(40),
          staged: [],
          changes: [],
          revision: 1,
        },
      }),
    );
    await page.locator(".project button").last().click();
    await expect(page.locator(".targetInfo")).toContainText("base");
    const draft = page.locator("#main textarea").first();
    await draft.fill("check this target");
    branch = "changed";
    await draft.press("Enter");
    await expect(page.locator(".targetInfo")).toContainText("changed");
    await expect(draft).toHaveValue("check this target");
    await expect(page.locator("#main [role=alert]")).toContainText("HEAD");
    expect(writes).toEqual([]);
  });
});

test("side launch and document drops follow focus without duplicating files", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    await page.locator(".thread .entry").first().click();
    await page.locator("#main [data-pane]").waitFor();
    const main = page.locator("#main textarea").first();
    await main.fill("keep original");
    const previous = page.locator(".thread .entry").nth(1);
    await previous.click({ modifiers: ["Shift"] });
    const secondary = page.locator("#right [data-pane] textarea").first();
    await secondary.fill("return to this later");
    await page
      .locator(".project button")
      .last()
      .click({ modifiers: ["Shift"] });
    const peer = page.locator("#right textarea").first();
    await expect(page.locator("#right .modelName")).toContainText("Example");
    await peer.fill("second");
    await expect(peer).toBeFocused();
    const drop = (selector: string, name: string) =>
      page
        .locator(selector)
        .first()
        .evaluate((node, name) => {
          const dataTransfer = new DataTransfer();
          dataTransfer.items.add(
            new File(["example"], name, { type: "text/plain" }),
          );
          return !node.dispatchEvent(
            new DragEvent("drop", {
              bubbles: true,
              cancelable: true,
              dataTransfer,
            }),
          );
        }, name);
    expect(await drop("#nav", "right.txt")).toBe(true);
    await expect(page.locator("#right .chips .pill")).toHaveCount(1);
    expect(await drop("#main .log", "main.txt")).toBe(true);
    await expect(page.locator("#main .chips")).toContainText("main.txt");
    await expect(peer).toHaveValue("second");
    await expect(main).toHaveValue("keep original");
    await previous.click({ modifiers: ["Shift"] });
    await expect(secondary).toHaveValue("return to this later");
    await expect(main).toHaveValue("keep original");
    expect(writes).toEqual([]);
  });
});
for (const legacy of [false, true])
  test(
    legacy
      ? "legacy grant refusal stays unverified until manual recovery and revocation"
      : "grant inspection and revocation survive unavailable capabilities",
    async ({ page }) => {
      await run(page, async () => {
        let grant = true,
          revoked = 0,
          reads = 0,
          available = !legacy;
        const s = sessions[1]!;
        const binding = {
          ...s,
          provider: "codex",
          bindingId: "binding" + s.id,
          effort: "low",
        };
        await page.route("**/capabilities*", (r) =>
          r.fulfill(
            legacy ? { json: report(binding, s.id, 1) } : { status: 503 },
          ),
        );
        await page.route("**/read-grants", (r) => {
          if (r.request().method() === "GET") {
            reads++;
            if (!available) return r.fulfill({ status: 403 });
          }
          if (r.request().method() === "PUT") {
            expect(r.request().postDataJSON().mode).toBe("ask");
            grant = false;
            revoked++;
          }
          return r.fulfill({
            json: {
              sessionId: s.id,
              bindingId: "binding" + s.id,
              version: grant ? 1 : 2,
              revision: 1,
              acl: 1,
              policy: 1,
              project: 1,
              workspace: grant,
              file: null,
              enabled: true,
              pending: null,
            },
          });
        });
        await page.locator(".thread .entry").nth(1).click();
        const mode = page.getByLabel("会话权限");
        if (legacy) {
          await expect(mode).toContainText("读取授权未核实");
          await mode.click();
          const menu = page.getByRole("dialog");
          await expect(menu).toContainText("无法核实读取授权");
          await expect(menu).not.toContainText("当前会话需要逐项确认");
          await expect(
            menu.locator(".option.hi").filter({ hasText: "需要时询问" }),
          ).toHaveCount(0);
          await page.evaluate(() => window.dispatchEvent(new Event("focus")));
          await expect(menu).toContainText("无法核实读取授权");
          expect(reads).toBe(1);
          available = true;
          await menu.getByRole("button", { name: "重新核对权限" }).click();
        }
        await expect(mode).toContainText("读取免审批");
        await mode.click();
        await page
          .locator("#layer .option")
          .filter({ hasText: "撤销这条授权" })
          .click();
        await expect(mode).toContainText("需要时询问");
        expect(revoked).toBe(1);
      });
    },
  );

test("effort discovery offers retry only after failure", async ({ page }) => {
  await run(page, async (writes) => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route(
      "**/native*",
      async (route) => {
        await pending;
        await route.fulfill({ status: 503, json: {} });
      },
      { times: 1 },
    );
    await page.locator('[data-hint="思考强度"]').click();
    const menu = page.locator(".menu");
    await expect(menu.locator(".spin")).toBeVisible();
    const retry = menu.getByRole("button", { name: "重新检查" });
    const early = await retry.count();
    release();
    expect(early).toBe(0);
    await retry.click();
    await expect(menu.locator(".option").first()).toBeVisible();
    await expect(retry).toHaveCount(0);
    await page.keyboard.press("ArrowDown");
    await expect(menu.locator(".option").first()).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(menu).toHaveCount(0);
    await expect(page.locator(".box textarea")).toBeFocused();
    expect(writes).toEqual([]);
  });
});

test("returning editors use Enter until a new shortcut is chosen", async ({
  page,
}) => {
  await run(page, async (writes) => {
    await page.evaluate(() => {
      const key = Object.keys(localStorage).find((k) =>
        k.startsWith("yiwo.appearance."),
      )!;
      const saved = JSON.parse(localStorage.getItem(key)!);
      localStorage.setItem(
        key,
        JSON.stringify({ agents: saved.agents, enter: false, theme: "dark" }),
      );
    });
    await page.reload();
    const draft = page.locator("#main .box textarea");
    await draft.fill("one");
    await draft.press("Control+Enter");
    await expect(draft).toHaveValue("one\n");
    await page.getByRole("button", { name: "设置", exact: true }).click();
    const toggle = page.getByRole("switch", { name: "Enter 发送消息" });
    await expect(toggle).toHaveAttribute("aria-checked", "true");
    await toggle.click();
    await page.reload();
    await draft.fill("two");
    await draft.press("Enter");
    await expect(draft).toHaveValue("two\n");
    expect(writes).toEqual([]);
  });
});

test("default editor inserts Ctrl and Shift newlines without sending", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const draft = page.locator(".box textarea");
    await draft.fill("aaXXbb");
    await draft.evaluate((el: HTMLTextAreaElement) =>
      el.setSelectionRange(2, 4),
    );
    await draft.press("Control+Enter");
    await expect(draft).toHaveValue("aa\nbb");
    await draft.press("Shift+Enter");
    await expect(draft).toHaveValue("aa\n\nbb");
    await draft.fill("/");
    await draft.press("Control+Enter");
    await expect(draft).toHaveValue("/\n");
    expect(writes).toEqual([]);
  });
});

test("a session with startup-only reasoning keeps its level across pointer and keyboard input", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const s = sessions[0]!;
    const binding = {
      ...s,
      host: native.host,
      root: native.root,
      provider: "codex",
      bindingId: "binding" + s.id,
      effort: "low",
    };
    await page.route("**/capabilities*", (r) =>
      r.fulfill({
        json: {
          ...report(binding, s.id, 1),
          composer: { ...native.composer, catalogModels: false },
        },
      }),
    );
    const loaded = page.waitForResponse("**/capabilities*");
    await page.locator(".thread .entry").first().click();
    await loaded;
    const draft = page.locator("[data-pane] textarea").first();
    await draft.fill("keep this text");
    const level = page.locator('[data-hint="思考强度"]');
    await level.click();
    const menu = page.locator("#layer");
    await expect(menu).not.toContainText("另开会话");
    await expect(menu.locator(".option")).toHaveCount(1);
    await menu.locator(".option").click();
    await expect(level).toContainText("低");
    await page.locator(".modelName").click();
    const other = menu
      .locator("#modelList .option")
      .filter({ hasText: "Second" });
    await expect(menu.locator("#modelList .option")).toHaveCount(1);
    await expect(other).toHaveCount(0);
    await expect(menu).not.toContainText("另开会话");
    const search = menu.locator("#modelSearch");
    await search.fill("Second");
    await expect(menu.locator("#modelList .option")).toHaveCount(0);
    await search.press("Enter");
    await expect(search).toBeVisible();
    await search.clear();
    await expect(menu.locator("#modelList .option")).toHaveText("Example");
    await search.press("ArrowDown");
    await search.press("Enter");
    await page.keyboard.press("Escape");
    await expect(page.locator(".modelName")).toContainText("Example");
    await expect(level).toContainText("低");
    await expect(draft).toHaveValue("keep this text");
    expect(writes).toEqual([]);
  });
});

test("late file lookup leaves focus and suggestions in the other pane", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    let release!: () => void;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route("**/tree", (r) =>
      r.fulfill({
        json: {
          items: [{ name: "example.txt", kind: "file" }],
          nextCursor: null,
        },
      }),
    );
    await page.route("**/inputs/context", async (r) => {
      await held;
      await r.fulfill({
        json: {
          sessionId: sessions[1]!.id,
          items: [
            {
              name: "example.txt",
              path: "example.txt",
              mediaType: "text/plain",
              size: 1,
              sha256: "a".repeat(64),
              version: "b".repeat(64),
            },
          ],
        },
      });
    });
    await page.locator(".thread .entry").first().click();
    const left = page.locator("#main [data-pane] textarea");
    await left.fill("first");
    await page
      .locator(".thread .entry")
      .nth(1)
      .click({ modifiers: ["Shift"] });
    const right = page.locator("#right [data-pane] textarea");
    await right.fill("second @");
    const read = page.waitForRequest("**/inputs/context");
    await page.locator("#right .suggest .option").first().click();
    await read;
    await left.fill("first @");
    const suggestions = page.locator("#main .suggest");
    await expect(suggestions).toBeVisible();
    release();
    await expect(page.locator("#right .chips")).toContainText("example.txt");
    await expect(right).toHaveValue("second ");
    await expect(left).toBeFocused();
    await expect(suggestions).toBeVisible();
    await page.keyboard.type("x");
    await expect(left).toHaveValue("first @x");
    await expect(right).toHaveValue("second ");
    expect(writes).toEqual([]);
  });
});

test("one pending session retains distinct notifications and an unread-only badge", async ({
  page,
}) => {
  await run(page, async () => {
    const sid = sessions[0]!.id;
    await page.route("**/api/v1/sessions", (r) =>
      r.fulfill({
        json: {
          items: sessions.map((s) => ({ ...s, activity: "waiting_approval" })),
          nextCursor: null,
        },
      }),
    );
    await page.route("**/notifications", (r) =>
      r.fulfill({
        json: {
          items: [1, 2, 3].map((n) => ({
            id: String(n).repeat(32),
            sessionId: sid,
            kind: "approval",
            read: n === 3,
            revision: 1,
            seq: n,
            recordedAt: 100000 + n,
          })),
          nextCursor: null,
        },
      }),
    );
    await page.reload();
    const inbox = page.locator("#nav .navitem").filter({ hasText: "收件箱" });
    await expect(inbox.locator(".badge")).toHaveText("2");
    await inbox.click();
    const modal = page.getByRole("dialog");
    await expect(modal).toContainText("待处理 2");
    await expect(modal.locator(".option")).toHaveCount(2);
    await expect(
      modal.locator(".option").filter({ hasText: "Local checks" }),
    ).toContainText("2 条未读");
    await modal.getByText("全部动态").click();
    await expect(modal.locator('[data-alert="approval"]')).toHaveCount(3);
  });
});
test("Alt+N starts in the focused peer and preserves both compositions", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async (writes) => {
    const entry = page.locator(".thread .entry");
    await entry.first().click();
    const left = page.locator("#main [data-pane] textarea");
    await left.fill("main text");
    await entry.nth(1).click({ modifiers: ["Shift"] });
    const right = page.locator("#right [data-pane] textarea");
    await right.fill("peer text");
    await expect(left).toHaveAccessibleName(/主窗格消息.*Local checks/);
    await expect(right).toHaveAccessibleName(/副窗格消息.*Second session/);
    await right.press("Alt+n");
    await expect(page.locator("#right .targetInfo")).toContainText("main");
    await expect(left).toHaveValue("main text");
    await entry.nth(1).click({ modifiers: ["Shift"] });
    await expect(right).toHaveValue("peer text");
    expect(writes).toEqual([]);
  });
});
test("an unresolved or rejected capability check cannot send or probe an unsupported grant", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const s = sessions[0]!;
    const binding = {
      ...s,
      provider: "codex",
      bindingId: "binding" + s.id,
      effort: "low",
    };
    let release!: () => void;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    let reads = 0,
      allowed = false;
    await page.route("**/read-grants", (r) => {
      reads++;
      return r.fulfill({ status: 403 });
    });
    await page.route("**/capabilities*", async (r) => {
      await held;
      return r.fulfill(
        allowed
          ? { json: { ...report(binding, s.id, 1), composer: native.composer } }
          : { status: 403 },
      );
    });
    const request = page.waitForRequest("**/capabilities*");
    await page.locator(".thread .entry").first().click();
    const input = page.locator("[data-pane] textarea");
    await input.fill("preserve");
    await request;
    await input.press("Enter");
    const send = page.locator(".send");
    await expect(send).toBeDisabled();
    await expect(page.getByLabel("会话权限")).toContainText("核实权限");
    await expect(page.getByText("正在核对本会话的发送能力…")).toBeVisible();
    expect(reads).toBe(0);
    release();
    await expect(page.locator("[data-pane] [role=alert]")).toBeVisible();
    await input.press("Enter");
    await expect(input).toHaveValue("preserve");
    allowed = true;
    await page.locator("[data-pane] [role=alert] button").click();
    await expect(send).toBeEnabled();
    await expect(page.getByLabel("会话权限")).toContainText("需要时询问");
    await expect(input).toHaveValue("preserve");
    expect(writes).toEqual([]);
    expect(reads).toBe(0);
  });
});
test("failed worktree discovery and changed worktree version keep the draft and explain recovery", async ({
  page,
}) => {
  await run(page, async (writes) => {
    const id = "8".repeat(32);
    let failed = true,
      changed = false;
    await page.route("**/workspaces*", (r) =>
      r.fulfill(
        failed
          ? { status: 503 }
          : {
              json: {
                items: [
                  { id: project.workspaceId, execute: true, default: true },
                  {
                    id,
                    branch: "main",
                    expectedOid: (changed ? "d" : "f").repeat(40),
                    execute: true,
                    default: false,
                    gitWrite: true,
                    busy: true,
                    writableOverlap: true,
                  },
                ],
                nextCursor: null,
              },
            },
      ),
    );
    await page.route("**/native?workspaceId=*", (r) =>
      r.fulfill({ json: { ...native, workspaceId: id, root: "yiwo-" + id } }),
    );
    await page.locator(".thread .entry").first().click();
    await page.locator("[data-pane]").waitFor();
    await page.locator(".project button").last().click();
    const info = page.locator(".targetInfo");
    await expect(info).toContainText("无法加载工作树");
    failed = false;
    await info.getByRole("button", { name: "重试" }).click();
    await expect(info.locator("option").last()).toContainText(
      "使用中 · 写入范围重叠",
    );
    await info.locator("select").selectOption(id);
    await expect(info).toContainText("yiwo-" + id);
    const draft = page.locator("#main textarea");
    await draft.fill("check target");
    await expect(page.locator(".send")).toBeEnabled();
    changed = true;
    await draft.press("Enter");
    await expect(page.locator("#main [role=alert]")).toContainText("HEAD");
    await expect(info).not.toContainText("添加或登录");
    await expect(draft).toHaveValue("check target");
    expect(writes).toEqual([]);
  });
});
test("multi-project picker follows its trigger and path editing retains keyboard focus", async ({
  page,
}) => {
  await run(page, async () => {
    await page.route("**/api/v1/projects", (r) =>
      r.fulfill({
        json: {
          items: [
            project,
            { id: "7".repeat(32), name: "Q", workspaceId: "6".repeat(32) },
          ],
          nextCursor: null,
        },
      }),
    );
    await page.reload();
    await page.locator(".thread .entry").first().click();
    const n = page.locator("#nav .navitem").first();
    await n.click();
    const rect = (await n.boundingBox())!;
    const menu = await page.locator("#layer .menu").evaluate((el) => ({
      x: (el as HTMLElement).offsetLeft,
      y: (el as HTMLElement).offsetTop,
    }));
    expect(menu.x).toBeCloseTo(rect.x);
    expect(menu.y).toBeCloseTo(rect.y + rect.height + 4);
    await page.keyboard.press("Escape");
    await page.route("**/projects/directories", (r) =>
      r.fulfill({
        json: {
          path: "",
          host: "worker",
          git: true,
          directories: ["abc", "xyz"],
        },
      }),
    );
    await page.locator("#nav .section button").last().click();
    await page.locator("#dirs .option").first().waitFor();
    const path = page.locator("#path");
    await path.fill("a");
    await path.press("ArrowDown");
    await expect(path).toBeFocused();
  });
});
test("a reply in the secondary pane opens only that session and patch", async ({
  page,
}) =>
  run(page, async () => {
    const sid = sessions[1]!.id,
      turnId = "d".repeat(32);
    const exec = {
      ...sessions[1],
      host: native.host,
      root: native.root,
      provider: "codex",
      bindingId: "binding" + sid,
      effort: "low",
    };
    const attribution = {
      actor: { actorId: "1".repeat(32), clientKind: "web" },
      execution: exec,
    };
    const events: object[] = [];
    function evt(
      type: string,
      payload: object = { revision: 2 },
      itemId?: string,
    ) {
      events.push({
        version: 1,
        kind: "event",
        sessionId: sid,
        timestamp: "2026-12-18T12:00:00Z",
        seq: events.length + 1,
        turnId,
        requestId: "r",
        type,
        itemId,
        attribution,
        payload,
      });
    }
    evt("turn.accepted");
    evt("turn.started");
    evt("message.started", { role: "assistant" }, "reply");
    evt("message.delta", { text: "Review this" }, "reply");
    evt("message.completed", {}, "reply");
    evt(
      "tool.delta",
      {
        text: "diff --git a/test b/test\n--- a/test\n+++ b/test\n@@ -1 +1 @@\n-old\n+fixed\n",
      },
      turnId + "-diff-1",
    );
    evt("tool.completed", { exitCode: 0 }, turnId + "-diff-1");
    evt("turn.completed", { revision: 3 });
    await page.route("**/sessions/" + sid + "/snapshot*", (r) =>
      r.fulfill({
        json: {
          serverId: auth.serverId,
          sessionId: sid,
          epoch: "e",
          throughSeq: events.length,
          revision: 3,
          binding: exec,
          activeTurn: null,
          openItems: [],
          recentItems: [
            {
              kind: "message",
              itemId: "reply",
              turnId,
              role: "assistant",
              text: "Review this",
              attribution,
            },
          ],
        },
      }),
    );
    await page.route("**/sessions/" + sid + "/events?*", (r) => {
      const params = new URL(r.request().url()).searchParams,
        after = Number(params.get("afterSeq"));
      const items = events.slice(after, after + Number(params.get("limit")));
      return r.fulfill({
        json: {
          serverId: auth.serverId,
          sessionId: sid,
          epoch: "e",
          throughSeq: after + items.length,
          highSeq: events.length,
          items,
        },
      });
    });
    await page.locator(".thread .entry").first().click();
    await page.locator("#main [data-pane] textarea").fill("left");
    await page
      .locator(".thread .entry")
      .nth(1)
      .click({ modifiers: ["Shift"] });
    const requests: string[] = [];
    await page.route("**/changes?view=turns", (r) => {
      requests.push(
        new URL(r.request().url()).pathname.split("/sessions/")[1]!,
      );
      return r.fulfill({
        json: {
          partial: false,
          items: [
            {
              turnId,
              source: "toolReported",
              seq: 6,
              bindingId: "e".repeat(32),
              files: [
                {
                  path: "test",
                  patch: "--- a/test\n+++ b/test\n@@ -1 +1 @@\n-old\n+fixed\n",
                },
              ],
            },
          ],
        },
      });
    });
    await page
      .locator("#right button.file")
      .filter({ hasText: "test" })
      .first()
      .click();
    await expect(page).toHaveURL(
      new RegExp(sid + "/review/turn/" + turnId + "$"),
    );
    await expect(page.locator("#main [data-pane]")).toHaveAttribute(
      "data-pane",
      sid,
    );
    await expect(page.locator('#right [data-patch="test"]')).toBeVisible();
    expect(requests.length).toBeGreaterThan(0);
    expect(requests.every((p) => p === sid + "/changes")).toBe(true);
  }));
test("sharing requires explicit confirmation for the displayed member and access", async ({
  page,
}) =>
  run(page, async () => {
    const reader = "a".repeat(128);
    const mutations: string[] = [];
    await page.route("**/members", (r) =>
      r.fulfill({
        json: {
          aclRevision: 1,
          items: [{ userId: reader, scope: "view", approve: false }],
        },
      }),
    );
    await page.route("**/members/*", (r) => {
      mutations.push(r.request().method());
      return r.fulfill({ status: r.request().method() === "PUT" ? 404 : 204 });
    });
    await page.locator(".thread .entry").first().click();
    await page.locator(".thread").first().hover();
    await page.locator(".thread .ic").first().click();
    await page.setViewportSize({ width: 375, height: 710 });
    await page.getByText("分享与权限", { exact: true }).click();
    const member = page.locator(".shareMember bdi");
    await expect(member).toHaveText(reader);
    expect(
      await member.evaluate((el) => el.scrollWidth <= el.clientWidth),
    ).toBe(true);
    await page.getByPlaceholder("成员 ID").fill("tester");
    await page.getByText("分享只读权限", { exact: true }).click();
    const popup = page.getByRole("dialog");
    await expect(popup).toContainText("tester");
    await expect(popup).toContainText("附件");
    await popup.getByText("取消", { exact: true }).click();
    await page.getByText("撤销", { exact: true }).click();
    await expect(popup).toContainText(reader);
    expect(await popup.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
      true,
    );
    await expect(popup).toContainText("无法收回");
    expect(mutations).toEqual([]);
    await popup.getByRole("button", { name: "确认撤销" }).click();
    await expect(popup).toHaveCount(0);
    expect(mutations).toEqual(["DELETE"]);
    await page.getByText("分享只读权限", { exact: true }).click();
    await popup.getByRole("button", { name: "确认分享" }).click();
    await expect(page.locator("#right [role=alert]")).toContainText(
      "会话也可能不支持分享",
    );
    await expect(page.getByPlaceholder("成员 ID")).toHaveValue("tester");
    expect(mutations).toEqual(["DELETE", "PUT"]);
  }));
test("host defaults follow the global agent without a preferred model", async ({
  page,
}) =>
  run(page, async () => {
    await page.route("**/projects/agents?provider=claude", (r) =>
      r.fulfill({
        json: {
          provider: "claude",
          status: "ready",
          modelCount: 1,
          host: "worker",
          login: null,
        },
      }),
    );
    await page.route("**/native?provider=claude", (r) =>
      r.fulfill({
        json: {
          ...native,
          provider: "claude",
          composer: { ...native.composer, profileSlots: false },
          canManage: true,
          models: [
            {
              id: "claude-sonnet-4-6",
              inputs: ["text"],
              efforts: ["default"],
              defaultEffort: "default",
            },
          ],
        },
      }),
    );
    await page.locator("#nav footer .navitem").last().click();
    await page.locator("#settings nav").getByText("Agent 与模型").click();
    await page.locator(".agentHub .primary").click();
    await page
      .locator(".modal .option")
      .filter({ hasText: "Claude Code" })
      .click();
    await page.getByRole("button", { name: "添加并设为默认" }).click();
    await page.locator(".projectProfiles summary").click();
    await expect(page.getByLabel("默认 Agent", { exact: true })).toHaveValue(
      "claude",
    );
    await expect(page.getByLabel("默认模型", { exact: true })).toHaveValue(
      "claude-sonnet-4-6",
    );
    await expect(
      page.locator(".projectProfiles").getByText("连接配置", { exact: true }),
    ).toHaveCount(0);
    const rows = page.locator(".agentHub .option");
    await expect(page.locator(".projectProfiles .pref .accent")).toHaveCount(0);
    await expect(
      rows.filter({ hasText: "Claude Code" }).getByText("新会话默认使用"),
    ).toHaveCount(1);
    await expect(
      rows.filter({ hasText: "Codex" }).getByText("新会话默认使用"),
    ).toHaveCount(0);
    const select = page.getByLabel("默认 Agent", { exact: true });
    await select.selectOption("codex");
    await expect(
      rows.filter({ hasText: "Codex" }).getByText("新会话默认使用"),
    ).toHaveCount(1);
    await page
      .locator(".agentHub .option")
      .filter({ hasText: "Claude Code" })
      .click();
    await page
      .getByRole("dialog")
      .getByRole("button", { name: "设为默认", exact: true })
      .click();
    await expect(
      rows.filter({ hasText: "Claude Code" }).getByText("新会话默认使用"),
    ).toHaveCount(1);
    await expect(select).toHaveValue("claude");
    await expect(page.getByLabel("默认模型", { exact: true })).toHaveValue(
      "claude-sonnet-4-6",
    );
  }));

test("a failed capability service preserves the draft and handles an inconclusive grant once", async ({
  page,
}) =>
  run(page, async (writes) => {
    let reads = 0;
    await page.route("**/capabilities*", (r) => r.fulfill({ status: 503 }));
    await page.route("**/read-grants", (r) => {
      reads++;
      return r.fulfill({ status: 403 });
    });
    await page.locator(".thread .entry").first().click();
    const draft = page.locator("#main [data-pane] textarea");
    await draft.fill("retain");
    await expect(page.locator("#main [role=alert]")).toContainText(
      "无法核实会话能力",
    );
    await draft.press("Enter");
    await expect(draft).toHaveValue("retain");
    const permissions = page.getByLabel("会话权限");
    await expect(permissions).toContainText("读取授权未核实");
    await permissions.click();
    await expect(page.getByRole("dialog")).toContainText("无法核实读取授权");
    await page.keyboard.press("Escape");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await permissions.click();
    await expect(page.getByRole("dialog")).toContainText("无法核实读取授权");
    expect(reads).toBe(1);
    expect(writes).toEqual([]);
  }));

for (const status of [403, 500])
  test(
    "explicit read grant failure waits for manual recovery " + status,
    async ({ page }) =>
      run(page, async () => {
        const s = sessions[0]!;
        const binding = {
          ...s,
          provider: "codex",
          bindingId: "binding" + s.id,
          effort: "low",
        };
        let gets = 0,
          recovered = false;
        await page.route("**/capabilities*", (r) =>
          r.fulfill({
            json: {
              ...report(binding, s.id, 1),
              composer: { ...native.composer, optionalReads: true },
            },
          }),
        );
        await page.route("**/read-grants", (r) => {
          gets++;
          return recovered ? r.fallback() : r.fulfill({ status });
        });
        await page.locator(".thread .entry").first().click();
        const mode = page.locator("button[aria-label=会话权限]");
        await expect(mode).toContainText("读取授权核实失败");
        await mode.click();
        const menu = page.getByRole("dialog");
        await expect(menu).toContainText("重新核对权限");
        await expect(menu).not.toContainText("当前会话需要逐项确认");
        await page.evaluate(() => window.dispatchEvent(new Event("focus")));
        await expect(mode).toContainText("读取授权核实失败");
        expect(gets).toBe(1);
        recovered = true;
        await menu.getByRole("button", { name: "重新核对权限" }).click();
        await expect(mode).toContainText("需要时询问");
        expect(gets).toBe(2);
      }),
  );
for (const changed of ["model", "effort", "revision"])
  test(
    "cached launch waits for discovery and rejects changed " + changed,
    async ({ page }) =>
      run(page, async (writes) => {
        const draft = page.locator("#main textarea");
        await draft.fill("Draft for Example");
        await page.locator(".thread .entry").first().click();
        await expect(page.locator("#main [data-pane] textarea")).toBeVisible();
        let release!: () => void;
        const held = new Promise<void>((resolve) => {
          release = resolve;
        });
        await page.route("**/native", async (r) => {
          await held;
          const first = {
            ...native.models[0],
            ...(changed === "effort"
              ? { efforts: ["high"], defaultEffort: "high" }
              : { serviceRevision: 4 }),
          };
          return r.fulfill({
            json: {
              ...native,
              models:
                changed === "model"
                  ? [native.models[1]]
                  : [first, native.models[1]],
            },
          });
        });
        const request = page.waitForRequest("**/native");
        await page.keyboard.press("Alt+n");
        await request;
        await expect(draft).toHaveValue("Draft for Example");
        await draft.press("Enter");
        await expect(page.locator(".send")).toBeDisabled();
        release();
        await expect(page.locator("#main [role=alert]")).toContainText(
          "请重新选择",
        );
        await expect(page.locator(".send")).toBeDisabled();
        await draft.press("Enter");
        expect(writes).toEqual([]);
        await page.locator("#main .modelName").click();
        await page
          .locator("#modelList .option")
          .filter({ hasText: "Second" })
          .click();
        await expect(page.locator(".send")).toBeEnabled();
        await expect(draft).toHaveValue("Draft for Example");
        const launch = page.waitForRequest(
          (r) => r.method() === "POST" && r.url().endsWith("/sessions"),
        );
        await draft.press("Enter");
        expect((await launch).postDataJSON().model).toBe("Second");
      }),
  );

test("worktree rows inspect the selected checkout and recheck before removing", async ({
  page,
}) =>
  run(page, async (writes) => {
    const id = "9".repeat(32),
      expectedOid = "e".repeat(40);
    let busy = true,
      dirty = true,
      moved = false;
    const tree = { branch: "review", expectedOid, workspaceId: id };
    // Reading the selector still works when branch management is denied.
    await page.route("**/git/branches", (r) => r.fulfill({ status: 403 }), {
      times: 1,
    });
    await page.route("**/workspaces*", (r) =>
      r.fulfill({
        json: {
          items: [
            {
              id: project.workspaceId,
              default: true,
              root: "atlas",
              execute: true,
              gitWrite: true,
            },
            {
              ...tree,
              id,
              default: false,
              execute: true,
              gitWrite: true,
              busy,
              writableOverlap: true,
            },
          ],
          nextCursor: null,
        },
      }),
    );
    await page.route("**/worktrees", (r) =>
      r.request().method() === "GET"
        ? r.fulfill({ json: { items: [tree] } })
        : r.fallback(),
    );
    await page.route("**/workspaces/" + id + "/git/status", (r) =>
      r.fulfill({
        json: {
          head: moved ? "d".repeat(40) : expectedOid,
          branch: "review",
          revision: 1,
          staged: [],
          changes: dirty
            ? [{ path: "notes", change: "?", digest: "a".repeat(64) }]
            : [],
        },
      }),
    );
    await page.locator(".thread .entry").first().click();
    await page.locator("[data-pane]").waitFor();
    await page
      .getByRole("button", { name: "分支与工作树", exact: true })
      .click();
    const modal = page.getByRole("dialog");
    await expect(modal).toContainText("yiwo-" + id);
    await expect(modal).toContainText("使用中 · 写入范围重叠");
    await expect(modal).toContainText("未暂存或未跟踪 1 项");
    await modal.getByText("管理分支与工作树").click();
    const row = page
      .locator("#right .treeTarget")
      .filter({ hasText: "review" });
    const remove = row.getByRole("button", { name: "移除工作树" });
    const rename = row.getByRole("button", { name: "重命名分支" });
    const refresh = page.getByRole("button", { name: "刷新工作树状态" });
    await expect(row).toContainText("使用中");
    await expect(remove).toBeDisabled();
    busy = false;
    await refresh.click();
    await expect(row).not.toContainText("使用中");
    await expect(row).toContainText("未暂存或未跟踪 1 项");
    await expect(rename).toBeDisabled();
    await expect(remove).toBeDisabled();
    dirty = false;
    moved = true;
    await refresh.click();
    await expect(row).toContainText("与创建时不一致");
    await expect(remove).toBeDisabled();
    moved = false;
    await refresh.click();
    await expect(rename).toBeEnabled();
    await rename.click();
    await expect(modal).toContainText("yiwo-" + id);
    await expect(modal).toContainText(expectedOid);
    await page.keyboard.press("Escape");
    await remove.click();
    await expect(modal).toContainText("retired-yiwo-" + id);
    dirty = true;
    await modal.getByRole("button", { name: "确认", exact: true }).click();
    await expect(row).toContainText("未暂存或未跟踪 1 项");
    await expect(remove).toBeDisabled();
    expect(writes).toEqual([]);
  }));

test("a lost grant change is unconfirmed until an explicit read and is never resent", async ({
  page,
}) =>
  run(page, async () => {
    const s = sessions[0]!;
    const binding = {
      ...s,
      provider: "codex",
      bindingId: "binding" + s.id,
      effort: "low",
    };
    let reads = 0,
      changes = 0;
    await page.route("**/capabilities*", (r) =>
      r.fulfill({
        json: {
          ...report(binding, s.id, 1),
          composer: { ...native.composer, optionalReads: true },
        },
      }),
    );
    await page.route("**/read-grants", (r) => {
      if (r.request().method() === "PUT") {
        changes++;
        return r.fulfill({ status: 504 });
      }
      reads++;
      return r.fulfill({
        json: {
          sessionId: s.id,
          bindingId: binding.bindingId,
          version: changes + 1,
          revision: 1,
          acl: 1,
          policy: 1,
          project: 1,
          workspace: !changes,
          file: null,
          enabled: true,
          pending: null,
        },
      });
    });
    await page.locator(".thread .entry").first().click();
    const mode = page.locator("button[aria-label=会话权限]");
    await expect(mode).toContainText("读取免审批");
    await mode.click();
    const menu = page.getByRole("dialog");
    await menu.getByRole("button", { name: /撤销这条授权/ }).click();
    await expect(mode).toContainText("授权变更未确认");
    await mode.click();
    expect([reads, changes]).toEqual([1, 1]);
    await menu.getByRole("button", { name: "重新核对权限" }).click();
    await expect(mode).toContainText("需要时询问");
    expect([reads, changes]).toEqual([2, 1]);
  }));

test("optional approvals follow the server offer, explicit confirmation and revocation", async ({
  page,
}) => {
  await run(page, async () => {
    const s = sessions[0]!;
    const binding = {
      ...s,
      provider: "codex",
      bindingId: "binding" + s.id,
      effort: "low",
    };
    await page.route("**/capabilities*", (r) =>
      r.fulfill({
        json: {
          ...report(binding, s.id, 1),
          composer: {
            ...native.composer,
            optionalReads: false,
            sessionApprovals: true,
          },
        },
      }),
    );
    const modes: string[] = [];
    await page.route("**/read-grants", (r) => {
      if (r.request().method() === "PUT")
        modes.push(r.request().postDataJSON().mode);
      return r.fulfill({
        json: {
          sessionId: s.id,
          bindingId: binding.bindingId,
          revision: 1,
          acl: 1,
          policy: 1,
          project: 1,
          version: modes.length,
          enabled: false,
          workspace: false,
          pending: null,
          file: null,
          actions: true,
          automatic: modes.at(-1) === "automatic",
          optional: null,
          action: null,
        },
      });
    });
    await page.locator(".thread .entry").first().click();
    const mode = page.locator(".meta [data-act=mode]");
    await expect(mode).toContainText("需要时询问");
    const enter = async () => {
      await mode.click();
      await page.locator(".menu .option").filter({ hasText: "无审批" }).click();
      await expect(page.locator(".modal")).toContainText("原生强制确认");
    };
    await enter();
    await page.keyboard.press("Escape");
    expect(modes).toEqual([]);
    await enter();
    await page.getByRole("button", { name: "开启无审批", exact: true }).click();
    await expect(mode).toContainText("无审批");
    await mode.click();
    await page
      .locator(".menu .option")
      .filter({ hasText: "撤销这条授权" })
      .click();
    await expect(mode).toContainText("需要时询问");
    expect(modes).toEqual(["automatic", "ask"]);
  });
});

test("queued turns keep a single connected answer and live context hints", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await run(page, async () => {
    const s = sessions[0]!,
      sid = s.id,
      turnId = "e".repeat(32),
      bindingId = "binding" + sid;
    const binding = {
      ...s,
      host: native.host,
      root: native.root,
      provider: "codex",
      bindingId,
      effort: "low",
    };
    const attribution = {
      actor: { actorId: "lin", clientKind: "web" },
      execution: binding,
    };
    const events: object[] = [];
    function append(type: string, payload: object, itemId?: string) {
      events.push({
        version: 1,
        kind: "event",
        sessionId: sid,
        timestamp: "2026-12-18T12:00:00Z",
        seq: events.length + 1,
        turnId,
        requestId: "dispatch",
        type,
        itemId,
        attribution,
        payload,
      });
    }
    append("queue.dispatched", { entryId: "q", revision: 2 });
    append("turn.started", { revision: 2 });
    append("message.started", { role: "user" }, "question");
    append("message.delta", { text: "queued request" }, "question");
    append("message.completed", {}, "question");
    append("tool.started", { name: "Command" }, "tool");
    append(
      "tool.delta",
      { text: '{"log":"first\\nsecond","count":3}' },
      "tool",
    );
    append("tool.completed", { exitCode: 0 }, "tool");
    append("message.started", { role: "assistant" }, "answer");
    append("message.delta", { text: "queued " }, "answer");
    // Cross two backfill pages and the 128-delta coalescing limit.
    const middle = "x".repeat(144);
    for (const text of middle) append("message.delta", { text }, "answer");
    const reply = "queued " + middle + "reply";
    append("message.delta", { text: "reply" }, "answer");
    append("message.completed", {}, "answer");
    let serial = 0,
      filtered = false,
      truncated = false,
      indexed = true,
      trailing = false,
      more = false;
    const finish = events.length;
    const meta = {
      serverId: auth.serverId,
      sessionId: sid,
      epoch: "e",
      throughSeq: events.length,
    };
    const capacity = {
      kind: "metric",
      scope: "binding",
      unit: "tokens",
      source: "native",
      key: "context.limit",
      value: 200000,
    };
    let items = [capacity];
    await page.route("**/events?*", (r) => {
      const query = new URL(r.request().url()).searchParams;
      const after = Number(query.get("afterSeq"));
      const items = events.slice(after, after + Number(query.get("limit")));
      return r.fulfill({
        json: {
          ...meta,
          throughSeq: after + items.length,
          highSeq: events.length,
          items,
        },
      });
    });
    await page.route("**/snapshot*", (r) =>
      r.fulfill({
        json: {
          ...meta,
          binding,
          throughSeq: events.length,
          revision: more ? 4 : events.length > finish ? 3 : 2,
          activeTurn: more ? null : { turnId, state: "running", attribution },
          openItems: [],
          recentItems: [
            {
              turnId,
              itemId: "question",
              kind: "message",
              role: "user",
              text: "queued request",
              attribution,
            },
            {
              turnId,
              itemId: "answer",
              kind: "message",
              role: "assistant",
              text: reply,
              attribution,
            },
            ...(more
              ? [
                  {
                    turnId,
                    itemId: "steer",
                    kind: "message",
                    role: "user",
                    text: "follow-up",
                    attribution,
                  },
                  {
                    turnId,
                    itemId: "second",
                    kind: "message",
                    role: "assistant",
                    text: "next item",
                    attribution,
                  },
                ]
              : []),
          ],
          thinkingBlocks:
            indexed && !filtered
              ? {
                  turnId,
                  revision: serial + 1,
                  parts: [
                    { offset: 0, afterSeq: 5 },
                    { offset: 9, afterSeq: 8 },
                    { offset: 24, afterSeq: 130 },
                    ...(trailing ? [{ offset: 30, afterSeq: finish + 2 }] : []),
                  ],
                }
              : undefined,
          display: {
            kind: "display",
            type: "display.updated",
            serial: ++serial,
            version: 1,
            sessionId: sid,
            bindingId,
            throughSeq: events.length,
            items,
            thinking: {
              turnId,
              status: truncated
                ? "receiving"
                : trailing && !more
                  ? "active"
                  : "ended",
              text: filtered
                ? ""
                : "第一段\nqueued thought\nthird" +
                  (trailing && !truncated ? "\nlast phase" : ""),
              revision: serial,
              limited: filtered || truncated,
            },
          },
        },
      }),
    );
    await page.locator(".thread .entry").first().click();
    const answer = page.locator(".conversation .user ~ article.answer");
    await expect(page.locator(".conversation > article.answer")).toHaveCount(1);
    await expect(answer.locator(".agent ~ .stream ~ .trace")).toContainText(
      "运行命令",
    );
    await expect(answer.locator(".trace ~ [data-item]")).toContainText([
      "queued",
      "reply",
    ]);
    await expect(page.locator(".conversation > .banner")).toContainText(
      "已派发排队消息",
    );
    const peeks = answer.locator(".stream.settled .peek");
    await expect(peeks).toHaveCount(3);
    await expect(
      answer.locator(".trace ~ .stream ~ [data-item] + .stream + [data-item]"),
    ).toContainText("reply");
    await peeks.first().click();
    await expect(answer.locator(".flowBody")).toHaveText("第一段");
    await peeks.nth(1).click();
    await expect(answer.locator(".flowBody")).toHaveText([
      "第一段",
      "queued thought",
    ]);
    await peeks.first().click();
    await expect(answer.locator(".flowBody")).toHaveText("queued thought");
    await peeks.nth(1).click();
    const hint = page.locator("#tip"),
      meter = page.locator(".runDetails");
    await meter.locator(".meter").hover();
    await expect(hint).toContainText("200000 tok");
    await expect(hint).toContainText("未报告");
    await expect(hint).not.toContainText("%");
    const used = {
      ...capacity,
      key: "context.used",
      source: "estimated",
      value: 60000,
    };
    items = [capacity, used];
    await expect(hint).toContainText("估算 30%");
    await expect(hint).toContainText("估算 140000 tok");
    await expect(meter).toContainText("≈30%");
    await page.mouse.move(1, 1);
    await page.locator(".thinkPref").focus();
    await page.keyboard.press("Tab");
    await expect(meter).toBeFocused();
    await expect(hint).toContainText("估算 60000 tok");
    items = [capacity, { ...used, source: "native", value: 0 }];
    await expect(hint).toContainText("0%");
    await expect(hint).not.toContainText("估算");
    items = [];
    await expect(hint).not.toContainText("200000");
    await expect(hint).toContainText("未报告");
    await page.reload();
    await expect(
      page.locator(".conversation .user ~ .answer .agent"),
    ).toHaveCount(1);
    await expect(page.locator(".answer .trace")).toHaveCount(1);
    await expect(peeks).toHaveCount(3);
    await expect(
      answer.locator(".trace ~ [data-item]").last().locator(".markdown"),
    ).toHaveText(middle.slice(120) + "reply");
    await page
      .context()
      .grantPermissions(["clipboard-read", "clipboard-write"]);
    async function actions(text: string) {
      const editor = page.locator(".box textarea").first();
      await page.getByRole("button", { name: "复制回答", exact: true }).click();
      await expect
        .poll(() => page.evaluate(() => navigator.clipboard.readText()))
        .toBe(text);
      await page
        .getByRole("button", { name: "引用到输入框", exact: true })
        .click();
      await expect(editor).toHaveValue(
        text
          .split("\n")
          .map((v) => "> " + v)
          .join("\n") + "\n",
      );
      await editor.fill("");
    }
    trailing = true;
    filtered = true;
    append("tool.started", { name: "Command" }, "later");
    append("tool.completed", { exitCode: 0 }, "later");
    await expect(answer.locator(".trace + .stream .flowStatus")).toBeVisible();
    await expect(peeks).toHaveCount(0);
    filtered = false;
    truncated = true;
    await expect(answer.locator(".trace + .stream .flowStatus")).toContainText(
      "接收中",
    );
    await expect(peeks).toHaveCount(3);
    truncated = false;
    const live = answer.locator(".stream:not(.settled)");
    await expect(live).toHaveCount(1);
    append("queue.cancelled", { entryId: "q2", revision: 3 });
    await expect(
      answer.locator(".stream:not(.settled) + .banner"),
    ).toContainText("排队消息已撤回");
    await expect(live).toHaveCount(1);
    await page.reload();
    await expect(
      answer.locator(".stream:not(.settled) + .banner"),
    ).toContainText("排队消息已撤回");
    more = true;
    append("message.started", { role: "user" }, "steer");
    append("message.delta", { text: "follow-up" }, "steer");
    append("message.completed", {}, "steer");
    append("message.started", { role: "assistant" }, "second");
    append("message.delta", { text: "next item" }, "second");
    append("message.completed", {}, "second");
    append("turn.completed", { revision: 4 });
    await expect(
      page.locator(".user[data-item=steer] + .answer"),
    ).toContainText("next item");
    await expect(answer.locator(".agent")).toHaveCount(1);
    await expect(peeks).toHaveCount(4);
    await actions(reply + "\n\nnext item");
    indexed = false;
    await expect(peeks).toHaveCount(1);
    await actions(reply + "\n\nnext item");
    await page.locator(".thinkPref").click();
    await expect(page.locator(".menu .option")).toHaveCount(3);
    await expect(page.locator(".menu button")).toHaveCount(3);
    await page.keyboard.press("Escape");
    await meter.click();
    await expect(page.locator(".runtimeExtras")).toBeVisible();
    await expect(page.locator(".runtimeExtras")).not.toContainText("思考显示");
    await page.getByRole("button", { name: "输出", exact: true }).click();
    const terminal = page.locator(".executionBody");
    await expect(terminal).toContainText(/first\s+second/);
    await page.getByText("查看原文", { exact: true }).click();
    await expect(terminal).toContainText("first\\nsecond");
    await page.getByText("格式化", { exact: true }).click();
    await expect(terminal).toContainText(/first\s+second/);
    const thread = page.locator(".thread .entry").first();
    const rect = (await thread.boundingBox())!;
    await thread.click({ button: "right", position: { x: 80, y: 12 } });
    const menu = page.locator(".menu");
    await expect(menu).toBeVisible();
    await expect
      .poll(async () => Math.round((await menu.boundingBox())!.x))
      .toBe(Math.round(rect.x + 80));
    await page.keyboard.press("Escape");
    await page.locator(".account").click();
    await expect(
      menu.locator(".option").first().locator(".accent"),
    ).toHaveCount(1);
    await expect(menu).toContainText("切换明暗主题");
  });
});

test("only joined agents appear in defaults and searches, and removal preserves the draft target", async ({
  page,
}) => {
  page.setDefaultTimeout(4000);
  const requested = new Set<string>();
  page.on("request", (r) => {
    const url = new URL(r.url());
    if (url.pathname.endsWith("/native"))
      requested.add(url.searchParams.get("provider") ?? "codex");
  });
  await run(
    page,
    async (writes) => {
      await page.route("**/projects/agents?provider=rpi", (r) =>
        r.fulfill({
          json: {
            provider: "rpi",
            status: "ready",
            host: "worker",
            login: null,
            modelCount: 1,
          },
        }),
      );
      await page.route("**/native?provider=rpi", (r) =>
        r.fulfill({
          json: {
            ...native,
            provider: "rpi",
            models: [{ ...native.models[0], id: "sample/One" }],
          },
        }),
      );
      await expect(page.locator(".modelName")).toHaveCount(0);
      expect([...requested]).toEqual([]);
      await page.getByText("先加入 Agent，再开始会话").click();
      const join = async () => {
        await page.locator(".agentHub .primary").click();
        await page.locator(".modal .option").filter({ hasText: "RPi" }).click();
        await page.getByText("添加并设为默认").click();
        await expect(page.locator(".agentHub .option")).toHaveCount(1);
      };
      await join();
      await page.locator(".projectProfiles summary").click();
      await expect(
        page.getByLabel("默认 Agent", { exact: true }).locator("option"),
      ).toHaveText(["RPi"]);
      await page.keyboard.press("Escape");
      const picker = page.locator("#main .modelName");
      await expect(picker).toContainText("sample/One");
      await picker.click();
      await expect(
        page.locator(".optGrid > div:first-child .option"),
      ).toHaveText(["RPi"]);
      await page.locator("#modelSearch").fill("One");
      await expect(page.locator("#modelList")).toContainText("sample/One");
      await page.keyboard.press("Escape");
      const box = page.locator("#main textarea").first();
      await box.fill("keep original target");
      await expect(page.locator("#main .send")).toBeEnabled();
      await page.locator("#nav footer .navitem").last().click();
      await page.locator("#settings nav").getByText("Agent 与模型").click();
      await page.locator(".agentHub .option").click();
      await page.getByText("从我的列表中移除").click();
      await expect(page.locator(".projectProfiles")).toHaveCount(0);
      await page.keyboard.press("Escape");
      await expect(box).toHaveValue("keep original target");
      await expect(page.locator("#main .send")).toBeDisabled();
      await box.press("Enter");
      await page.getByText("加入 RPi 后继续").click();
      await join();
      await page.keyboard.press("Escape");
      await expect(box).toHaveValue("keep original target");
      await expect(page.locator("#main .send")).toBeEnabled();
      expect([...requested]).toEqual(["rpi"]);
      expect(writes).toEqual([]);
    },
    undefined,
    [],
  );
});

for (const stage of ["workspace", "create", "unrelated", "prepare"] as const)
  test("delayed agent removal " + stage, async ({ page }) => {
    page.setDefaultTimeout(4500);
    await run(
      page,
      async (writes) => {
        const update = await peerList(page);
        const prepare = stage === "prepare";
        if (prepare) {
          await page.locator(".thread .entry").first().click();
          const draft = page.locator("[data-pane] .box textarea");
          await draft.press("Control+k");
          await page.locator("#query").fill("仅本轮参数");
          await page.locator("#query").press("Enter");
          await page.locator("#onceModel").selectOption("Second");
          await page.locator("#onceEffort").selectOption("high");
          await page.getByText("应用到下一条", { exact: true }).click();
        }
        const draft = page.locator("#main .box textarea");
        await draft.fill("explicit send");
        const send = page.locator("#main .send");
        await expect(send).toBeEnabled();
        let release!: () => void, begin!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        const started = new Promise<void>((resolve) => {
          begin = resolve;
        });
        let creates = 0;
        await page.route("**/sessions", async (r) => {
          if (r.request().method() !== "POST") return r.fallback();
          creates++;
          begin();
          await gate;
          await r.fulfill({ json: sessions[0], status: 201 });
        });
        if (prepare || stage === "workspace") {
          await page.route(
            prepare ? "**/native" : "**/workspaces",
            async (r) => {
              begin();
              await gate;
              await r.fallback();
            },
            { times: 1 },
          );
        }
        await send.click();
        await started;
        await update(
          stage === "unrelated" ? ["codex"] : stage === "create" ? [] : ["rpi"],
        );
        if (stage === "unrelated") {
          release();
          await expect
            .poll(() => writes.filter((x) => x.endsWith("/commands")).length)
            .toBe(1);
        } else {
          await expect(
            page.locator(".modelName").filter({ hasText: "Codex" }),
          ).toHaveCount(0);
          if (prepare)
            await expect(page.locator(".box .pill.accent")).toBeDisabled();
          else await expect(page.getByText("加入 Codex 后继续")).toBeVisible();
          release();
          if (!prepare)
            await expect(page.getByText(/已移除目标 Agent/)).toBeVisible();
          await expect(draft).toHaveValue("explicit send");
          await expect(send).toBeDisabled();
          expect(creates).toBe(stage === "create" ? 1 : 0);
          if (stage === "create") {
            await page.route("**/projects/agents?provider=codex", (r) =>
              r.fulfill({
                json: {
                  provider: "codex",
                  host: "worker",
                  modelCount: 2,
                  status: "ready",
                  login: null,
                },
              }),
            );
            await page.getByText("加入 Codex 后继续").click();
            await page.locator(".agentHub .primary").click();
            await page
              .locator(".modal .option")
              .filter({ hasText: "Codex" })
              .click();
            await page.getByText("添加并设为默认").click();
            await page.keyboard.press("Escape");
          } else await update(["codex"]);
          await expect(send).toBeEnabled();
          await expect(draft).toHaveValue("explicit send");
          const commands = () => writes.filter((x) => x.endsWith("/commands"));
          expect(commands()).toEqual([]);
          if (stage === "create") {
            const path = "sessions/" + sessions[0]!.id;
            await page.route(
              "**/" + path + "/snapshot",
              (r) => r.fulfill({ status: 403 }),
              { times: 1 },
            );
            await send.click();
            await expect(send).toBeEnabled();
            expect(creates).toBe(1);
            expect(commands()).toEqual([]);
            await expect(draft).toHaveValue("explicit send");
            await send.click();
            await expect.poll(commands).toEqual([path + "/commands"]);
            expect(creates).toBe(1);
          }
        }
        expect(
          await page.evaluate(() => {
            const key = Object.keys(localStorage).find((k) =>
              k.startsWith("yiwo.appearance."),
            )!;
            return JSON.parse(localStorage.getItem(key)!).agents;
          }),
        ).toEqual(["codex"]);
      },
      undefined,
      ["codex", "rpi"],
    );
  });

test("recheck the selected handoff destination before creating a preview", async ({
  page,
}) => {
  await run(
    page,
    async () => {
      const s = sessions[0]!;
      const binding = {
        ...s,
        profileId: "claude",
        provider: "claude",
        effort: "default",
        bindingId: "binding" + s.id,
        root: native.root,
        host: native.host,
      };
      const composer = {
        ...native.composer,
        profileSlots: false,
        catalogModels: false,
        handoffTargets: ["rpi"],
      };
      await page.route("**/sessions/" + s.id, (r) =>
        r.fulfill({ json: binding }),
      );
      await page.route("**/sessions/*/snapshot", (r) =>
        r.fulfill({
          json: {
            serverId: auth.serverId,
            sessionId: s.id,
            epoch: "e",
            throughSeq: 0,
            revision: 1,
            binding,
            activeTurn: null,
            openItems: [],
            recentItems: [],
          },
        }),
      );
      let source = "ready";
      await page.route("**/sessions/*/capabilities", (r) => {
        const base = report(binding, s.id, 1);
        if (source === "ready")
          return r.fulfill({ json: { ...base, composer } });
        const off = { state: "unavailable", reason: "unsupported" };
        const features = Object.fromEntries(
          Object.keys(base.capabilityCatalog.features).map((name) => [
            name,
            { reported: off, integration: off, effective: off },
          ]),
        );
        return r.fulfill({
          json: {
            ...base,
            literal: false,
            status: source,
            composer,
            capabilityCatalog: { ...base.capabilityCatalog, features },
          },
        });
      });
      let revision = 12;
      let efforts = ["low", "high"];
      await page.route("**/native?provider=rpi", (r) =>
        r.fulfill({
          json: {
            ...native,
            composer: { ...composer, handoffTargets: ["claude"] },
            provider: "rpi",
            models: [
              {
                id: "sample/One",
                efforts,
                defaultEffort: efforts[0],
                serviceRevision: revision,
                inputs: ["text"],
              },
            ],
          },
        }),
      );
      const previews: unknown[] = [];
      await page.route("**/handoffs", (r) => {
        previews.push(r.request().postDataJSON());
        return r.fulfill({ status: 409 });
      });
      await page.locator(".thread .entry").first().click();
      const choose = async () => {
        await page.locator("#main .modelName").click();
        await page.locator(".optGrid .option").getByText("RPi").click();
        await page
          .locator("#modelList .option")
          .filter({ hasText: "sample/One" })
          .click();
      };
      await choose();
      const summary = page.getByPlaceholder("交接摘要（可选）");
      await summary.fill("only after review");
      const preview = page.getByRole("button", { name: "预览交接" });
      revision++;
      await preview.click();
      const alert = page.getByRole("dialog").getByRole("alert");
      await expect(alert).toBeVisible();
      expect(previews).toEqual([]);
      await expect(summary).toHaveValue("only after review");
      await page.getByRole("button", { name: "取消", exact: true }).click();
      await choose();
      efforts = ["high"];
      await preview.click();
      await expect(alert).toBeVisible();
      expect(previews).toEqual([]);
      await page.getByRole("button", { name: "取消", exact: true }).click();
      await choose();
      await preview.click();
      await expect
        .poll(() => previews)
        .toEqual([
          {
            mode: "Summary",
            targetProfileId: "rpi",
            targetModel: "sample/One",
            targetEffort: "high",
            targetProfileRevision: revision,
          },
        ]);
      // A source report that cannot verify other capabilities must not block
      // a handoff target the server still exposes to this session.
      await page.getByRole("button", { name: "取消", exact: true }).click();
      source = "unavailable";
      await choose();
      await preview.click();
      await expect.poll(() => previews).toHaveLength(2);
    },
    undefined,
    ["codex", "claude", "rpi"],
  );
});
