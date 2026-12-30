import { createHash } from "node:crypto";
import type { Page } from "@playwright/test";

// Returning browser fixtures have previously joined the named agents.
export async function returningAgents(
  page: Page,
  user: { serverId: string; username: string },
  agents: string[],
  stale?: string,
) {
  const key =
    "yiwo.appearance." +
    createHash("sha256")
      .update(JSON.stringify([user.serverId, user.username]))
      .digest("hex");
  await page.addInitScript(
    ({ key, agents, stale }) => {
      const stored = JSON.parse(localStorage.getItem(key) ?? "{}");
      if (!("agents" in stored))
        localStorage.setItem(
          key,
          JSON.stringify({
            agents,
            preferred: stale
              ? { agent: stale, id: "sample/reader", effort: "low" }
              : undefined,
            theme: "system",
            language: "system",
            enter: true,
            thinking: "compact",
            ...stored,
          }),
        );
    },
    { key, agents, stale },
  );
}
