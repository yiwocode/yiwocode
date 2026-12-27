// One host-installed SDK. Neither module resolution nor the session selector
// comes from a prompt or the project. Only aggregate counts leave this process.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const [root, dir, id] = process.argv.slice(1);
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
if (pkg.name !== "@anthropic-ai/claude-agent-sdk" || pkg.version !== "0.3.353") {
  process.exit(1);
}
const sdk = await import(pathToFileURL(join(root, "sdk.mjs")).href);
const info = await sdk.getSessionInfo(id, { dir });
if (info?.sessionId !== id || info.cwd !== dir ||
    !Number.isSafeInteger(info.fileSize) || info.fileSize <= 0 ||
    info.fileSize > 8388608 || !Number.isFinite(info.lastModified) ||
    (info.archived !== undefined && typeof info.archived !== "boolean")) {
  process.exit(1);
}
const messages = await sdk.getSessionMessages(id, { dir, limit: 4097 });
const agents = await sdk.listSubagents(id, { dir });
if (!Array.isArray(messages) || messages.length > 4096 ||
    !Array.isArray(agents) || agents.length > 256 ||
    agents.some(s => typeof s !== "string" || !s) ||
    new Set(agents).size !== agents.length) {
  process.exit(1);
}
let users = 0;
let assistants = 0;
for (const entry of messages) {
  if (entry.session_id !== id) process.exit(1);
  if (entry.type === "user") users++;
  else if (entry.type === "assistant") assistants++;
  else process.exit(1);
}
const after = await sdk.getSessionInfo(id, { dir });
if (after?.sessionId !== id || after.cwd !== dir ||
    after.fileSize !== info.fileSize || after.lastModified !== info.lastModified ||
    after.archived !== info.archived) process.exit(1);
process.stdout.write(JSON.stringify({
  kind: "history", users, assistants, agents: agents.length, archived: info.archived === true,
}));
