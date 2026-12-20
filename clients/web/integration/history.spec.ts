import { test, expect } from "@playwright/test";
import { access } from "./desk";

test("imported text opens read-only without invented attribution", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_HISTORY!);
  await page.getByRole("button", { name: /Imported history/ }).click();
  const messages = page.getByTestId("messages");
  await expect(messages.locator("pre")).toHaveText([
    "Imported question",
    "Imported reply",
  ]);
  await expect(messages.locator("small")).toHaveCount(0);
  await expect(page.getByRole("textbox", { name: "Message" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Send" })).toBeDisabled();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
});

test("a shared session never enables the composer", async ({ page }) => {
  await access(page, "member", process.env.YIWO_HISTORY!);
  await page.getByRole("button", { name: /Review notes/ }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeDisabled();
  await expect(page.getByText("Shared session · mock")).toBeVisible();
});

test("the owner sees no privacy claim on a shared session", async ({
  page,
}) => {
  await access(page, "admin", process.env.YIWO_HISTORY!);
  await page.getByRole("button", { name: /Review notes/ }).click();
  await expect(
    page.getByRole("heading", { name: "Session · mock", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "中文" }).click();
  await expect(
    page.getByRole("heading", { name: "会话 · mock", exact: true }),
  ).toBeVisible();
});
