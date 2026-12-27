// One host-installed SDK. Neither module resolution nor the session selector
// comes from a prompt or the project. Only counts, state flags and operation names leave this process.
import { readFileSync, lstatSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const [root, dir, id, prefix, mode] = process.argv.slice(1);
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
    after.customTitle !== info.customTitle || after.archived !== info.archived) process.exit(1);

// A nonstandard data directory or a symlink never enables a write. The
// host owns the SDK and store. These checks do not grant access to a project.
function identity(state) {
  if (!prefix) return;
  const file = prefix + ".jsonl";
  try {
    const stat = lstatSync(file, { bigint: true });
    if (!stat.isFile() || stat.nlink !== 1n || stat.size !== BigInt(state.fileSize) ||
        realpathSync(file) !== file) process.exit(1);
    const folder = lstatSync(prefix, { throwIfNoEntry: false });
    if (folder && !folder.isDirectory()) process.exit(1);
    const mark = lstatSync(join(prefix, "archived.json"), { bigint: true, throwIfNoEntry: false });
    if (mark && (!mark.isFile() || mark.nlink !== 1n)) process.exit(1);
    // The SDK ignores malformed archive markers. Never replace one silently.
    if (!!mark !== (state.archived !== undefined)) process.exit(1);
    return [stat.dev,stat.ino,stat.mtimeNs,mark?.dev,mark?.ino,mark?.mtimeNs].join("-");
  } catch {
    process.exit(1);
  }
}
const key = identity(info);
const summary = {
  kind: "history", users, assistants, agents: agents.length, archived: info.archived === true,
};
if (key && info.fileSize < 8387584 && info.tag === after.tag) summary.tagged = !!info.tag;
if (mode !== "edit") {
  process.stdout.write(JSON.stringify(summary));
} else {
  if (!key || summary.tagged === undefined) process.exit(1);
  process.stdout.write(JSON.stringify(summary) + "\n");
  let data = "";
  process.stdin.setEncoding("utf8");
  for await (const chunk of process.stdin) {
    data += chunk;
    if (data.length > 1024) process.exit(1);
  }
  const action = JSON.parse(data).content[0];
  const prior = await sdk.getSessionInfo(id, { dir });
  if (prior?.sessionId !== id || prior.cwd !== dir || prior.archived !== info.archived ||
      prior.customTitle !== info.customTitle || prior.tag !== info.tag || key !== identity(prior)) process.exit(1);
  let archived = info.archived;
  let tag = info.tag;
  let title = info.customTitle;
  switch (action.name) {
    case "native-archive":
      if (archived) process.exit(1);
      archived = true;
      await sdk.archiveSession(id, { dir });
      break;
    case "native-unarchive":
      if (!archived) process.exit(1);
      archived = false;
      await sdk.unarchiveSession(id, { dir });
      break;
    case "native-title":
      title = action.argument;
      if (typeof title !== "string" || !/^[A-Za-z0-9一-鿿][A-Za-z0-9一-鿿 _-]{0,79}$/u.test(title) ||
          title !== title.trimEnd()) process.exit(1);
      await sdk.renameSession(id, title, { dir });
      break;
    case "native-tag":
      if (tag || typeof action.argument !== "string" || !action.argument) process.exit(1);
      tag = action.argument;
      await sdk.tagSession(id, tag, { dir });
      break;
    case "native-untag":
      if (!tag) process.exit(1);
      tag = undefined;
      await sdk.tagSession(id, null, { dir });
      break;
    default:
      process.exit(1);
  }
  const result = await sdk.getSessionInfo(id, { dir });
  if (result?.sessionId !== id || result.cwd !== dir ||
      result.customTitle !== title || result.archived !== archived || result.tag !== tag || !identity(result)) process.exit(1);
  process.stdout.write(action.name);
}
