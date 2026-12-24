import { test, expect, type Page } from "@playwright/test";
import { createHash } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { access, choose } from "./desk";

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const review = (page: Page) =>
  page.getByRole("region", { name: "Transfer review" });
async function begin(page: Page) {
  await access(page, "member", process.env.YIWO_SWITCH);
  await choose(page);
  await button(page, "Create private session").click();
  await page.getByText("Connected", { exact: true }).waitFor();
  return await page.getByTestId("session-id").innerText();
}
async function open(page: Page, target = "mock-other") {
  await button(page, "Switch provider").click();
  await page.getByLabel("Target profile").selectOption(target);
  await expect(page.getByLabel("Transfer mode")).toHaveValue("Summary");
}
function captures(sid: string) {
  const db = new DatabaseSync(process.env.YIWO_SWITCH_DB!, { readOnly: true });
  try {
    return db
      .prepare(
        "SELECT lower(hex(o.received_hash)) AS hash FROM handoff_attempts a LEFT JOIN handoff_outcomes o USING(attempt_id) WHERE a.session_id=? ORDER BY a.rowid",
      )
      .all(sid)
      .map((row) => row.hash);
  } finally {
    db.close();
  }
}
test("review edits and compare all three exact transfers on a stable session", async ({
  page,
}) => {
  test.setTimeout(35000);
  const sid = await begin(page);
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("Original <em>private</em>");
  await button(page, "Send").click();
  await expect(page.getByTestId("messages")).toContainText("Mock reply.");
  await draft.fill("unsent-private");
  await open(page);
  await page.getByLabel("Project references").fill("same.txt");
  await expect(button(page, "Preview transfer")).toBeEnabled();
  await button(page, "Preview transfer").press("Enter");
  await expect(review(page)).toContainText("Original <em>private</em>");
  await expect(review(page)).not.toContainText("unsent-private");
  await expect(review(page)).toContainText("same.txt");
  await expect(button(page, "Send")).toBeDisabled();
  await expect(button(page, "Edit preview")).toBeEnabled();
  await button(page, "Edit preview").press("Enter");
  await expect(button(page, "Confirm switch")).toHaveCount(0);
  await page.getByLabel("Summary text").fill("secret");
  await button(page, "Preview transfer").click();
  await expect(page.getByText(/Unsupported content/)).toBeVisible();
  await expect(page.getByLabel("Summary text")).toHaveValue("secret");
  await expect(page.getByLabel("Project references")).toHaveValue("same.txt");
  expect(captures(sid)).toEqual([]);
  await page.getByLabel("Summary text").fill("Edited <script>visible</script>");
  await page.getByLabel("First message").fill("First 新");
  const expected: string[] = [];
  for (const mode of ["Summary", "Empty", "Full"]) {
    if (mode !== "Summary") {
      await open(page, mode === "Empty" ? "mock" : "mock-other");
      await page.getByLabel("Transfer mode").selectOption(mode);
    }
    if (mode === "Full")
      await page.getByRole("checkbox", { name: /Mock reply/ }).check();
    await button(page, "Preview transfer").click();
    const raw = await review(page).getByTestId("transfer").innerText();
    const transfer = JSON.parse(raw);
    expect(transfer.mode).toBe(mode);
    if (mode === "Summary") {
      expect(transfer.summary).toBe("Edited <script>visible</script>");
      expect(transfer.references[0].path).toBe("same.txt");
      expect(transfer.firstMessage).toBe("First 新");
    } else if (mode === "Empty") {
      expect(transfer).toEqual({ mode: "Empty" });
      await expect(review(page)).toContainText("Unsynced turns");
    } else {
      expect(transfer.messages.map((m: { text: string }) => m.text)).toEqual([
        "Mock reply.",
      ]);
    }
    await expect(review(page)).toContainText("Cost unknown");
    await expect(review(page)).toContainText("working directory");
    expect(captures(sid)).toEqual(expected);
    expected.push(
      createHash("sha256").update(JSON.stringify(transfer)).digest("hex"),
    );
    await expect(button(page, "Confirm switch")).toBeEnabled();
    await button(page, "Confirm switch").press("Enter");
    await expect(
      page.getByRole("heading", {
        name: "Session · " + (mode === "Empty" ? "mock" : "mock-other"),
        exact: true,
      }),
    ).toBeVisible();
    await expect(button(page, "Switch provider")).toBeEnabled();
    expect(captures(sid)).toEqual(expected);
    await expect(page.getByTestId("session-id")).toHaveText(sid);
    await expect(draft).toHaveValue("unsent-private");
    await expect(page.getByTestId("messages")).toContainText(
      "Original <em>private</em>",
    );
  }
});

test("cancel or expire a preview without a delivery", async ({ page }) => {
  const sid = await begin(page);
  await open(page);
  await button(page, "Preview transfer").click();
  await expect(button(page, "Cancel preview")).toBeEnabled();
  await button(page, "Cancel preview").press("Enter");
  await expect(button(page, "Switch provider")).toBeFocused();
  await open(page);
  await button(page, "Preview transfer").click();
  await expect(review(page)).toBeVisible();
  await page.route("**/handoffs/*/verify", async (route) => {
    const db = new DatabaseSync(process.env.YIWO_SWITCH_DB!);
    try {
      db.prepare(
        "UPDATE handoff_holds SET created_at=created_at-120,expires_at=expires_at-120 WHERE session_id=?",
      ).run(sid);
    } finally {
      db.close();
    }
    await route.continue();
  });
  await button(page, "Confirm switch").click();
  await expect(page.getByText(/Preview expired/)).toBeVisible();
  await expect(button(page, "Confirm switch")).toHaveCount(0);
  expect(captures(sid)).toEqual([]);
});

test("discard a mismatched transfer and reject an oversized summary", async ({
  page,
}) => {
  const sid = await begin(page);
  await open(page);
  await page.getByLabel("Summary text").fill("x".repeat(4096));
  await button(page, "Preview transfer").click();
  await expect(page.getByText(/Exceeds capacity/)).toBeVisible();
  await expect(page.getByLabel("Summary text")).toHaveValue("x".repeat(4096));
  expect(captures(sid)).toEqual([]);
  await page.getByLabel("Summary text").fill("permitted");
  await page.route("**/handoffs", async (route) => {
    const response = await route.fetch();
    const data = await response.json();
    data.transfer = { mode: "Empty" };
    await route.fulfill({ response, json: data });
  });
  await button(page, "Preview transfer").click();
  await expect(page.getByText(/Could not verify/)).toBeVisible();
  await expect(button(page, "Confirm switch")).toHaveCount(0);
  expect(captures(sid)).toEqual([]);
});

for (const receipt of ["recovered", "missing", "mismatched"]) {
  test("dropped confirmation with receipt " + receipt, async ({ page }) => {
    const sid = await begin(page);
    let sent = 0,
      reads = 0,
      key = "";
    await page.route("**/commands/*", async (route) => {
      reads++;
      expect(route.request().method()).toBe("GET");
      expect(
        route
          .request()
          .url()
          .endsWith("/" + key),
      ).toBe(true);
      if (receipt === "missing") return route.fulfill({ status: 404 });
      if (receipt === "mismatched") {
        const response = await route.fetch({
          headers: {
            ...route.request().headers(),
            "Sec-Fetch-Site": "same-origin",
          },
        });
        expect(response.status()).toBe(200);
        const body = await response.json();
        body.ack.requestId = "different";
        return route.fulfill({ response, json: body });
      }
      return route.continue();
    });
    await open(page);
    await page.getByLabel("Transfer mode").selectOption("Empty");
    await button(page, "Preview transfer").click();
    await expect(review(page)).toBeVisible();
    await page.route("**/commands", async (route) => {
      sent++;
      key = route.request().postDataJSON().id;
      await route.fetch();
      await route.abort();
    });
    await button(page, "Confirm switch").click();
    await expect(
      page.getByRole("heading", { name: "Session · mock-other", exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText(
        receipt === "recovered" ? /Transfer received/ : /Delivery unknown/,
      ),
    ).toBeVisible();
    expect(reads).toBe(1);
    await expect(page.locator(".handoff-result code")).toHaveText(key);
    await button(page, "Reconnect").click();
    await page.getByText("Connected", { exact: true }).waitFor();
    expect(sent).toBe(1);
    expect(captures(sid)).toHaveLength(1);
  });
}

test("Chinese dark compact transfer restores keyboard focus", async ({
  page,
}) => {
  const sid = await begin(page);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 800 });
  await page.getByRole("button", { name: "Menu", exact: true }).press("Enter");
  await page.getByText("中文", { exact: true }).click();
  await expect(button(page, "切换提供方")).toBeEnabled();
  await button(page, "切换提供方").press("Enter");
  await page.getByLabel("目标配置").selectOption("mock-other");
  await page.getByLabel("首条消息").fill("文件 <b>检查</b>");
  await expect(button(page, "预览交接")).toBeEnabled();
  await button(page, "预览交接").press("Enter");
  const panel = page.getByRole("region", { name: "交接预览" });
  await expect(panel).toBeFocused();
  await expect(panel).toContainText("文件 <b>检查</b>");
  await expect(panel).toContainText("费用和令牌数未知");
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(
    360,
  );
  await expect(button(page, "取消预览")).toBeEnabled();
  await button(page, "取消预览").press("Enter");
  await expect(button(page, "切换提供方")).toBeFocused();
  expect(captures(sid)).toEqual([]);
});

test("expiry at submission is definitive", async ({ page }) => {
  const sid = await begin(page);
  await open(page);
  await button(page, "Preview transfer").click();
  await page.route("**/commands", async (route) => {
    const db = new DatabaseSync(process.env.YIWO_SWITCH_DB!);
    try {
      db.prepare(
        "UPDATE handoff_holds SET created_at=created_at-120,expires_at=expires_at-120 WHERE session_id=?",
      ).run(sid);
    } finally {
      db.close();
    }
    await route.continue();
  });
  await button(page, "Confirm switch").click();
  await expect(page.getByText(/Preview expired/)).toBeVisible();
  await expect(page.getByText(/Delivery unknown/)).toHaveCount(0);
  expect(captures(sid)).toEqual([]);
});

test("remote archive releases an open editor", async ({ page, context }) => {
  const sid = await begin(page);
  await open(page);
  const other = await context.newPage();
  await other.goto(process.env.YIWO_SWITCH!);
  await other
    .getByRole("button", { name: new RegExp(sid.slice(0, 10)) })
    .click();
  await button(other, "Manage session").click();
  await button(other, "Archive").click();
  await expect(
    page.getByText("Archived session", { exact: true }),
  ).toBeVisible();
  await expect(button(page, "Manage session")).toBeEnabled();
  await button(page, "Manage session").click();
  await button(page, "Reopen").click();
  await expect(button(page, "Switch provider")).toBeEnabled();
  await expect(page.getByLabel("Target profile")).toHaveCount(0);
  expect(captures(sid)).toEqual([]);
});

test("a later provider change retires the other tab's receipt", async ({
  page,
  context,
}) => {
  const sid = await begin(page);
  const other = await context.newPage();
  await other.goto(process.env.YIWO_SWITCH + "/#session/" + sid);
  await expect(other.getByTestId("session-id")).toHaveText(sid);
  for (const [source, peer, target] of [
    [page, other, "mock-other"],
    [other, page, "mock"],
  ] as const) {
    await open(source, target);
    await source.getByLabel("Transfer mode").selectOption("Empty");
    await button(source, "Preview transfer").click();
    await button(source, "Confirm switch").click();
    for (const tab of [source, peer]) {
      await expect(
        tab.getByRole("heading", { name: "Session · " + target, exact: true }),
      ).toBeVisible();
    }
    await expect(source.locator(".handoff-result")).toContainText(
      "Transfer received",
    );
    await expect(peer.locator(".handoff-result")).toHaveCount(0);
  }
  expect(captures(sid)).toHaveLength(2);
});
