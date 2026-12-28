import { test, expect } from "@playwright/test";
import { access, choose } from "./desk";
test("empty registration guides members", async ({ page }) => {
  await access(page, "peer", process.env.YIWO_A!);
  await page.getByRole("button", { name: "Find shared projects" }).click();
  await expect(page.getByText(/Ask the owner for access/)).toBeVisible();
  await page.getByRole("button", { name: "Cancel search" }).click();
  await page.getByRole("button", { name: "Add existing project" }).click();
  await expect(page.getByRole("alert")).toContainText("Only administrators");
  await expect(page.getByLabel("Relative directory")).toHaveCount(0);
});
test("create private, reload and reopen while another member cannot enumerate", async ({
  page,
  browser,
}) => {
  await access(page, "member");
  await choose(page);
  await expect(page.locator("body")).not.toContainText("rpi-test");
  await page.getByText("Create private session").click();
  const current = page.getByTestId("session-id");
  await expect(current).toHaveText(/^[a-f0-9]{32}$/);
  const sid = await current.innerText();
  await page.reload();
  await expect(current).toHaveText(sid);
  await expect(page.getByText("No messages yet")).toBeVisible();
  await page.getByText("Back to projects").click();
  await page
    .getByRole("button", { name: new RegExp(sid.slice(0, 10)) })
    .click();
  await expect(current).toHaveText(sid);
  const other = await browser.newPage();
  try {
    await access(other, "peer");
    await expect(other.getByRole("link", { name: /Studio/ })).toBeVisible();
    await expect(other.getByText("No sessions")).toBeVisible();
    expect(
      await other.evaluate(
        async (id) =>
          (
            await fetch(
              `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/sessions/` +
                id +
                "/snapshot",
            )
          ).status,
        sid,
      ),
    ).toBe(404);
    await expect(other.locator("body")).not.toContainText(sid);
    await page.route("**/sessions/*/snapshot", (route) =>
      route.fulfill({ status: 403 }),
    );
    await page.reload();
    await expect(page.getByRole("alert")).toBeVisible();
    await expect(current).toHaveCount(0);
    expect(await page.evaluate(() => sessionStorage.length)).toBe(0);
  } finally {
    await other.close();
  }
});
test("blocked profile and uncertain creation", async ({ page }) => {
  await access(page, "admin");
  await choose(page);
  await expect(page.getByRole("option", { name: /rpi-test/ })).toBeDisabled();
  await expect(page.getByText(/configureModelOnHost/)).toBeVisible();
  let writes = 0;
  await page.route("**/api/v1/sessions", async (route) => {
    if (route.request().method() === "POST") {
      expect(route.request().postDataJSON()).toMatchObject({
        profileId: "mock",
        model: "deterministic",
        profileRevision: 1,
      });
      writes++;
      return route.abort();
    }
    return route.continue();
  });
  await page.getByText("Create private session").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await page.getByText("Refresh projects").click();
  await expect(page.getByRole("link", { name: /Studio/ })).toBeVisible();
  expect(writes).toBe(1);
});
test("view-only workspace keeps the authorized list", async ({ page }) => {
  await access(page, "peer");
  let probes = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/profiles")) probes++;
  });
  await page.getByRole("link", { name: /Library/ }).click();
  await expect(page.getByText("Read-only project")).toBeVisible();
  await page.getByRole("button", { name: "Back to projects" }).click();
  await expect(page.getByRole("link", { name: /Studio/ })).toBeVisible();
  expect(probes).toBe(0);
});
test("device mismatch during creation clears local work before reauthentication", async ({
  page,
}) => {
  await access(page, "member");
  await choose(page);
  await page.getByLabel("Draft", { exact: true }).fill("private");
  await page.getByLabel("Local selection").fill("private");
  let writes = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/sessions") && r.method() === "POST") writes++;
  });
  await page.route(
    "**/api/v1/auth/browser",
    (route) =>
      route.fulfill({
        json: {
          state: "authenticated",
          username: "member",
          serverId: "f".repeat(32),
          deviceId: "b".repeat(32),
          csrfToken: "c".repeat(64),
        },
      }),
    { times: 1 },
  );
  await page.getByText("Create private session").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByLabel("Draft", { exact: true })).toHaveCount(0);
  await expect(page.getByLabel("Local selection")).toHaveCount(0);
  await expect(page.getByText("Sign out")).toHaveCount(0);
  expect(writes).toBe(0);
});
test("expired session hides previous work on refresh", async ({ page }) => {
  await access(page, "peer");
  await page.getByLabel("Draft", { exact: true }).fill("private");
  await page.route("**/api/v1/projects", (route) =>
    route.fulfill({ status: 401 }),
  );
  await page.getByText("Refresh projects").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByLabel("Draft", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Sign out")).toHaveCount(0);
});
