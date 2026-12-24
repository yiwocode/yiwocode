import { test, expect, type Page } from "@playwright/test";
import { access, choose } from "./desk";

async function studio(page: Page) {
  await page.getByRole("link", { name: /Studio/ }).click();
  await page.getByRole("button", { name: "Offline fixtures" }).click();
  await page.getByText("Manage profiles", { exact: true }).click();
}

test("project administrator can create, probe and edit two profiles without persisting a turn override", async ({
  page,
  browser,
}) => {
  test.setTimeout(30000);
  await access(page, "admin");
  await studio(page);
  const alias = page.getByLabel("Profile suffix");
  const display = page.getByLabel("Display name");
  const model = page.getByLabel("Default model");
  const environment = page.getByLabel("Environment preset");
  const save = page.getByRole("button", { name: "Save profile" });
  await alias.fill("one");
  await display.fill("Morning");
  await save.click();
  await expect(page.getByText("Profile saved", { exact: true })).toBeVisible();
  await expect(
    page.getByText("Manage profiles", { exact: true }),
  ).toBeFocused();
  await alias.fill("two");
  await display.fill("Night");
  await model.selectOption("compact");
  await environment.selectOption("alternate");
  await save.click();
  await expect(page.getByText("Profile saved", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Probe profiles" }).click();
  const diagnostics = page.getByRole("list", { name: "Offline diagnostics" });
  await expect(diagnostics).toContainText("mock-one");
  await expect(diagnostics).toContainText("mock-two");
  await expect(diagnostics).toContainText("Configure a model");
  await expect(diagnostics).toContainText("fixture-user");
  await page.getByLabel("Edit profile").selectOption("mock-one");
  await expect(display).toHaveValue("Morning");
  await model.selectOption("compact");
  await expect(page.getByText(/Start a new session/)).toBeVisible();
  await model.selectOption("deterministic");
  await display.fill("Morning shift");
  await save.click();
  await expect(
    page.getByRole("option", { name: /Morning shift.*deterministic/ }),
  ).toHaveCount(1);
  const choice = page.getByLabel("Profile and model");
  await choice.selectOption("mock-one");
  await choice.selectOption("mock-two");
  await page
    .getByRole("combobox", { name: "Workspace", exact: true })
    .selectOption({ index: 1 });
  await page.getByText("Create private session").click();
  await page.getByText("This turn only", { exact: true }).click();
  await page.getByLabel("Turn model").selectOption("deterministic");
  await page.getByLabel("Turn reasoning").selectOption("high");
  await expect(page.getByText(/New receiver required/)).toBeVisible();
  await page.getByLabel("Message", { exact: true }).fill("fixture");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByTestId("messages")).toContainText("Alt deep reply.");
  await expect(page.getByLabel("Turn model")).toHaveValue("");
  await expect(page.getByLabel("Turn reasoning")).toHaveValue("");
  await page.getByLabel("Message", { exact: true }).fill("again");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByTestId("messages")).toContainText("Alt OK.");
  await page.getByText("Back to projects").click();
  await page.getByRole("link", { name: /Studio/ }).waitFor();
  await page.reload();
  await studio(page);
  await page.getByLabel("Edit profile").selectOption("mock-two");
  await expect(model).toHaveValue("compact");
  await expect(environment).toHaveValue("alternate");
  await page.getByLabel("Edit profile").selectOption("mock-one");
  await expect(model).toHaveValue("deterministic");
  await expect(display).toHaveValue("Morning shift");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 800 });
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await page.getByRole("button", { name: "中文" }).click();
  await expect(page.getByLabel("显示名称")).toBeVisible();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  const other = await browser.newPage();
  try {
    await access(other, "member");
    await choose(other);
    await expect(
      other.getByText("Manage profiles", { exact: true }),
    ).toHaveCount(0);
    await expect(other.getByText("fixture-user")).toHaveCount(0);
    const status = await other.evaluate(async () => {
      const api = `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/`;
      const who = await (await fetch(api + "auth/browser")).json();
      const projects = await (await fetch(api + "projects")).json();
      const result = await fetch(
        api + "projects/" + projects.items[0].id + "/profiles/mock-one",
        {
          method: "PUT",
          headers: {
            "Content-Type": "application/json",
            "X-CSRF-Token": who.csrfToken,
            "X-Yiwo-Device": who.deviceId,
            "Idempotency-Key": "denied-web",
            "If-Match": '"2"',
          },
          body: JSON.stringify({
            name: "Blocked",
            executable: "mock",
            model: "compact",
            environment: "standard",
          }),
        },
      );
      return result.status;
    });
    expect(status).toBe(403);
  } finally {
    await other.close();
  }
});

test("a lost save response requires refresh and never repeats a write", async ({
  page,
}) => {
  await access(page, "admin");
  await studio(page);
  let puts = 0;
  await page.route("**/profiles/mock-lost", async (route) => {
    puts++;
    const response = await route.fetch();
    expect(response.status()).toBe(200);
    await route.abort();
  });
  await page.getByLabel("Profile suffix").fill("lost");
  await page.getByLabel("Display name").fill("Reconcile");
  await page.getByRole("button", { name: "Save profile" }).press("Enter");
  await expect(page.getByRole("alert")).toBeVisible();
  await page.getByText("Refresh projects").click();
  await studio(page);
  await page.getByLabel("Edit profile").selectOption("mock-lost");
  await expect(page.getByLabel("Display name")).toHaveValue("Reconcile");
  expect(puts).toBe(1);
});

test("a failed parameter preview blocks submission until reset", async ({
  page,
}) => {
  await access(page, "admin");
  await choose(page);
  await page.getByText("Create private session").click();
  await page.getByText("This turn only", { exact: true }).press("Enter");
  await page.route("**/sessions/*/parameters", (route) => route.abort());
  let submissions = 0;
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) submissions++;
  });
  await page.getByLabel("Message", { exact: true }).fill("draft");
  await page.getByLabel("Turn reasoning").selectOption("high");
  await expect(page.getByRole("alert")).toContainText("Preview failed");
  const send = page.getByRole("button", { name: "Send", exact: true });
  await expect(send).toBeDisabled();
  await page.getByText("Reset this turn").click();
  await expect(send).toBeEnabled();
  expect(submissions).toBe(0);
});
