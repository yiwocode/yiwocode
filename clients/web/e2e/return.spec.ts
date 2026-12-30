import { returningAgents } from "./enrollment";
import { report } from "./capabilities";
import { expect, test } from "@playwright/test";
import { preview } from "vite";

for (const scenario of [
  "handoff",
  "removed",
  "refusal",
  "unknown",
  "revoked",
  "hidden",
  "reset",
  "workspace",
  "legacy",
]) {
  test("return to a readable native session: " + scenario, async ({ page }) => {
    const web = await preview({ preview: { host: "127.0.0.1", port: 0 } });
    const sid = "d".repeat(32);
    const user = {
      state: "authenticated",
      serverId: "a".repeat(32),
      deviceId: "b".repeat(32),
      csrfToken: "c".repeat(64),
      username: "lin",
    };
    const project = {
      workspaceId: "e".repeat(32),
      id: "f".repeat(32),
      name: "Garden",
    };
    const binding = {
      provider: "rpi",
      profileId: "rpi",
      profileRevision: scenario === "legacy" ? 1 : 4,
      bindingId: "current",
      host: "worker",
      root: "work/tree",
      model: "sample/reader",
      effort: "low",
    };
    const scope = { sessionId: sid, serverId: user.serverId, epoch: "current" };
    const session = {
      id: sid,
      workspaceId: project.workspaceId,
      title: "Existing session",
      ...binding,
      lastSeq: 0,
    };

    let writes = 0;
    let broken = scenario === "workspace" || scenario === "legacy";
    const revision = 1;
    const revoked = scenario === "revoked" || scenario === "hidden";
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    try {
      const address = web.httpServer.address();
      if (!address || typeof address === "string")
        throw new Error("Missing local preview");
      await page.route("**/api/v1/**", async (route) => {
        const req = route.request();
        const path = req.url().split("/api/v1/")[1]!.split("?")[0];
        const body = req.postDataJSON();
        const json = (data: object) => route.fulfill({ json: data });
        const list = (items: object[]) => json({ items, nextCursor: null });

        switch (path) {
          case "sessions/" + sid + "/commands":
            writes++;
            broken = true;
            return route.fulfill({
              status: 404,
              json: {
                kind: "error",
                version: 1,
                requestId: scenario === "unknown" ? "other" : body.id,
                code: "NOT_FOUND",
                retryable: false,
                message: "Not found",
              },
            });
          case "auth/browser":
            return json(user);
          case "projects":
            return list([project]);
          case "sessions":
            return list([session]);
          case "sessions/" + sid:
            return json(session);
          case "sessions/" + sid + "/capabilities":
            if (broken && scenario !== "legacy")
              return route.fulfill({ status: 404 });
            return json({
              ...report(binding, sid, revision),
              composer: {
                project: true,
                device: true,
                optionalReads: false,
                plan: false,
                catalogModels: false,
                handoffTargets: ["claude"],
              },
              ...(broken && {
                capabilityCatalog: { mode: "native", features: {} },
              }),
              status: broken ? "unsupported" : "ready",
            });
          case "sessions/" + sid + "/snapshot":
            if (writes && revoked)
              return route.fulfill({
                status: scenario === "hidden" ? 404 : 403,
              });
            return json({
              ...scope,
              binding,
              throughSeq: 0,
              draftReset: writes && scenario === "reset" ? 1 : 0,
              revision,
              activeTurn: null,
              recentItems: [],
              openItems: [],
            });
          case "sessions/" + sid + "/events":
            return json({ ...scope, throughSeq: 0, highSeq: 0, items: [] });
          default:
            return list([]);
        }
      });
      await page.setViewportSize({ width: 390, height: 844 });
      const first = page.waitForResponse((r) =>
        r.url().endsWith("/capabilities"),
      );
      if (scenario === "removed")
        await returningAgents(page, user, ["claude"], "rpi");
      else await returningAgents(page, user, ["rpi", "claude"]);
      await page.goto(`http://127.0.0.1:${address.port}/#session/${sid}`);
      await first;
      if (scenario === "removed") {
        await expect(page.getByText("Add RPi to continue")).toBeVisible();
        await expect(page.locator(".modelName")).toHaveCount(0);
        await draft.fill("preserve unsent text");
        await draft.press("Enter");
        await expect(page.locator(".send")).toBeDisabled();
        await expect(draft).toHaveValue("preserve unsent text");
        expect(writes).toBe(0);
        return;
      }
      if (scenario === "handoff") {
        await page.route("**/native?provider=claude", (route) =>
          route.fulfill({
            json: {
              provider: "claude",
              composer: {
                project: true,
                device: false,
                optionalReads: false,
                plan: false,
                catalogModels: false,
                handoffEffort: "default",
              },
              git: true,
              host: binding.host,
              root: binding.root,
              workspaceId: project.workspaceId,
              canManage: false,
              status: "ready",
              profiles: [],
              models: ["claude-sonnet-4-6"].map((id) => ({
                id,
                inputs: ["text"],
                efforts: ["default", "low"],
                defaultEffort: "default",
              })),
            },
          }),
        );
        await page.locator(".modelName").click();
        await page
          .locator(".optGrid button")
          .filter({ hasText: "Claude Code" })
          .click();
        await page
          .locator("#modelList .option")
          .filter({ hasText: "claude-sonnet-4-6" })
          .click();
        await expect(page.getByRole("dialog")).toContainText(
          "Destination effort · Default",
        );
        const preview = page.waitForRequest("**/sessions/*/handoffs");
        await button("Preview").click();
        expect((await preview).postDataJSON()).toMatchObject({
          targetModel: "claude-sonnet-4-6",
          targetEffort: "default",
          targetProfileId: "claude",
          mode: "Summary",
        });
        expect(writes).toBe(0);
        return;
      }
      await draft.fill("Continue here");
      if (!broken) {
        await button("Send message").click();
        await expect.poll(() => writes).toBe(1);
      }
      if (revoked) {
        await expect(draft).toHaveCount(0);
        await expect(
          page.getByText(/This session is no longer available/),
        ).toBeVisible();
      } else if (scenario === "reset") {
        await expect(page.getByText(/--project-root/)).toBeVisible();
        await expect(draft).toHaveValue("");
        await expect(button("Check receipt")).toHaveCount(0);
      } else if (scenario === "unknown") {
        await expect(button("Check receipt")).toBeVisible();
        await expect(draft).not.toHaveValue("Continue here");
      } else {
        const recheck = button("Check again");
        await expect(
          page.getByText(
            scenario === "legacy" ? /older sessions/i : /--project-root/,
          ),
        ).toBeVisible();
        await expect(draft).toHaveValue("Continue here");
        await expect(button("Send message")).toBeDisabled();
        if (scenario === "refusal")
          await expect(
            page.getByText(/Message not sent. Your draft was kept/),
          ).toBeVisible();
        const checked = page.waitForResponse(
          (r) => r.url().endsWith("/capabilities") && r.ok(),
        );
        broken = false;
        await recheck.press("Enter");
        await checked;
        await expect(draft).toBeFocused();
        await expect(button("Send message")).toBeEnabled();
        await expect(draft).toHaveValue("Continue here");
        await expect(
          page.getByText(/--project-root|older sessions/i),
        ).toHaveCount(0);
      }
      expect(writes).toBe(["workspace", "legacy"].includes(scenario) ? 0 : 1);
    } finally {
      await web.close();
    }
  });
}
