import { account } from "./desk";
import { test, expect, type Page } from "@playwright/test";
import { access, choose } from "./desk";

const button = (p: Page, name: string) =>
  p.getByRole("button", { name, exact: true });
const message = (p: Page) =>
  p.getByRole("textbox", { name: "Message", exact: true });
const png =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

async function begin(page: Page) {
  await access(page, "member");
  await choose(page);
  await page.getByText("Create private session").click();
  await message(page).fill("draft-private");
  await expect(button(page, "Send")).toBeEnabled();
}
async function paste(page: Page) {
  await message(page).evaluate((field, encoded) => {
    const transfer = new DataTransfer();
    transfer.items.add(
      new File(
        [Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0))],
        "pasted.png",
        { type: "image/png" },
      ),
    );
    field.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: transfer,
        bubbles: true,
        cancelable: true,
      }),
    );
  }, png);
}

test("drop two, paste a PNG, add a reference, verify exact selection and read a native result", async ({
  page,
}) => {
  await begin(page);
  const uploads: string[] = [];
  const sends: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/attachments"))
      uploads.push(req.postDataJSON().name);
    if (req.url().endsWith("/commands")) sends.push(req.url());
  });
  await message(page).evaluate((field) => {
    const data = new DataTransfer();
    for (const name of ["same.txt", "extra.txt"])
      data.items.add(new File(["local"], name, { type: "text/plain" }));
    field.dispatchEvent(
      new DragEvent("drop", {
        dataTransfer: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await paste(page);
  await expect(page.getByText("pasted.png", { exact: true })).toBeVisible({
    timeout: 3000,
  });
  await page.getByLabel("Project path", { exact: true }).fill("same.txt");
  await button(page, "Add reference").press("Enter");
  await expect(button(page, "Send")).toBeDisabled();
  await button(page, "Review files").press("Enter");
  const review = page.getByRole("region", { name: "File review" });
  await expect(review).toContainText("deterministic");
  await expect(review).toContainText("low");
  await expect(review.getByRole("listitem")).toHaveCount(4);
  await expect(review.getByRole("listitem").first()).toContainText(
    "Local file",
  );
  await expect(review.getByRole("listitem").last()).toContainText(
    "Project file",
  );
  await expect(review.getByRole("listitem").last()).toContainText("7 B");
  expect(uploads).toEqual([]);
  await button(page, "Upload and verify").press("Enter");
  await expect(
    page.getByText("Verified 4 files", { exact: false }),
  ).toBeVisible();
  expect(uploads).toEqual(["same.txt", "extra.txt", "pasted.png"]);
  await button(page, "Load native catalog").press("Enter");
  await button(page, "Run /status").press("Enter");
  await expect(
    page.getByRole("region", { name: "Native result" }),
  ).toContainText("/status · deterministic · low");
  await expect(message(page)).toHaveValue("draft-private");
  expect(sends).toEqual([]);
  await button(page, "Clear files").press("Enter");
  await expect(button(page, "Send")).toBeEnabled();
});

test("incompatible targets receive nothing and late or mismatched results stay hidden", async ({
  page,
}) => {
  await begin(page);
  const sent: string[] = [];
  page.on("request", (req) => {
    if (/\/(attachments|commands)$/.test(req.url())) sent.push(req.url());
  });
  await page.getByText("This turn only", { exact: true }).press("Enter");
  await page.getByLabel("Turn model").selectOption("compact");
  await paste(page);
  await button(page, "Review files").click({ timeout: 3000 });
  await expect(page.getByRole("alert")).toContainText("does not support");
  await account(page);
  await button(page, "中文").press("Enter");
  await expect(page.getByRole("alert")).toHaveText("目标不支持所选内容。");
  await expect(
    page.getByRole("region", { name: "文件核对" }).getByRole("listitem"),
  ).toHaveCount(1);
  await button(page, "English").press("Enter");
  await expect(page.getByRole("alert")).toContainText("does not support");
  await expect(message(page)).toHaveValue("draft-private");
  expect(sent).toEqual([]);
  await button(page, "Load native catalog").click();
  await page.route("**/sessions/*/native", async (route) => {
    const response = await route.fetch();
    await route.fulfill({
      response,
      json: { ...(await response.json()), requestId: "wrong" },
    });
  });
  await button(page, "Run /status").click();
  await expect(page.getByRole("alert")).toContainText("Could not verify");
  await expect(page.getByRole("region", { name: "Native result" })).toHaveCount(
    0,
  );
});

test("switch before upload discards private selection, draft and device", async ({
  page,
}) => {
  await begin(page);
  const target = process.env.YIWO_B!;
  const payloads: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/attachments") || req.url().startsWith(target)) {
      payloads.push(
        JSON.stringify([
          req.url(),
          req.postData(),
          req.headers()["x-yiwo-device"],
        ]),
      );
    }
  });
  await button(page, "Files and native commands").press("Enter", {
    timeout: 3000,
  });
  await page.getByLabel("Choose local files").setInputFiles({
    name: "private-name.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("private-content"),
  });
  await button(page, "Review files").click({ timeout: 3000 });
  await expect(button(page, "Upload and verify")).toBeVisible();
  await account(page);
  await button(page, "Switch service").click();
  await page.getByLabel("Trusted HTTPS or loopback origin").fill(target);
  await page.getByText("Review address").click();
  await page.getByText("Confirm switch").click();
  await page.waitForURL(target + "/");
  await expect(page.getByLabel("Username")).toBeVisible();
  expect(payloads.join(" ")).not.toMatch(/attachments|private|[a-f0-9]{32}/);
  await expect(page.locator("body")).not.toContainText("private");
});

test("lost upload reply stops the batch and preserves a stable key for explicit recheck", async ({
  page,
}) => {
  await begin(page);
  await button(page, "Files and native commands").click();
  await page.getByLabel("Choose local files").setInputFiles(
    ["a.txt", "b.txt"].map((name) => ({
      name,
      mimeType: "text/plain",
      buffer: Buffer.from("example"),
    })),
  );
  const keys: string[] = [];
  await page.route("**/sessions/*/attachments", async (route) => {
    keys.push(route.request().headers()["idempotency-key"]!);
    if (keys.length === 1) {
      const saved = await route.fetch();
      expect(saved.status()).toBe(201);
      await route.abort();
    } else await route.continue();
  });
  await button(page, "Review files").click();
  await button(page, "Upload and verify").click();
  await expect(page.getByRole("alert")).toContainText(
    "Some uploads may be stored",
  );
  await account(page);
  await button(page, "中文").press("Enter");
  await expect(page.getByRole("alert")).toContainText("部分上传可能已保存");
  await button(page, "English").press("Enter");
  await expect(message(page)).toHaveValue("draft-private");
  await expect(button(page, "Upload and verify")).toHaveCount(0);
  expect(keys).toHaveLength(1);
  await button(page, "Review files").click();
  await button(page, "Upload and verify").click();
  await expect(page.getByText(/Verified 2 files/)).toBeVisible();
  expect(keys).toHaveLength(3);
  expect(keys[0]).toBeTruthy();
  expect(keys[0]).toBe(keys[1]);
  expect(keys[1]).not.toBe(keys[2]);
});

test("keyboard review on a narrow Chinese dark page invalidates on target change", async ({
  page,
}) => {
  await begin(page);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 800 });
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await page.getByText("中文", { exact: true }).click();
  await button(page, "文件与原生命令").press("Enter");
  await page.getByLabel("项目路径").fill("same.txt");
  await page.getByLabel("项目路径").press("Enter");
  await expect(page.getByLabel("项目路径")).toBeFocused();
  await button(page, "预览文件").press("Enter");
  await expect(button(page, "核对引用")).toBeVisible();
  await button(page, "核对引用").press("Enter");
  await expect(page.getByText(/已核对 1 项/)).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(
    360,
  );
  await page.getByText("仅本轮生效", { exact: true }).press("Enter");
  await page.getByLabel("本轮推理强度").selectOption("high");
  await expect(page.getByText(/已核对 1 项/)).toHaveCount(0);
  await button(page, "清空文件").press("Enter");
  await expect(button(page, "文件与原生命令")).toBeFocused();
});

test("plain text drops retain browser editing behavior", async ({ page }) => {
  await begin(page);
  await button(page, "Files and native commands").click();
  for (const field of [message(page), page.getByLabel("Project path")]) {
    const accepted = await field.evaluate((element) => {
      const dataTransfer = new DataTransfer();
      dataTransfer.setData("text/plain", "text");
      return ["dragover", "drop"].map((type) =>
        element.dispatchEvent(
          new DragEvent(type, {
            dataTransfer,
            bubbles: true,
            cancelable: true,
          }),
        ),
      );
    });
    expect(accepted).toEqual([true, true]);
  }
});
