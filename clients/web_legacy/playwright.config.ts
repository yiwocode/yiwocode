import { defineConfig } from "@playwright/test";

const executablePath = process.env.YIWO_CHROMIUM;
if (!executablePath) throw new Error("Use the Web builder");

export default defineConfig({ use: { launchOptions: { executablePath } } });
