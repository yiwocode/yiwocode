import { report } from "./capabilities";
import { expect, test, type Page } from "@playwright/test";
import { preview } from "vite";

test("running delivery, edits, decisions and input stay bound to their original targets", async ({
  page,
}) => {
  await runRoom(page, "delivery");
});

test("turn transitions leave keyboard focus in the active dialog or composer without sending", async ({
  page,
}) => {
  await runRoom(page, "focus");
});

test("Pi delegation keeps the draft until an explicit send", async ({
  page,
}) => {
  await runRoom(page, "subagent");
});

test("expired delivery keeps the chosen recipient on explicit new turn", async ({
  page,
}) => {
  await runRoom(page, "retarget");
});
async function runRoom(
  page: Page,
  scenario: "delivery" | "focus" | "subagent" | "retarget",
) {
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    const serverId = "a".repeat(32),
      sessionId = "b".repeat(32);
    const identity = {
      serverId,
      state: "authenticated",
      deviceId: "c".repeat(32),
      csrfToken: "d".repeat(64),
      username: "lin",
    };
    const project = {
      id: "e".repeat(32),
      workspaceId: "f".repeat(32),
      name: "Garden",
    };
    const binding = {
      provider: scenario === "subagent" ? "pi" : "codex",
      profileId: scenario === "subagent" ? "pi" : "codex",
      bindingId: "b",
      profileRevision: scenario === "subagent" ? 9 : 1,
      root: "projects/atlas",
      model: scenario === "subagent" ? "host/model" : "example",
      host: "worker",
      effort: "low",
    };
    const attribution = {
      actor: { actorId: "a", clientKind: "web" },
      execution:
        scenario === "retarget"
          ? { ...binding, turnModel: "active-model" }
          : binding,
    };
    const scope = { serverId, sessionId, epoch: "initial" };
    const events: object[] = [],
      commands: object[] = [];
    let revision = 1,
      turnId = "1".repeat(32),
      state = "waiting_approval",
      approvalId = "decision",
      inputId = "";
    let templateAvailable = true;
    let liveActions: string[] = [];
    let receipt: object | null = null,
      misses = 0,
      ambiguous = false;
    const queue: {
      entryId: string;
      bindingId: string;
      revision: number;
      text: string;
      state: string;
      attribution: typeof attribution;
    }[] = [];
    let offline = false;
    let omitDisplay = false;
    function event(type: string, payload: object = {}) {
      events.push({
        version: 1,
        kind: "event",
        sessionId,
        seq: events.length + 1,
        timestamp: "2026-12-18T09:00:03Z",
        type,
        turnId,
        attribution,
        requestId: "r",
        payload: { revision, ...payload },
      });
    }
    const item = {
      id: "1".repeat(32),
      sessionId,
      seq: 1,
      revision,
      kind: "approval",
      recordedAt: 1700000000,
      read: false,
    };
    if (scenario !== "delivery" && scenario !== "retarget") {
      state = "";
      approvalId = "";
    } else
      event("approval.requested", { approvalId, options: ["allow", "deny"] });
    const changes: string[] = [];
    await page.route("**/api/v1/**", async (route) => {
      const request = route.request(),
        url = new URL(request.url()),
        path = url.pathname.split("/api/v1/")[1]!;
      const reply = (json: object) => route.fulfill({ json });
      const list = (items: object[]) => reply({ items, nextCursor: null });
      if (path === "auth/browser") return reply(identity);
      if (path === "projects") return list([project]);
      if (path === "sessions")
        return list([
          {
            ...binding,
            id: sessionId,
            lastSeq: events.length,
            workspaceId: project.workspaceId,
            title: "Repair boundary tests",
            activity: state || undefined,
          },
        ]);
      if (path === "notifications") return list([item]);
      if (scenario === "subagent" && path.endsWith("/read-grants")) {
        if (request.method() === "PUT") {
          const body = request.postDataJSON();
          expect(body).toMatchObject({
            version: changes.length,
            expectedRevision: revision,
            bindingId: binding.bindingId,
            policy: 2,
            project: 3,
            acl: 4,
          });
          changes.push(body.mode);
          if (changes.length === 1) return route.abort();
        }
        return reply({
          sessionId,
          bindingId: binding.bindingId,
          version: changes.length,
          revision,
          policy: 2,
          project: 3,
          acl: 4,
          pending: null,
          enabled: true,
          file: null,
          workspace: changes.at(-1) === "workspace",
        });
      }
      if (path.endsWith("/capabilities")) {
        const current = report(binding, sessionId, revision, state || "idle");
        if (scenario === "subagent" && current.state === "idle") {
          const catalog = current.capabilityCatalog;
          return reply({
            ...current,
            version: "next-preview",
            turnCycle: [binding.model, "host/second"].map((id) => ({
              id,
              efforts: ["low", "high"],
            })),
            sessionTree: {
              total: 4,
              current: 4,
              stats: {
                messages: 3,
                users: 1,
                assistants: 2,
                calls: 0,
                results: 0,
                tokens: 10,
              },
              nodes: [
                { kind: "user", parent: 0 },
                { kind: "assistant", parent: 1, canSummarize: true },
                { kind: "assistant", parent: 2 },
                { kind: "navigation", parent: 3 },
              ],
            },
            promptResources: templateAvailable
              ? [{ name: "atlas", kind: "template", revision: "1".repeat(64) }]
              : undefined,
            capabilityCatalog: {
              ...catalog,
              features: {
                ...catalog.features,
                "input.projectFile": catalog.features["turn.start"],
                "session.tree": catalog.features["turn.start"],
                "session.export": catalog.features["turn.start"],
                "session.export.html": catalog.features["turn.start"],
                "session.export.jsonl": catalog.features["turn.start"],
                "session.stats": catalog.features["turn.start"],
                "session.tree.navigate": catalog.features["turn.start"],
                "session.name.set": catalog.features["turn.start"],
                "model.set": catalog.features["turn.start"],
                "model.cycle": catalog.features["turn.start"],
                "thinking.level.cycle": catalog.features["turn.start"],
                ...(templateAvailable
                  ? { "prompt.template": catalog.features["turn.start"] }
                  : {}),
              },
            },
          });
        }
        return reply(current);
      }
      if (scenario === "retarget" && path.endsWith("/native"))
        return reply({
          ...binding,
          workspaceId: project.workspaceId,
          git: true,
          canManage: false,
          status: "ready",
          version: "1",
          profiles: [],
          models: [binding.model, "next-model", "active-model"].map((id) => ({
            id,
            efforts: ["low", "high"],
            defaultEffort: "low",
            inputs: ["text"],
          })),
        });
      if (scenario === "subagent" && path.endsWith("/native"))
        return reply({
          ...binding,
          workspaceId: project.workspaceId,
          git: true,
          canManage: false,
          status: "ready",
          version: "next-preview",
          profiles: [],
          models: [
            {
              id: "host/second",
              efforts: ["low", "high"],
              defaultEffort: "low",
              inputs: ["text"],
              serviceRevision: 9,
            },
            {
              id: binding.model,
              efforts: ["low", "high"],
              defaultEffort: "low",
              inputs: ["text"],
              serviceRevision: 9,
            },
          ],
        });
      if (path.endsWith("/snapshot"))
        return reply({
          ...scope,
          revision,
          throughSeq: events.length,
          display:
            !omitDisplay && turnId === "1".repeat(32)
              ? {
                  version: 1,
                  kind: "display",
                  type: "display.updated",
                  sessionId,
                  bindingId: binding.bindingId,
                  serial: revision,
                  throughSeq: events.length,
                  items: [],
                  thinking: {
                    turnId,
                    revision: 2,
                    status: "ended",
                    text: "Example",
                    limited: false,
                  },
                }
              : undefined,
          binding,
          recentItems: [],
          openItems: [],
          activeTurn: state
            ? { turnId, state, attribution, platformQueue: true, liveActions }
            : null,
          queue,
          approvals: approvalId
            ? [
                {
                  turnId,
                  approvalId,
                  canRespond: true,
                  options: ["allow", "deny"],
                  detail: "Run tests\n" + "make test\n".repeat(40),
                },
              ]
            : [],
          inputs: inputId
            ? [
                {
                  turnId,
                  inputId,
                  prompt: "Which branch?\nWhich tests?",
                  questionCount: 2,
                },
              ]
            : [],
        });
      if (path.endsWith("/events")) {
        if (offline) return route.abort();
        const after = Number(url.searchParams.get("afterSeq")),
          items = events.slice(
            after,
            after + Number(url.searchParams.get("limit")),
          );
        return reply({
          ...scope,
          throughSeq: after + items.length,
          highSeq: events.length,
          items,
        });
      }
      if (path.includes("/commands/")) {
        if (!receipt) misses++;
        return receipt ? reply(receipt) : route.fulfill({ status: 404 });
      }
      if (path.endsWith("/commands")) {
        const body = request.postDataJSON();
        commands.push(body);
        if (body.payload.inputId === "delayed") {
          event("input.resolved", { inputId, revision: ++revision });
          state = "running";
          inputId = "";
          return route.fulfill({
            status: 409,
            json: {
              kind: "error",
              version: 1,
              requestId: body.id,
              code: "CONFLICT",
              retryable: false,
              message: "Stale request",
            },
          });
        }
        if (body.expectedRevision !== revision)
          return route.fulfill({ status: 409 });
        revision++;
        const { type, payload } = body,
          entryId = payload.entryId ?? "entry-" + revision;
        if (type === "queue.add") {
          queue.push({
            entryId,
            bindingId: binding.bindingId,
            revision,
            text: payload.content[0].text,
            state: "queued",
            attribution,
          });
          event("queue.added", { entryId });
        } else if (type === "queue.update") {
          Object.assign(
            queue.find((e) => e.entryId === entryId)!,
            { text: payload.content[0].text, revision },
          );
          event("queue.updated", { entryId });
        } else if (type === "queue.cancel") {
          queue.splice(
            queue.findIndex((e) => e.entryId === entryId),
            1,
          );
          event("queue.cancelled", { entryId });
        } else if (type === "input.respond") {
          event("input.resolved", { inputId });
          inputId = "";
          state = "running";
        }
        const ack = {
          version: 1,
          kind: "ack",
          requestId: body.id,
          status: "accepted",
          revision,
          ...(type.startsWith("queue.") ? { entryId } : { turnId }),
        };
        if (ambiguous) return route.abort();
        return reply(ack);
      }
      return list([]);
    });
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    async function choose(name: string) {
      await button("Choose delivery").click({ timeout: 2000 });
      await button(name).click();
      await button("Use this method").click();
      await expect(draft).toBeFocused();
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`http://127.0.0.1:${address.port}/#session/${sessionId}`);
    if (scenario === "retarget") {
      await expect(button("Later")).toBeVisible();
      await draft.fill("retain");
      await draft.press("Control+Shift+m");
      const field = page.getByRole("searchbox");
      await field.fill("next-model");
      await button("Low").focus();
      await page.keyboard.press("Tab");
      await expect(button("High")).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(button("Turn settings")).toContainText("high");
      const card = page.locator(".codex-decision");
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(card).toContainText("active-model");
      await expect(card).not.toContainText("next-model");
      await page.reload();
      await expect(card).toContainText("active-model");
      await page.setViewportSize({ width: 1440, height: 900 });
      await choose("Platform queue");
      event("approval.resolved", { approvalId, revision: ++revision });
      approvalId = "";
      event("turn.completed", { revision: ++revision });
      state = "";
      await expect(button("Send as new turn")).toBeEnabled();
      await draft.press("Enter");
      expect(commands).toHaveLength(0);
      await button("Send as new turn").click();
      await expect
        .poll(() => commands.at(-1))
        .toMatchObject({
          type: "turn.start",
          payload: {
            overrides: { modelForTurn: "next-model", reasoning: "high" },
          },
        });
      expect(commands).toHaveLength(1);
      return;
    }
    if (scenario === "subagent") {
      await expect(button("Choose context")).toBeVisible();
      await draft.fill("Retain this draft");
      const permissions = page.locator('[data-action="read-permissions"]');
      const access = page.getByRole("dialog", { name: "Session permissions" });
      await permissions.click();
      await expect(access).toContainText("host/model");
      await button("No approval for workspace reads…").click();
      await page.keyboard.press("Escape");
      await expect(access).toBeHidden();
      expect(changes).toEqual([]);
      await permissions.click();
      await button("No approval for workspace reads…").click();
      await button("Confirm no approval for reads").click();
      await expect(access).toContainText("Change unconfirmed");
      await access.getByRole("button", { name: "Refresh" }).click();
      await expect(access).toContainText("No approval for future");
      await button("Revoke and ask when needed").click();
      await expect(access).toContainText("Ask when needed");
      await access.getByRole("button", { name: "Close" }).click();
      expect(changes).toEqual(["workspace", "ask"]);
      await expect(draft).toHaveValue("Retain this draft");
      await draft.fill(" 中文 🧭");
      await draft.press("Home");
      await draft.press("@");
      const picker = page.getByRole("dialog", { name: "Choose context" });
      await expect(picker).toContainText("Pi · host/model", { timeout: 2500 });
      await expect(picker).not.toContainText("Claude Code");
      await picker.evaluate((element) => {
        const dataTransfer = new DataTransfer();
        dataTransfer.items.add(
          new File(["private"], "device.txt", { type: "text/plain" }),
        );
        element
          .querySelector(".context-picker")!
          .dispatchEvent(
            new DragEvent("drop", { dataTransfer, bubbles: true }),
          );
      });
      await expect(picker).toContainText("device.txt");
      await page.keyboard.press("Escape");
      await expect(draft).toBeFocused();
      await page.keyboard.type("/sub");
      await expect(draft).toHaveValue("/sub 中文 🧭", { timeout: 2000 });
      expect(commands).toHaveLength(0);
      await draft.fill("/");
      const choices = page.locator(".slash-list");
      await expect(choices).toContainText("/subagent");
      await draft.press("Escape");
      await expect(choices).toHaveCount(0);
      await expect(draft).toHaveValue("/");
      await draft.fill("/sub 中文  任务");
      await draft.press("Home");
      for (let i = 0; i < 4; i++) await draft.press("ArrowRight");
      await expect(choices).toContainText("/subagent");
      await draft.press("Tab");
      await expect(draft).toHaveValue("/subagent 中文  任务");
      expect(commands).toHaveLength(0);
      await draft.fill('蓝  "two words"');
      await button("Find actions").click();
      await page.getByRole("button", { name: /Host prompt template/ }).click();
      await expect(draft).toBeFocused();
      await draft.press("Tab");
      await expect(draft).toHaveValue('/template atlas 蓝  "two words"');
      await expect(button("Send")).toBeEnabled();
      expect(commands).toHaveLength(0);
      const checkTemplate = async (enabled: boolean) => {
        templateAvailable = enabled;
        await button("Find actions").click();
        await page
          .getByRole("textbox", { name: "Search", exact: true })
          .fill(enabled ? "retry" : "pi settings");
        await page
          .getByRole("button", { name: /^\/status/ })
          .click({ timeout: 2500 });
        const panel = page.getByRole("dialog", {
          name: "Session capabilities",
        });
        await panel.getByRole("button", { name: "Check again" }).click();
        await expect(
          panel.getByRole("button", { name: "Check again" }),
        ).toBeEnabled();
        await expect(
          page.getByText(
            /Send the expanded host instructions and your arguments to this model/,
          ),
        ).toHaveCount(enabled ? 1 : 0);
        await panel.getByRole("button", { name: "Close" }).click();
      };
      await checkTemplate(false);
      await button("Send").click();
      const unavailable = page.getByText(/Command unavailable here/);
      await expect(unavailable).toBeVisible();
      await checkTemplate(true);
      await expect(unavailable).toHaveCount(0);
      expect(commands).toHaveLength(0);
      for (const arg of ["1", "4", "2  summary"]) {
        await draft.fill("/tree " + arg);
        await expect(
          button(
            arg.endsWith(" summary") ? "Switch and summarize" : "Switch branch",
          ),
        ).toBeDisabled();
      }
      await draft.fill("/tree 3 summary");
      await expect(button("Switch and summarize")).toBeDisabled();
      await expect(page.getByText(/No content to summarize/)).toBeVisible();
      await draft.fill("/tree 3");
      await expect(button("Switch branch")).toBeEnabled();
      await draft.fill("/tree 2");
      await expect(button("Switch branch")).toBeEnabled();
      await draft.fill("/tree 2 summary");
      await expect(button("Switch and summarize")).toBeEnabled();
      await expect(
        page.getByText(/current model will summarize/),
      ).toBeVisible();
      expect(commands).toHaveLength(0);
      await draft.fill("");
      await button("Find actions").click();
      await page
        .getByRole("button", { name: /Save branch text/ })
        .click({ timeout: 2000 });
      await expect(draft).toHaveValue("/export ");
      await expect(button("Download branch")).toBeDisabled();
      await draft.fill("/export html bogus");
      await expect(button("Download branch")).toBeDisabled();
      await draft.fill("/export jsonl");
      await expect(button("Download branch")).toBeEnabled();
      expect(commands).toHaveLength(0);
      await draft.fill("/rename -Atlas");
      await expect(button("Rename Pi history")).toBeDisabled();
      await expect(
        page.getByText(/Start with a letter or digit/),
      ).toBeVisible();
      await draft.fill("/rename Atlas 蓝");
      await expect(button("Rename Pi history")).toBeEnabled();
      expect(commands).toHaveLength(0);
      await draft.fill("/model");
      await button("Choose model").click();
      await expect(
        page.getByRole("dialog", { name: "Turn settings" }),
      ).toBeVisible();
      await button("High").click();
      await button("Full").click();
      await page.keyboard.press("Escape");
      await expect(draft).toHaveValue("/model");
      await expect(draft).toBeFocused();
      await draft.fill("Unsent");
      await draft.press("Control+Shift+m");
      const modelDialog = page.getByRole("dialog", {
        name: "Model and effort",
      });
      await expect(
        modelDialog.getByRole("button", { name: "Full" }),
      ).toHaveAttribute("aria-pressed", "true");
      await expect(button("Low")).toHaveAttribute("aria-pressed", "true");
      await button("Compact").click();
      await button("High").click();
      await modelDialog.getByRole("searchbox").fill("second");
      await expect(button("High")).toHaveAttribute("aria-pressed", "true");
      await button("host/second").click();
      await expect(modelDialog).toBeHidden();
      await expect(draft).toBeFocused();
      await expect(draft).toHaveValue("Unsent");
      await expect(page.locator(".model-picker")).toContainText("host/second");
      await expect(button("Turn settings")).toContainText("high");
      await draft.press("Control+Shift+m");
      await modelDialog.getByRole("searchbox").fill("host/model");
      await page.keyboard.press("ArrowRight");
      await expect(button("High")).toBeFocused();
      await page.keyboard.press("ArrowUp");
      await expect(button("Low")).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(modelDialog).toBeHidden();
      await expect(page.locator(".model-picker")).toContainText("host/model");
      expect(commands).toHaveLength(0);
      await button("Turn settings").click();
      await button("High").click();
      await button("host/model").click();
      await draft.fill("Count these items");
      await button("Find actions").click();
      await page.getByRole("button", { name: /Delegate this draft/ }).click();
      await expect(draft).toHaveValue("/subagent Count these items");
      await expect(button("Send")).toBeDisabled();
      await expect(draft).toHaveValue("/subagent Count these items");
      await button("Use session default").click();
      await expect(draft).toBeFocused();
      await expect(draft).toHaveValue("/subagent Count these items");
      await expect(page.getByText(/additional model quota/)).toBeVisible();
      for (const task of ["", "\uFEFF\u0085 "]) {
        await draft.fill("/subagent " + task);
        await expect(button("Send")).toBeDisabled();
        await draft.press("Enter");
      }
      expect(commands).toHaveLength(0);
      await draft.fill("/subagent Count these items");
      await button("Send").click();
      await expect
        .poll(() => commands[0])
        .toMatchObject({
          type: "turn.start",
          payload: {
            overrides: { subagent: true },
            content: [{ type: "text", text: "/subagent Count these items" }],
          },
        });
      state = "running";
      liveActions = ["turn.steer", "turn.follow_up"];
      event("turn.accepted", { revision: ++revision });
      await draft.fill("later");
      await choose("Follow-up");
      await button("Send follow-up").click();
      await expect(button("Check receipt")).toBeVisible();
      await draft.fill("next message");
      await page.addInitScript(() => {
        for (const key of Object.keys(sessionStorage)) {
          const value = sessionStorage.getItem(key)!;
          if (!value.includes("later")) continue;
          const item = JSON.parse(value);
          if (item?.saved?.composition?.submitted?.value === "later") {
            item.saved.composition.unsent = ["earlier copy"];
            sessionStorage.setItem(key, JSON.stringify(item));
            return;
          }
        }
        throw new Error("Missing submitted draft");
      });
      await page.reload();
      await expect(draft).toHaveValue("next message");
      await choose("Platform queue");
      await expect(button("Add to queue")).toBeDisabled();
      await expect(
        page.getByText(/Wait for the agent to confirm the live input/),
      ).toBeVisible();
      await page.getByText("Unsent message", { exact: true }).click();
      await expect(button("Restore and keep current draft")).toBeDisabled();
      await choose("Steer");
      await expect(button("Steer current turn")).toBeEnabled();
      expect(commands).toHaveLength(2);
      return;
    }
    if (scenario === "focus") {
      const group = page.getByRole("group", { name: "Message composer" });
      await draft.fill("ordinary draft\n");
      await draft.press("Control+Home");
      await draft.press("Shift+ArrowRight");
      const expectSelection = async () =>
        expect(
          await draft.evaluate((input: HTMLTextAreaElement) => [
            input.selectionStart,
            input.selectionEnd,
          ]),
        ).toEqual([0, 1]);
      for (const name of [
        "Choose delivery",
        "Session queue",
        "Interrupt",
        "Confirm interrupt",
      ]) {
        turnId = "focus-" + name.replaceAll(" ", "-");
        state = "running";
        event("turn.accepted", { revision: ++revision });
        if (name === "Confirm interrupt") await button("Interrupt").click();
        await button(name).focus();
        await expect(button(name)).toBeFocused();
        state = "";
        event("turn.completed", { revision: ++revision });
        await expect(button("Send")).toBeEnabled();
        await expect(group).toBeFocused();
        await page.keyboard.press("Enter");
        await page.keyboard.press("Tab");
        await expect(draft).toBeFocused();
        await expect(draft).toHaveValue("ordinary draft\n");
        await expectSelection();
        expect(commands).toHaveLength(0);
      }
      for (const [trigger, name, heading] of [
        ["Session queue", "Interrupt", "Queue and current task"],
        ["Session queue", "Confirm interrupt", "Queue and current task"],
        ["Choose delivery", "Platform queue", "Choose delivery"],
        ["Choose delivery", "Use this method", "Choose delivery"],
      ] as const) {
        turnId = "modal-" + name.replaceAll(" ", "-");
        state = "running";
        event("turn.accepted", { revision: ++revision });
        const dark = name === "Interrupt" || name === "Use this method";
        await page.emulateMedia({ colorScheme: dark ? "dark" : "light" });
        await page.setViewportSize(
          dark ? { width: 390, height: 844 } : { width: 1440, height: 900 },
        );
        await button(trigger).press("Enter");
        const title = page.getByRole("heading", { name: heading, exact: true });
        if (name === "Confirm interrupt")
          await button("Interrupt").press("Enter");
        await button(name).focus();
        await expect(button(name)).toBeFocused();
        if (name === "Interrupt") {
          offline = true;
          await expect(button(name)).toBeDisabled();
          await expect(title).toBeFocused();
          offline = false;
          await expect(button(name)).toBeEnabled();
          await button(name).focus();
        }
        state = "";
        event("turn.completed", { revision: ++revision });
        await expect(title).toBeFocused();
        await expect(title).toBeInViewport();
        await expect(title).toHaveCSS("outline-style", "solid");
        await expect(title).toHaveCSS("outline-width", "3px");
        await page.keyboard.press("Enter");
        await expect(title).toBeFocused();
        await page.keyboard.press("Escape");
        await expect(draft).toBeFocused();
        await expect(draft).toHaveValue("ordinary draft\n");
        await expectSelection();
        expect(commands).toHaveLength(0);
      }
      const newTurn = button("Send");
      await newTurn.focus();
      offline = true;
      await expect(newTurn).toBeDisabled();
      await expect(group).toBeFocused();
      offline = false;
      await expect(newTurn).toBeEnabled();
      await newTurn.focus();
      turnId = "keep-focus";
      state = "running";
      event("turn.accepted", { revision: ++revision });
      await expect(group).toBeFocused();
      await page.keyboard.press("Enter");
      await button("Interrupt").focus();
      offline = true;
      await expect(button("Interrupt")).toBeDisabled();
      await expect(group).toBeFocused();
      await page.keyboard.press("Enter");
      offline = false;
      await expect(button("Interrupt")).toBeEnabled();
      await button("Interrupt").click();
      await button("Confirm interrupt").focus();
      offline = true;
      await expect(button("Confirm interrupt")).toBeDisabled();
      await expect(button("Cancel")).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(group).toBeFocused();
      offline = false;
      await expect(button("Interrupt")).toBeEnabled();
      await button("Choose delivery").focus();
      await draft.focus();
      state = "";
      event("turn.completed", { revision: ++revision });
      await expect(button("Send")).toBeEnabled();
      await expect(draft).toBeFocused();
      await expectSelection();
      expect(commands).toHaveLength(0);
      return;
    }
    await draft.fill("first request");
    await draft.press("ArrowLeft");
    await choose("Platform queue");
    expect(commands).toHaveLength(0);
    expect(
      await draft.evaluate((el: HTMLTextAreaElement) => el.selectionStart),
    ).toBe(12);
    await expect(button("Send")).toHaveCount(0);
    await draft.fill("甲".repeat(1366));
    await expect(button("Add to queue")).toBeDisabled();
    await draft.fill("/compact");
    await expect(button("Add to queue")).toBeDisabled();
    await draft.fill("first request");
    await page.locator(".composer input[type=file]").setInputFiles({
      name: "notes.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("A pending file"),
    });
    await expect(page.locator(".composer")).toContainText("notes.txt");
    await expect(button("Add to queue")).toBeDisabled();
    await page
      .getByRole("button", { name: /Remove Device.*notes.txt/ })
      .click();
    await button("Expand thinking").click();
    await expect(button("Collapse thinking")).toBeVisible();
    // A snapshot can briefly omit the display while the event cursor
    // catches up. Hide its contents, retain only the same-turn preference.
    omitDisplay = true;
    await expect(page.locator(".thinking")).toHaveCount(0);
    omitDisplay = false;
    await expect(button("Collapse thinking")).toBeVisible();
    await button("Add to queue").click();
    await expect(draft).toHaveValue("");
    await expect
      .poll(() => commands[0])
      .toMatchObject({
        type: "queue.add",
        expectedRevision: 1,
        payload: {
          bindingId: "b",
          content: [{ type: "text", text: "first request" }],
        },
      });
    await draft.fill("ordinary draft");
    await button("Session queue").click();
    await expect(page.getByRole("dialog")).toContainText("first request");
    await button("Edit item").click();
    const edit = page.getByRole("textbox", { name: /Replacement text/ });
    await expect(edit).toHaveValue("first request");
    await edit.fill("my unsaved edit");
    Object.assign(queue[0]!, {
      revision: ++revision,
      text: "updated elsewhere",
    });
    event("queue.updated", { entryId: queue[0]!.entryId });
    await expect(page.getByText(/This item changed/)).toBeVisible();
    await expect(button("Save replacement")).toBeDisabled();
    await expect(edit).toHaveValue("my unsaved edit");
    await button("Close editor").click();
    await button("Edit item").click();
    await expect(edit).toHaveValue("updated elsewhere");
    await edit.fill("new request");
    await button("Save replacement").click();
    await expect(page.getByRole("dialog")).toContainText("new request");
    await button("Cancel item").click();
    await expect(page.getByRole("dialog")).toContainText("Queue is empty");
    await button("Back to chat").click();
    await expect(button("Collapse thinking")).toBeVisible();
    await expect(draft).toHaveValue("ordinary draft");
    await button("Later").click();
    await button("Inbox").click();
    await expect(page.locator(".inbox")).toContainText("Repair boundary tests");
    await page.setViewportSize({ width: 390, height: 844 });
    await button("Open approval").click();
    await expect(page.locator(".codex-decision")).toBeFocused();
    await expect(page.locator(".codex-decision > strong")).toBeInViewport();
    await expect(page.locator(".codex-decision pre")).toBeInViewport();
    await page.setViewportSize({ width: 1440, height: 900 });
    expect(commands).toHaveLength(3);
    event("approval.resolved", { approvalId, revision: ++revision });
    approvalId = "";
    state = "waiting_input";
    inputId = "question";
    event("input.requested", {
      inputId,
      prompt: "Which branch?\nWhich tests?",
      revision: ++revision,
    });
    await expect(button("Allow once")).toHaveCount(0);
    await button("Inbox").click();
    await button("Open approval").click();
    await expect(page.getByText(/no longer pending/)).toBeVisible();
    await button("Close notifications").click();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ colorScheme: "dark" });
    await button("Answer question").click();
    const reply = page.getByRole("textbox", { name: "Your answer" });
    await expect(reply).toBeFocused();
    await reply.fill("first");
    await expect(button("Reply to question")).toBeDisabled();
    await reply.fill("first\nsecond");
    await page.setViewportSize({ width: 390, height: 460 });
    await expect(reply).toBeInViewport({ ratio: 1 });
    await expect(button("Reply to question")).toBeInViewport({ ratio: 1 });
    await page.setViewportSize({ width: 390, height: 844 });
    await button("Answer later").click();
    await expect(draft).toHaveValue("ordinary draft");
    await button("Answer question").click();
    await expect(reply).toHaveValue("first\nsecond");
    event("input.resolved", { inputId, revision: ++revision });
    inputId = "replacement";
    event("input.requested", {
      inputId,
      prompt: "Which branch?\nWhich tests?",
      revision: ++revision,
    });
    await expect(reply).toHaveCount(0);
    await button("Answer question").click();
    await expect(reply).toHaveValue("");
    await reply.fill("main\nunit");
    await button("Reply to question").click();
    await expect(reply).toHaveCount(0);
    await expect
      .poll(() => commands.at(-1))
      .toMatchObject({
        type: "input.respond",
        payload: { inputId: "replacement", value: "main\nunit" },
      });
    await expect(draft).toHaveValue("ordinary draft");
    await button("Choose delivery").click();
    await expect(button("Steer")).toBeDisabled();
    await expect(button("Follow-up")).toBeDisabled();
    await page.keyboard.press("Escape");
    liveActions = ["turn.steer", "turn.follow_up"];
    await button("Choose delivery").click();
    await button("Steer").click();
    await button("Use this method").click();
    const steer = button("Steer current turn");
    await expect(steer).toBeEnabled();
    const bounds = await steer.boundingBox();
    if (!bounds) throw new Error("Missing delivery button");
    await page.mouse.move(bounds.x + 2, bounds.y + 2);
    await page.mouse.down();
    event("turn.completed", { revision: ++revision });
    state = "";
    await expect(steer).toHaveCount(0);
    await page.mouse.up();
    await expect(button("Send as new turn")).toBeEnabled();
    await draft.dispatchEvent("keydown", { key: "Enter", isComposing: true });
    await draft.press("Enter");
    await expect(draft).toHaveValue("ordinary draft\n");
    expect(commands).toHaveLength(4);
    turnId = "next";
    state = "running";
    liveActions = [];
    event("turn.accepted", { revision: ++revision });
    await choose("Platform queue");
    ambiguous = true;
    await button("Add to queue").click();
    await expect(page.getByText(/awaiting confirmation/)).toBeVisible();
    // The restored room checks once on its own. Wait for that response
    // before counting the user's check or installing the next receipt.
    const missingReceipt = () =>
      page.waitForResponse(
        (response) =>
          response.url().includes("/commands/") && response.status() === 404,
      );
    // The old room can still return a 404 while navigation starts.
    // Only count the restored room's lookup after the new document commits.
    const restoredLookup = page
      .waitForEvent("framenavigated", (frame) => frame === page.mainFrame())
      .then(missingReceipt);
    await Promise.all([restoredLookup, page.reload()]);
    await expect(button("Check receipt")).toBeVisible();
    await expect(button("Interrupt")).toBeEnabled();
    await Promise.all([missingReceipt(), button("Check receipt").click()]);
    expect(commands).toHaveLength(5);
    const last = commands.at(-1)!;
    receipt = {
      operation: "queue.add",
      ack: {
        kind: "ack",
        version: 1,
        status: "accepted",
        revision,
        entryId: queue[0]!.entryId,
        requestId: "id" in last ? last.id : "",
      },
    };
    await button("Check receipt").click();
    await expect(button("Check receipt")).toHaveCount(0);
    await expect(draft).toHaveValue("");
    expect(commands).toHaveLength(5);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBe(390);
    state = "waiting_input";
    inputId = "delayed";
    event("input.requested", {
      inputId,
      prompt: "Which branch?\nWhich tests?",
      revision: ++revision,
    });
    await button("Answer question").click();
    await reply.fill("main\nspec");
    await button("Reply to question").click();
    await expect(page.getByText(/Already handled or expired/)).toBeVisible();
    await expect(button("Check status")).toHaveCount(0);
    await expect(button("Answer question")).toHaveCount(0);
    expect(commands).toHaveLength(6);
    await button("Dismiss").click();
    await button("Choose delivery").click();
    await button("Platform queue").click();
    state = "";
    event("turn.completed", { revision: ++revision });
    await expect(page.getByText(/Turn ended/)).toBeVisible();
    await expect(button("Use this method")).toBeDisabled();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Escape");
    expect(commands).toHaveLength(6);
    // A timed out command may never reach the server. A receipt lookup
    // before the expected revision changes cannot prove that.
    turnId = "held";
    state = "running";
    event("turn.accepted", { revision: ++revision });
    await draft.fill("recover this queue draft");
    await choose("Platform queue");
    let lookups = 0;
    await page.route("**/commands/*", (route) => {
      lookups++;
      return route.fulfill({
        status: 404,
        json: {
          kind: "error",
          version: 1,
          requestId: "trace:42",
          code: "NOT_FOUND",
          retryable: false,
          message: "Resource not found.",
        },
      });
    });
    await page.route("**/commands", (route) => route.abort("timedout"), {
      times: 1,
    });
    await button("Add to queue").click();
    await expect(button("Check receipt")).toBeVisible();
    for (let i = 0; i < 4; i++) {
      await page.evaluate(() => window.dispatchEvent(new Event("online")));
      await expect(button("Interrupt")).toBeEnabled();
    }
    await expect(draft).toHaveValue("");
    expect(lookups).toBe(1);
    state = "";
    event("turn.completed", { revision: ++revision });
    await expect(draft).toHaveValue("recover this queue draft");
    await expect(page.getByText(/Message not sent/)).toBeVisible();
    await expect(button("Check receipt")).toHaveCount(0);
    await draft.press("Enter");
    await expect(draft).toHaveValue("recover this queue draft\n");
    expect(lookups).toBe(2);
    expect(commands).toHaveLength(6);
    await button("Dismiss").click();

    // Do not apply a late cancellation to a changed item. Reconcile a
    // negative receipt without closing the queue or replacing the draft.
    await page.route("**/commands", (route) => route.abort(), { times: 1 });
    await button("Session queue").click();
    const dialog = page.getByRole("dialog");
    await button("Cancel item").click();
    await expect(dialog.getByText("Check status")).toBeVisible();
    Object.assign(queue[0]!, {
      revision: ++revision,
      text: "another device changed this",
    });
    event("queue.updated", { entryId: queue[0]!.entryId });
    await expect(dialog.getByText("Check status")).toHaveCount(0);
    await expect(dialog).toContainText("another device changed this");
    await dialog.getByText("Dismiss").click();
    await button("Back to chat").click();
    expect(lookups).toBe(4);
    expect(commands).toHaveLength(6);

    // A matching answer receipt can arrive after resolution. Check status
    // must actually read that receipt, never post another answer.
    turnId = "reply";
    state = "waiting_input";
    inputId = "question-late-ack";
    event("input.requested", {
      inputId,
      prompt: "Which branch?\nWhich tests?",
      revision: ++revision,
    });
    await page.unroute("**/commands/*");
    receipt = null;
    misses = 0;
    await button("Answer question").click();
    await reply.fill("main\nintegration");
    await button("Reply to question").click();
    await expect(button("Check status")).toBeVisible();
    await expect(button("Answer question")).toHaveCount(0);
    await expect.poll(() => misses).toBe(2);
    const answer = commands.at(-1)!;
    receipt = {
      operation: "input.respond",
      ack: {
        kind: "ack",
        version: 1,
        status: "accepted",
        revision,
        turnId,
        requestId: "id" in answer ? answer.id : "",
      },
    };
    await button("Check status").click();
    await expect(button("Check status")).toHaveCount(0);
    await expect(draft).toHaveValue("recover this queue draft\n");
    expect(commands).toHaveLength(7);
    state = "cancelling";
    event("turn.cancelling", {
      unsupportedQuestion: true,
      revision: ++revision,
    });
    const unsupported = page.getByText(/question without a reply ID/);
    await expect(unsupported).toBeVisible();
    await expect(button("Answer question")).toHaveCount(0);
    state = "";
    event("turn.interrupted", { revision: ++revision });
    turnId = "cancelled";
    event("turn.accepted", { revision: ++revision });
    event("turn.cancelling", { revision: ++revision });
    event("turn.interrupted", { revision: ++revision });
    await page.reload();
    await expect(unsupported).toHaveCount(1);
    await expect(draft).toHaveValue("recover this queue draft\n");
    expect(commands).toHaveLength(7);
  } finally {
    await server.close();
  }
}
