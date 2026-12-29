import { test, expect, type Page } from "@playwright/test";
import { createHash } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { access } from "./desk";
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
async function open(page: Page, title: string) {
  await access(
    page,
    "member",
    title === "unknown"
      ? process.env.YIWO_LOST_SWITCH!
      : process.env.YIWO_SWITCH!,
  );
  await page
    .locator(".thread .entry")
    .filter({ hasText: title })
    .first()
    .click();
  const sid = await page.locator("[data-pane]").getAttribute("data-pane");
  expect(sid).toMatch(/^[0-9a-f]{32}$/);
  return sid!;
}
async function choose(page: Page, target = "mock-other") {
  const change = button(page, "Switch provider");
  if (!(await change.isVisible()))
    await page.getByLabel("Run details and context").click();
  await change.click();
  await page
    .getByRole("dialog")
    .locator(".option")
    .filter({ hasText: target })
    .click();
  await expect(button(page, "Summary")).toHaveAttribute("aria-pressed", "true");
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
test("preview, edit and deliver only reviewed context on return to the original provider", async ({
  page,
}) => {
  const sid = await open(page, "transfer");
  const draft = page.locator(".box textarea");
  await draft.fill("Original");
  await button(page, "Send message").click();
  await expect(page.locator(".replyText")).toContainText("Mock reply.");
  await draft.fill("unsent-private");
  const expected: string[] = [];
  for (const mode of ["Summary", "Empty", "Full"]) {
    await choose(page, mode === "Empty" ? "mock" : "mock-other");
    if (mode === "Summary") {
      await page.getByPlaceholder("Optional handoff summary").fill("Reviewed");
      await button(page, "Preview").click();
      await button(page, "Edit preview").click();
      await expect(
        page.getByPlaceholder("Optional handoff summary"),
      ).toHaveValue("Reviewed");
      await page.getByPlaceholder("Optional handoff summary").fill("Edited");
    } else if (mode === "Empty") await button(page, "Empty").click();
    else {
      await button(page, "Selected messages").click();
      await page.getByRole("checkbox", { name: /Mock reply/ }).check();
    }
    await button(page, "Preview").click();
    const text = await page.getByRole("dialog").locator("pre").innerText();
    const preview = JSON.parse(text);
    expect(preview.mode).toBe(mode);
    if (mode === "Summary") expect(preview.summary).toBe("Edited");
    if (mode === "Full")
      expect(preview.messages.map((r: { text: string }) => r.text)).toEqual([
        "Mock reply.",
      ]);
    expect(text).not.toContain("unsent-private");
    expect(captures(sid)).toEqual(expected);
    expected.push(
      createHash("sha256").update(JSON.stringify(preview)).digest("hex"),
    );
    await button(page, "Confirm handoff").click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect.poll(() => captures(sid)).toEqual(expected);
    await expect(page.locator("[data-pane]")).toHaveAttribute("data-pane", sid);
    await expect(draft).toHaveValue("unsent-private");
  }
});
test("expiry and cancellation deliver nothing", async ({ page }) => {
  const sid = await open(page, "expiry");
  await choose(page);
  const summary = page.getByPlaceholder("Optional handoff summary");
  await summary.fill("Keep my selection");
  const dialog = page.getByRole("dialog");
  for (const [status, hint] of [
    [413, "Shorten"],
    [422, "Remove unsupported"],
    [403, "permissions"],
  ] as const) {
    await page.route("**/handoffs", (r) => r.fulfill({ status }), { times: 1 });
    await button(page, "Preview").click();
    await expect(dialog.getByRole("alert")).toContainText(
      "Could not create the preview",
    );
    await expect(dialog.getByRole("alert")).toContainText(hint);
    await expect(summary).toHaveValue("Keep my selection");
  }
  await button(page, "Preview").click();
  await expect(button(page, "Confirm handoff")).toBeEnabled();
  await page.route("**/handoffs/*/verify", (r) => r.fulfill({ status: 409 }), {
    times: 1,
  });
  await button(page, "Confirm handoff").click();
  await expect(dialog.getByRole("alert")).toContainText(
    "Could not recheck the preview",
  );
  await expect(dialog.getByRole("alert")).toContainText("create a new preview");
  expect(captures(sid)).toEqual([]);
  await button(page, "Edit preview").click();
  await expect(summary).toHaveValue("Keep my selection");
  await button(page, "Preview").click();
  await button(page, "Cancel").click();
  await choose(page);
  await button(page, "Preview").click();
  await expect(button(page, "Confirm handoff")).toBeEnabled();
  function expire() {
    const db = new DatabaseSync(process.env.YIWO_SWITCH_DB!);
    try {
      db.prepare(
        "UPDATE handoff_holds SET created_at=created_at-120,expires_at=expires_at-120 WHERE session_id=?",
      ).run(sid);
    } finally {
      db.close();
    }
  }
  expire();
  await button(page, "Confirm handoff").click();
  await expect(page.getByRole("dialog")).toContainText("expired");
  await expect(button(page, "Confirm handoff")).toHaveCount(0);
  expect(captures(sid)).toEqual([]);

  await summary.fill("Preserve through confirmation");
  let commands = 0,
    previews = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/handoffs") && r.method() === "POST") previews++;
  });
  await page.route("**/commands", async (route) => {
    commands++;
    // Expire the actual hold between verification and command handling.
    expire();
    await route.continue();
  });
  await button(page, "Preview").click();
  const verified = page.waitForResponse("**/handoffs/*/verify");
  const rejected = page.waitForResponse("**/commands");
  await button(page, "Confirm handoff").click();
  expect((await verified).status()).toBe(200);
  const reply = await rejected;
  expect(reply.status()).toBe(410);
  expect(await reply.json()).toMatchObject({
    code: "PREVIEW_EXPIRED",
    requestId: reply.request().postDataJSON().id,
  });
  await expect(dialog).toContainText("expired");
  await expect(summary).toHaveValue("Preserve through confirmation");
  expect([commands, previews]).toEqual([1, 1]);
  await button(page, "Preview").click();
  await expect(dialog.locator("pre")).toContainText(
    "Preserve through confirmation",
  );
  await button(page, "Cancel").click();
  expect([commands, previews]).toEqual([1, 2]);
  expect(captures(sid)).toEqual([]);

  // An expiry attributed to another request cannot unlock resubmission.
  await choose(page);
  await button(page, "Preview").click();
  await page.route("**/commands", async (route) => {
    commands++;
    await route.fulfill({
      status: 410,
      json: {
        version: 1,
        kind: "error",
        code: "PREVIEW_EXPIRED",
        message: "Expired",
        requestId: "another-command",
        retryable: false,
      },
    });
  });
  const lookup = page.waitForRequest("**/commands/*");
  await button(page, "Confirm handoff").click();
  await lookup;
  await expect(dialog.getByRole("alert")).toContainText(
    "Handoff not confirmed",
  );
  await expect(button(page, "Confirm handoff")).toBeDisabled();
  await expect(summary).toHaveCount(0);
  expect([commands, previews]).toEqual([2, 3]);
  expect(captures(sid)).toEqual([]);
});
test("lost browser response uses the original receipt once", async ({
  page,
}) => {
  const sid = await open(page, "receipt");
  await choose(page);
  await button(page, "Empty").click();
  await button(page, "Preview").click();
  let sends = 0,
    reads = 0,
    key = "";
  await page.route("**/commands", async (route) => {
    sends++;
    key = route.request().postDataJSON().id;
    await route.fetch({
      headers: {
        ...route.request().headers(),
        "Sec-Fetch-Site": "same-origin",
      },
    });
    await route.abort();
  });
  await page.route("**/commands/*", async (route) => {
    expect(
      route
        .request()
        .url()
        .endsWith("/" + key),
    ).toBe(true);
    reads++;
    await route.continue();
  });
  await button(page, "Confirm handoff").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect.poll(() => reads).toBe(1);
  expect(sends).toBe(1);
  expect(captures(sid)).toHaveLength(1);
});
test("unknown delivery survives reload and closes without retry", async ({
  page,
}) => {
  const sid = await open(page, "unknown");
  const commands: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/commands") && r.method() === "POST")
      commands.push(r.postDataJSON().type);
  });
  await choose(page);
  await button(page, "Empty").click();
  await button(page, "Preview").click();
  await button(page, "Confirm handoff").click();
  await expect.poll(() => commands.length).toBe(1);
  await page.reload();
  await button(page, "Review uncertain transfer").click();
  await button(page, "Close without retry").click();
  await expect(button(page, "Review uncertain transfer")).toHaveCount(0);
  const db = new DatabaseSync(process.env.YIWO_LOST_SWITCH_DB!, {
    readOnly: true,
  });
  try {
    expect(
      db
        .prepare(
          "SELECT c.decision,c.risk_confirmed FROM handoff_attempts a LEFT JOIN handoff_closures c USING(attempt_id) WHERE a.session_id=?",
        )
        .all(sid),
    ).toEqual([{ decision: "closeWithoutRetry", risk_confirmed: 1 }]);
  } finally {
    db.close();
  }
  expect(commands).toEqual(["handoff.confirm", "dispatch.resolve"]);
});
