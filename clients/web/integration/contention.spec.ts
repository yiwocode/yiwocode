import { test, expect } from "@playwright/test";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { promisify } from "node:util";
import { access } from "./desk";

async function keyboard(operation: string, revision: number) {
  await promisify(execFile)(
    process.env.YIWO_RACE_PYTHON!,
    ["-B", process.env.YIWO_RACE_DRIVER!, operation, String(revision)],
    { timeout: 20000 },
  );
}

test("keyboard and browser contend at the same revision and recover historical actors", async ({
  page,
  browser,
}) => {
  test.skip(process.platform === "win32", "Needs a Unix pseudo-terminal");
  test.setTimeout(60000);
  const sid = process.env.YIWO_RACE_SESSION!;
  const binding = process.env.YIWO_RACE_BINDING!;
  const path = "**/sessions/" + sid + "/commands";
  const button = (name: string) =>
    page.getByRole("button", { name, exact: true });
  const message = page.getByRole("textbox", { name: "Message", exact: true });
  const sent: string[] = [];
  page.on("request", (req) => {
    if (req.url().endsWith("/commands")) sent.push(req.postDataJSON().type);
  });
  async function race(operation: string, submit: string) {
    // Hold the real Web command at its original revision until the TUI
    // confirms a write at exactly that revision. Never rewrite the request.
    await page.route(
      path,
      async (route) => {
        const body = route.request().postDataJSON();
        expect(body.type).toBe(operation);
        await keyboard(operation, body.expectedRevision);
        await route.continue();
      },
      { times: 1 },
    );
    const response = page.waitForResponse(path);
    await button(submit).click();
    expect((await response).status()).toBe(409);
    await expect(page.getByRole("alert")).toContainText("Conflict");
    await page.reload();
    await expect(page.getByTestId("session-id")).toHaveText(sid);
  }
  function actorId(user: string) {
    const actor = createHash("sha256")
      .update(sid + user)
      .digest("hex")
      .slice(0, 32);
    return actor + "/cli";
  }
  function author(user: string) {
    return actorId(user) + " · mock@1 · mock · " + binding;
  }
  await access(page, "admin", "http://127.0.0.1:" + process.env.YIWO_RACE_PORT);
  await page.getByRole("button", { name: /Contended/ }).click();
  await message.fill("browser message");
  await race("turn.start", "Send");
  await expect(page.getByTestId("messages")).toContainText(author("first"));
  await expect(
    page.getByText("keyboard message", { exact: true }),
  ).toBeVisible();
  await expect(button("Allow once")).toBeEnabled();
  await message.fill("queued");
  await button("Add to queue").click();
  await button("Edit item").click();
  await page.getByLabel(/Replacement text/).fill("browser update");
  await race("queue.update", "Save replacement");
  await expect(page.locator(".decision ol li")).toContainText(author("first"));
  await button("Cancel item").click();
  await expect(page.getByText(/queue.cancelled/)).toBeVisible();
  await race("approval.respond", "Allow once");
  await expect(page.getByText(/turn.interrupted/)).toBeVisible();
  await expect(button("Allow once")).toHaveCount(0);
  expect(sent).toEqual([
    "turn.start",
    "queue.add",
    "queue.update",
    "queue.cancel",
    "approval.respond",
  ]);
  for (const kind of ["turn.accepted", "queue.updated", "approval.resolved"]) {
    const row = page.locator("[data-seq]").filter({ hasText: kind });
    await expect(row).toHaveCount(1);
    await expect(row).toContainText(
      author(kind === "approval.resolved" ? "member" : "first"),
    );
  }
  await keyboard("inspect", 0);
  const shared = await browser.newPage();
  try {
    await access(
      shared,
      "member",
      "http://127.0.0.1:" + process.env.YIWO_RACE_PORT,
    );
    await shared.getByRole("button", { name: /Contended/ }).click();
    const decision = shared
      .locator("[data-seq]")
      .filter({ hasText: "approval.resolved" });
    await expect(decision).toContainText(actorId("member"));
    await expect(decision).not.toContainText(binding);
    const status = await page.evaluate(async (id) => {
      const who = await (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/auth/browser`,
        )
      ).json();
      return (
        await fetch(
          `/local/${document.documentElement.dataset.yiwoLocal}/api/v1/sessions/` +
            id +
            "/members/member",
          {
            method: "PUT",
            headers: {
              "X-CSRF-Token": who.csrfToken,
              "X-Yiwo-Device": who.deviceId,
              "Content-Type": "application/json",
              "Idempotency-Key": "downgrade",
              "If-Match": '"2"',
            },
            body: JSON.stringify({ scope: "control", approve: false }),
          },
        )
      ).status;
    }, sid);
    expect(status).toBe(200);
    await expect(decision).toHaveCount(0);
    await expect(shared.getByText(/turn.interrupted/)).toBeVisible();
    await shared.reload();
    await expect(shared.getByText(/turn.interrupted/)).toBeVisible();
    await expect(decision).toHaveCount(0);
  } finally {
    await shared.close();
  }
});
