import { test, expect } from "@playwright/test";
import { access } from "./desk";

test("a permitted Web registration shares workspace identities with the CLI", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_REGISTRATION);
  const open = page.getByText("Register project", { exact: true });
  const paths: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/projects"))
      paths.push(r.postDataJSON().root);
  });
  const register = async (name: string, path: string) => {
    await open.press("Enter");
    await page.getByLabel("Project name", { exact: true }).fill(name);
    await page.getByLabel("Relative directory", { exact: true }).fill(path);
    await page
      .getByRole("button", { name: "Confirm registration" })
      .press("Enter");
  };
  await register("Denied", "../outside-private");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator("body")).not.toContainText("outside-private");
  await page.getByRole("button", { name: "Refresh projects" }).press("Enter");
  await register("Plain", "private-plain");
  await expect(
    page.getByRole("status").filter({ hasText: "Project registered" }),
  ).toBeFocused();
  const web = page.locator("button[aria-pressed]").filter({ hasText: "Plain" });
  const git = page
    .locator("button[aria-pressed]")
    .filter({ hasText: "Repository" });
  await expect(web).toContainText(/[0-9a-f]{32}/);
  await expect(page.locator("body")).not.toContainText("private-plain");
  if (process.env.YIWO_GIT_WORKSPACE)
    await expect(git).toContainText(process.env.YIWO_GIT_WORKSPACE);
  await expect(page.locator("body")).not.toContainText("private-repo");
  await expect(page.locator("body")).not.toContainText("Denied");
  await expect(web).toContainText(
    await page.getByTestId("registered-workspace").innerText(),
  );
  expect(paths).toEqual(["../outside-private", "private-plain"]);
});

test.describe("registration recovery", () => {
  test.use({
    locale: "zh-CN",
    colorScheme: "dark",
    viewport: { width: 320, height: 640 },
  });
  test("a lost registration reply requires manual refresh without another write", async ({
    page,
  }) => {
    await page.goto(process.env.YIWO_REGISTRATION!);
    await page.getByLabel("用户名").fill("admin");
    await page.getByLabel("密码", { exact: true }).fill("fixture-password");
    await page
      .getByRole("button", { name: "登录", exact: true })
      .press("Enter");
    let writes = 0;
    await page.route("**/api/v1/projects", async (route) => {
      if (route.request().method() !== "POST") return route.continue();
      writes++;
      const reply = await route.fetch({ maxRedirects: 0 });
      expect(reply.status()).toBe(201);
      await route.abort();
    });
    await page.getByText("登记项目", { exact: true }).press("Enter");
    await page.getByLabel("项目名称", { exact: true }).fill("Recovered");
    await page.getByLabel("相对目录", { exact: true }).fill("private-lost");
    await page.getByRole("button", { name: "确认登记" }).press("Enter");
    await expect(page.getByRole("alert")).toContainText("无法确认");
    await expect(page.locator("body")).not.toContainText("private-lost");
    const refresh = page.getByRole("button", { name: "刷新项目" });
    await page.keyboard.press("Tab");
    await expect(refresh).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.getByRole("button", { name: /Recovered/ })).toContainText(
      "默认工作区",
    );
    await expect(page.locator("body")).not.toContainText("private-lost");
    expect(writes).toBe(1);
  });
});
