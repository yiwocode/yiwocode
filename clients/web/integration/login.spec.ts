import { account } from "./desk";
import { test, expect, type Page } from "@playwright/test";
const a = process.env.YIWO_A!,
  b = process.env.YIWO_B!;
async function signIn(page: Page, name: string, password = "fixture-password") {
  await page.getByLabel("Username").fill(name);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
}
test("paste a password without displaying it", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"], {
    origin: a,
  });
  await page.goto(a);
  await page.getByLabel("Username").fill("member");
  const password = page.getByLabel("Password", { exact: true });
  await expect(password).toHaveAttribute("type", "password");
  await password.focus();
  await page.evaluate(() => navigator.clipboard.writeText("fixture-password"));
  await page.keyboard.press("ControlOrMeta+v");
  await expect(password).toHaveValue("fixture-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.locator(".desk")).toBeVisible();
  await account(page);
  await page.getByText("Sign out").click();
});

test("two hosts keep independent logins and local work", async ({
  page,
  context,
}) => {
  await page.goto(a);
  await signIn(page, "member");
  await page.getByLabel("Draft", { exact: true }).fill("private draft");
  await page.getByLabel("Local selection").fill("private selection");
  await account(page);
  await page.getByRole("button", { name: "Switch service" }).click();
  const address = page.getByLabel("Trusted HTTPS or loopback origin");
  await address.fill(a);
  await page.getByText("Review address").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await address.fill(b);
  await page.getByText("Review address").click();
  await page.getByText("Confirm switch").click();
  await page.waitForURL(b + "/");
  await signIn(page, "member");
  await expect(page.getByLabel("Draft", { exact: true })).toHaveValue("");
  await expect(page.getByLabel("Local selection")).toHaveValue("");
  const cookies = (await context.cookies()).filter(
    (c) => c.name === "yiwo_session",
  );
  expect(cookies.length).toBe(2);
  expect(
    cookies.every((c) => c.httpOnly && c.sameSite === "Strict"),
  ).toBeTruthy();
  expect(cookies[0]?.value !== cookies[1]?.value).toBeTruthy();
  await account(page);
  await page.getByText("Sign out").click();
  await expect(page.getByLabel("Username")).toBeVisible();
  await page.goto(a);
  await expect(page.locator(".desk")).toBeVisible();
  await expect(page.getByLabel("Draft", { exact: true })).toHaveValue("");
  await account(page);
  await page.getByText("Sign out").click();
  await expect(page.getByLabel("Username")).toBeVisible();
});

import { createHmac } from "node:crypto";

// Compute a single code from the disposable enrollment in this test.
function totp(seed: string) {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  const bits = [...seed]
    .map((c) => alphabet.indexOf(c).toString(2).padStart(5, "0"))
    .join("");
  const key = Buffer.from(
    (bits.match(/.{8}/g) ?? []).map((b) => parseInt(b, 2)),
  );
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const mac = createHmac("sha1", key).update(counter).digest();
  const value = mac.readUInt32BE(mac.readUInt8(19) & 15) & 0x7fffffff;
  return String(value % 1000000).padStart(6, "0");
}

for (const [label, url] of [
  ["first", a],
  ["second", b],
] as const) {
  test("restricted password and MFA on " + label, async ({ page }) => {
    const requests: string[] = [];
    page.on("request", (r) => requests.push(r.url()));
    await page.goto(url);
    await signIn(page, "temporary");
    await expect(page.getByText("Change password")).toBeVisible();
    await expect(page.getByLabel("Second factor, if enabled")).toHaveCount(0);
    expect(
      await page.evaluate(
        async () =>
          (
            await fetch(
              `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/projects`,
            )
          ).status,
      ),
    ).toBe(401);
    await page.getByLabel("Current password").fill("fixture-password");
    await page.getByLabel("New password").fill("new fixture password");
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    await signIn(page, "temporary", "new fixture password");
    await account(page);
    await page.getByText("Sign out").click();
    const optIn = page.getByRole("checkbox", {
      name: "Set up two-factor authentication",
    });
    await expect(optIn).not.toBeChecked();
    await optIn.check();
    await signIn(page, "admin");
    await expect(page.getByLabel("Current password")).toBeVisible();
    await page.getByText("Cancel sign-in").click();
    await expect(optIn).not.toBeChecked();
    await signIn(page, "admin");
    await account(page);
    await page.getByText("Sign out").click();
    await optIn.check();
    await signIn(page, "admin");
    await page.getByLabel("Current password").fill("fixture-password");
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    const seed = await page.getByTestId("secret").innerText();
    if (Date.now() % 30000 > 27000)
      await new Promise((resolve) => setTimeout(resolve, 3100));
    await page.getByLabel("Authenticator code").fill(totp(seed));
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    const codes = (await page.locator("pre").innerText()).split("\n");
    expect(codes.length).toBe(8);
    await page.getByText("I have saved the codes").click();
    await signIn(page, "admin");
    await expect(
      page.getByLabel("Authenticator or recovery code"),
    ).toBeVisible();
    expect(
      await page.evaluate(async () => {
        const { csrfToken } = await (
          await fetch(
            `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
          )
        ).json();
        const denied = await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/mfa`,
          {
            method: "POST",
            headers: {
              "X-CSRF-Token": csrfToken,
              "Content-Type": "application/json",
            },
            body: JSON.stringify({ challengeId: "mismatch", code: "000000" }),
          },
        );
        return denied.status;
      }),
    ).toBe(403);
    await page.getByLabel("Authenticator or recovery code").fill(codes[0]!);
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(page.locator(".desk")).toBeVisible();
    expect(
      await page.evaluate(
        async () =>
          (
            await fetch(
              `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/logout`,
              {
                method: "POST",
                headers: { "X-CSRF-Token": "wrong" },
              },
            )
          ).status,
      ),
    ).toBe(403);
    expect(
      await page.evaluate(
        async () =>
          (
            await fetch(
              `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/server`,
              {
                headers: { "X-Yiwo-Device": "stale" },
              },
            )
          ).status,
      ),
    ).toBe(403);
    await page.reload();
    await account(page);
    await page.getByText("Sign out").click();
    await expect(page.getByLabel("Username")).toBeVisible();
    expect(
      requests.every(
        (path) =>
          new URL(path).origin === url &&
          !path.includes("?") &&
          !path.includes("#"),
      ),
    ).toBeTruthy();
    expect(
      await page.evaluate(
        () =>
          document.cookie === "" &&
          !localStorage.length &&
          !sessionStorage.length,
      ),
    ).toBeTruthy();
  });
}

test("failed logout retains same-device drafts and never retries a write", async ({
  page,
}) => {
  let count = 0;
  await page.route("**/api/v1/auth/logout", async (route) => {
    count++;
    if (count === 1) return route.fulfill({ status: 403 });
    await route.continue();
  });
  await page.goto(a);
  await signIn(page, "peer");
  const draft = page.getByLabel("Draft", { exact: true });
  await draft.fill("keep");
  await page.getByLabel("Local selection").fill("local");
  await account(page);
  await page.getByText("Sign out").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByText("Sign out")).toBeEnabled();
  await expect(draft).toHaveValue("keep");
  await expect(page.getByLabel("Local selection")).toHaveValue("local");
  expect(count).toBe(1);
  await account(page);
  await page.getByText("Sign out").click();
  await expect(page.getByLabel("Username")).toBeVisible();
});

for (const changed of [false, true]) {
  test(
    changed
      ? "changed device drops drafts without logout"
      : "refresh stale CSRF before logout",
    async ({ page }) => {
      await page.addInitScript((change) => {
        const send = window.fetch;
        let step = 0;
        window.fetch = async (...args) => {
          const reply = await send(...args);
          if (!reply.ok || !reply.url.endsWith("/auth/browser")) return reply;
          const data = await reply.clone().json();
          if (data.state === "authenticated" && ++step === (change ? 2 : 1)) {
            if (change) data.deviceId = "f".repeat(32);
            else data.csrfToken = "0".repeat(64);
            return Response.json(data);
          }
          return reply;
        };
      }, changed);
      let count = 0;
      page.on("request", (r) => {
        if (r.url().endsWith("/auth/logout")) count++;
      });
      await page.goto(b);
      await signIn(page, "peer");
      const draft = page.getByLabel("Draft", { exact: true });
      await draft.fill("private");
      await account(page);
      await page.getByText("Sign out").click();
      if (changed) {
        await expect(page.getByRole("alert")).toBeVisible();
        await expect(draft).toHaveValue("");
        expect(count).toBe(0);
        await account(page);
        await page.getByText("Sign out").click();
      }
      await expect(page.getByLabel("Username")).toBeVisible();
      expect(count).toBe(1);
    },
  );
}
test("Chinese dark mode and focus after Escape", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto(a);
  await page.getByText("中文").click();
  const open = page.getByRole("button", { name: "切换服务" });
  await open.click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(open).toBeFocused();
  await expect(page.locator("html")).toHaveCSS(
    "background-color",
    "rgb(30, 31, 33)",
  );
});

test("manage my own factor and revoke prior logins", async ({ page }) => {
  await page.goto(a);
  await signIn(page, "setup");
  const open = page.getByRole("button", { name: "Account security" });
  const dialog = page.getByRole("dialog");
  await account(page);
  await open.click();
  const password = dialog.getByLabel("Current password");
  await password.fill("fixture-password");
  await password.dispatchEvent("compositionstart");
  await page.keyboard.press("Enter");
  await expect(password).toHaveValue("fixture-password");
  await password.dispatchEvent("compositionend");
  await page.keyboard.press("Escape");
  await expect(page.locator("dialog input[name=password]")).toHaveCount(0);
  for (const cancel of [true, false]) {
    await account(page);
    await open.click();
    await dialog.getByLabel("Current password").fill("fixture-password");
    await dialog.getByText("Set up two-factor authentication").click();
    await expect(dialog.getByTestId("factor-secret")).toBeVisible();
    if (cancel) await dialog.getByText("Cancel").click();
  }
  const seed = await dialog.getByTestId("factor-secret").innerText();
  if (Date.now() % 30000 > 27000)
    await new Promise((resolve) => setTimeout(resolve, 3100));
  await dialog.getByLabel("Authenticator code").fill(totp(seed));
  // Let the inbox observe revoked access before delivering the one-time response.
  await page.route(
    "**/api/v1/auth/factor",
    async (route) => {
      const response = await route.fetch();
      await page.waitForResponse(
        (r) => r.url().includes("/api/v1/notifications") && r.status() === 401,
        { timeout: 7100 },
      );
      await expect(page.getByLabel("Draft", { exact: true })).toHaveCount(0);
      await route.fulfill({ response });
    },
    { times: 1 },
  );
  await dialog.getByText("Verify and enable").click();
  const codes = (await page.locator("pre").innerText()).split("\n");
  expect(codes.length).toBe(8);
  await page.getByText("I have saved the codes").click();
  await signIn(page, "setup");
  await page.getByLabel("Authenticator or recovery code").fill(codes[0]!);
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await account(page);
  await open.click();
  await dialog.getByLabel("Current password").fill("fixture-password");
  await dialog.getByLabel("New authenticator or recovery code").fill(codes[1]!);
  await dialog.getByText("Disable two-factor authentication").click();
  await expect(dialog.getByLabel("Current password")).toHaveValue(
    "fixture-password",
  );
  await dialog.getByRole("checkbox").check();
  await dialog.getByText("Disable two-factor authentication").click();
  await signIn(page, "setup");
  await expect(page.locator(".desk")).toBeVisible();
});

test("bound temporary password requires a new second factor", async ({
  page,
}) => {
  await page.route("**/api/v1/auth/browser", (route) =>
    route.fulfill({
      json: {
        state: "restricted",
        next: "password",
        hasFactor: true,
        csrfToken: "a".repeat(64),
      },
    }),
  );
  await page.goto(b);
  const field = page.getByLabel("Second factor, if enabled");
  await expect(field).toBeVisible();
  await expect(field).toHaveAttribute("required", "");
});

test("offline sign out drops work and refuses the old local login on reconnect", async ({
  page,
  context,
}) => {
  await page.goto(a);
  await signIn(page, "peer");
  await page.getByLabel("Draft", { exact: true }).fill("private");
  await context.setOffline(true);
  await account(page);
  await page.getByText("Sign out").click();
  await expect(page.getByRole("alert")).toContainText(
    "Remote revocation is unconfirmed",
  );
  await expect(page.getByLabel("Draft", { exact: true })).toHaveCount(0);
  await context.setOffline(false);
  await page.reload();
  await expect(page.getByLabel("Username")).toBeVisible();
  expect(
    (await context.cookies()).some(
      (c) => c.name === "yiwo_refresh" || c.name === "yiwo_session",
    ),
  ).toBeFalsy();
});

test("blocked cookie writes during offline logout clear both workspaces", async ({
  page,
  context,
}) => {
  await page.goto(b);
  await signIn(page, "member");
  await page.getByLabel("Draft", { exact: true }).fill("private");
  const peer = await context.newPage();
  await peer.goto(b);
  await peer.getByLabel("Draft", { exact: true }).fill("private");
  await page.evaluate(
    () =>
      Object.defineProperty(document, "cookie", {
        set() {
          throw new Error("Blocked");
        },
      }) && undefined,
  );
  await context.setOffline(true);
  await account(page);
  await page.getByText("Sign out").click();
  for (const tab of [page, peer]) {
    await expect(tab.getByLabel("Draft", { exact: true })).toHaveCount(0);
    await expect(tab.getByRole("alert")).toContainText("Clear site data");
  }
});
test("after logout in a second tab the old guest form works on first submit", async ({
  page,
  context,
}) => {
  await page.goto(b);
  await signIn(page, "peer");
  await expect(page.locator(".desk")).toBeVisible();
  const other = await context.newPage();
  await other.goto(b);
  await account(other);
  await other.getByText("Sign out").click();
  await expect(page.getByLabel("Username")).toBeVisible();
  await other.reload();
  await expect(other.getByLabel("Username")).toBeVisible();
  await signIn(page, "peer");
  for (const tab of [page, other])
    await expect(tab.locator(".desk")).toBeVisible();
});

test("two trusted loopback ports keep device logins and drafts independent", async ({
  page,
  context,
}) => {
  const second = new URL(b);
  second.hostname = new URL(a).hostname;
  const other = await context.newPage();
  await page.goto(a);
  await signIn(page, "member");
  const draft = page.getByLabel("Draft", { exact: true });
  await draft.fill("Only on the first service");
  await other.goto(second.origin);
  await signIn(other, "peer");
  await expect(other.locator(".desk")).toBeVisible();
  const labels = await Promise.all(
    [page, other].map((tab) =>
      tab.locator("html").getAttribute("data-yiwo-local"),
    ),
  );
  expect(new Set(labels).size).toBe(2);
  for (const label of labels) {
    expect(label).toMatch(/^[A-Za-z0-9_-]{22}$/);
    const cookies = (await context.cookies()).filter(
      (c) =>
        c.path === "/local/" + label + "/api/v1" && c.name === "yiwo_session",
    );
    expect(cookies.length).toBe(1);
  }
  expect(
    await other.evaluate(
      async (label) =>
        (
          await fetch("/local/" + label + "/api/v1/projects", {
            credentials: "omit",
          })
        ).status,
      labels[0],
    ),
  ).toBe(404);
  await expect(other.getByLabel("Draft", { exact: true })).toHaveValue("");
  const returning = await context.newPage();
  await returning.goto(a);
  await expect(returning.locator(".desk")).toBeVisible();
  await expect(draft).toHaveValue("Only on the first service");
  await account(other);
  await other.getByText("Sign out").click();
  await expect(other.getByLabel("Username")).toBeVisible();
  await returning.reload();
  await expect(returning.locator(".desk")).toBeVisible();
  await expect(draft).toHaveValue("Only on the first service");
});
