import { test, expect, type Locator, type Page } from "@playwright/test";
import { access, choose } from "./desk";

test.use({ viewport: { width: 320, height: 640 } });

async function tabTo(page: Page, target: Locator, reverse = false) {
  for (let i = 0; i < 40; i++) {
    if (await target.evaluate((node) => node === document.activeElement))
      return;
    await page.keyboard.press(reverse ? "Shift+Tab" : "Tab");
  }
  await expect(target).toBeFocused();
}

test.describe("Chinese keyboard navigation", () => {
  test.use({ locale: "zh-CN", colorScheme: "dark" });
  test("system, light, dark, draft and dialog return focus", async ({
    page,
  }) => {
    await page.goto(process.env.YIWO_C!);
    const name = page.getByLabel("用户名");
    await expect(name).toBeVisible();
    await tabTo(page, name);
    await page.keyboard.insertText("草稿");
    await tabTo(page, page.getByRole("button", { name: "菜单" }), true);
    await page.keyboard.press("Enter");
    const language = page.getByRole("button", { name: "English" });
    await tabTo(page, language);
    await page.keyboard.press("Enter");
    await expect(page.getByLabel("Username")).toHaveValue("草稿");
    await page.keyboard.press("Tab");
    const theme = page.getByRole("combobox", { name: "Theme" });
    const root = page.locator("html");
    await expect(theme).toBeFocused();
    await expect(theme).toHaveValue("system");
    const dark = "rgb(39, 40, 42)";
    const light = "rgb(252, 250, 245)";
    await expect(root).toHaveCSS("background-color", dark);
    // On macOS ArrowDown opens a native menu. Use the focused select's
    // type-ahead and reset its search between choices by tabbing away.
    async function selectTheme(key: string, initial: string) {
      if (process.platform === "darwin") {
        await page.keyboard.press("Shift+Tab");
        await page.keyboard.press("Tab");
        await expect(theme).toBeFocused();
        await page.keyboard.press(initial);
      } else {
        await page.keyboard.press(key);
      }
    }
    await selectTheme("ArrowDown", "l");
    await expect(theme).toHaveValue("light");
    await expect(root).toHaveCSS("background-color", light);
    await selectTheme("ArrowDown", "d");
    await expect(theme).toHaveValue("dark");
    await page.emulateMedia({ colorScheme: "light" });
    await expect(root).toHaveCSS("background-color", dark);
    await selectTheme("Home", "s");
    await expect(theme).toHaveValue("system");
    await expect(root).toHaveCSS("background-color", light);
    await page.keyboard.press("Tab");
    const launch = page.getByRole("button", { name: "Switch service" });
    await tabTo(page, launch, true);
    await page.keyboard.press("Enter");
    await expect(
      page.getByLabel("Trusted HTTPS or loopback origin"),
    ).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(launch).toBeFocused();
    await expect(root.evaluate((node) => node.scrollWidth)).resolves.toBe(320);
  });
});

for (const zone of ["Asia/Singapore", "America/Los_Angeles"]) {
  test.describe(zone, () => {
    test.use({ timezoneId: zone, locale: "en-US" });
    test("composition, explicit send, local time and literal output", async ({
      page,
    }) => {
      await access(page, "member");
      await choose(page);
      await page.getByText("Create private session").click();
      const input = page.getByRole("textbox", { name: "Message", exact: true });
      await expect(input).toBeVisible();
      const writes: string[] = [];
      page.on("request", (r) => {
        if (r.url().endsWith("/commands")) writes.push(r.postDataJSON().type);
      });
      await tabTo(page, input);
      const raw = "中文 <b>RATE_LIMITED</b>";
      await input.dispatchEvent("compositionstart");
      await page.keyboard.insertText(raw);
      await input.dispatchEvent("keydown", { key: "Enter", isComposing: true });
      await input.dispatchEvent("compositionend", { data: raw });
      await expect(input).toHaveValue(raw);
      const send = page.getByRole("button", { name: "Send", exact: true });
      await expect(send).toBeEnabled();
      await tabTo(page, send);
      expect(writes).toEqual([]);
      await page.keyboard.press("Enter");
      await expect(
        page.getByText("Mock reply.", { exact: true }),
      ).toBeVisible();
      const time = page
        .locator("[data-seq]")
        .filter({ hasText: "turn.completed" })
        .locator("time");
      await expect(time).toBeVisible();
      const stamp = await time.getAttribute("datetime");
      expect(stamp).toMatch(/Z$/);
      const expected = (locale: string) =>
        new Intl.DateTimeFormat(locale, {
          dateStyle: "short",
          timeStyle: "medium",
          timeZone: zone,
        }).format(new Date(stamp!));
      await expect(time).toHaveText(expected("en-US"));
      await tabTo(page, page.getByRole("button", { name: "Menu" }), true);
      await page.keyboard.press("Enter");
      await tabTo(page, page.getByRole("button", { name: "中文" }));
      await page.keyboard.press("Enter");
      await expect(page.getByRole("combobox", { name: "主题" })).toBeVisible();
      await expect(time).toHaveText(expected("zh-CN"));
      const messages = page.getByTestId("messages");
      await expect(messages.locator("pre")).toHaveText([raw, "Mock reply."]);
      expect(writes).toEqual(["turn.start"]);
      expect(
        await page.locator("html").evaluate((node) => node.scrollWidth),
      ).toBe(320);
    });
  });
}

test("composing cannot submit credentials and errors use only recognized codes", async ({
  page,
}) => {
  let attempts = 0;
  await page.route("**/auth/login", (route) => {
    attempts++;
    return route.fulfill({
      status: 429,
      json: {
        version: 1,
        kind: "error",
        code: attempts === 1 ? "RATE_LIMITED" : "UNKNOWN",
        message: "REMOTE_DEBUG",
        retryable: false,
        requestId: "example",
      },
    });
  });
  await page.goto(process.env.YIWO_C!);
  const user = page.getByLabel("Username");
  const password = page.getByLabel("Password", { exact: true });
  await user.fill("示例");
  await password.fill("fixture-password");
  await user.focus();
  await user.dispatchEvent("compositionstart");
  await page.keyboard.press("Enter");
  await expect(user).toHaveValue("示例");
  expect(attempts).toBe(0);
  await user.dispatchEvent("compositionend");
  await page.keyboard.press("Enter");
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("Too many requests");
  await expect(user).toBeEnabled();
  await page.getByRole("button", { name: "Menu" }).press("Enter");
  await page.getByRole("button", { name: "中文" }).press("Enter");
  await expect(alert).toContainText("请求过于频繁");
  await expect(alert).not.toContainText("REMOTE_DEBUG");
  await page.getByLabel("用户名").fill("示例");
  await page.getByLabel("密码", { exact: true }).fill("fixture-password");
  await page.keyboard.press("Enter");
  await expect(alert).toContainText("请求失败");
  await expect(alert).not.toContainText(/REMOTE_DEBUG|UNKNOWN|频繁/);
  expect(attempts).toBe(2);
});

test("project references require a committed path", async ({ page }) => {
  await access(page, "member");
  await choose(page);
  await page.getByText("Create private session").click();
  await page
    .getByRole("button", { name: "Files and native commands" })
    .press("Enter");
  const path = page.getByLabel("Project path", { exact: true });
  await path.fill("路径.txt");
  await path.dispatchEvent("compositionstart");
  await page.keyboard.press("Enter");
  await expect(path).toHaveValue("路径.txt");
  await path.dispatchEvent("compositionend");
  await path.dispatchEvent("keydown", { key: "Enter", keyCode: 229 });
  await expect(path).toHaveValue("路径.txt");
  await page.keyboard.press("Enter");
  await expect(path).toHaveValue("");
  await expect(path).toBeFocused();
});

test("a typed command hint requires its own request ID", async ({ page }) => {
  await access(page, "member");
  await choose(page);
  await page.getByText("Create private session").click();
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  await input.fill("preserve");
  let count = 0;
  await page.route("**/sessions/*/commands", (route) => {
    count++;
    const id = route.request().postDataJSON().id;
    return route.fulfill({
      status: 409,
      json: {
        kind: "error",
        version: 1,
        requestId: count === 1 ? "unrelated" : id,
        code: "SESSION_BUSY",
        retryable: false,
        message: "REMOTE_DEBUG",
      },
    });
  });
  const send = page.getByRole("button", { name: "Send", exact: true });
  await expect(send).toBeEnabled();
  await send.press("Enter");
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("Conflict");
  await expect(alert).not.toContainText(/busy|REMOTE_DEBUG|unrelated/);
  await expect(input).toHaveValue("preserve");
  await expect(send).toBeEnabled();
  expect(count).toBe(1);
  await send.press("Enter");
  await expect(alert).toContainText("The session is busy");
  await page.getByRole("button", { name: "Menu" }).press("Enter");
  await page.getByRole("button", { name: "中文" }).press("Enter");
  await expect(alert).toContainText("会话正忙");
  await expect(alert).not.toContainText("REMOTE_DEBUG");
  expect(count).toBe(2);
});
