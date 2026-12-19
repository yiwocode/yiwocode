import { test, expect } from "@playwright/test";
import { preview } from "vite";

test("the production build boots on loopback", async ({ page }) => {
  expect(page.context().browser()?.version()).toBe(
    process.env.YIWO_CHROMIUM_VERSION,
  );
  const server = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  try {
    const address = server.httpServer.address();
    if (!address || typeof address === "string")
      throw new Error("Missing local preview");
    await page.goto(`http://127.0.0.1:${address.port}`);
    await expect(page.getByRole("heading", { name: "YiwoCode" })).toBeVisible();
  } finally {
    await server.close();
  }
});
