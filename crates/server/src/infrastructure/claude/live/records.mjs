// Validate a prospective import inside a single read-only SDK process. Only
// the authenticated binding is accepted. No transcript leaves this process.
import { lstatSync, readFileSync, realpathSync, readdirSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const [root, dir, id, prefix] = process.argv.slice(1);
function requireState(value) {
  if (!value) process.exit(1);
}
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
requireState(pkg.name === "@anthropic-ai/claude-agent-sdk" && pkg.version === "0.3.353");
const sdk = await import(pathToFileURL(join(root, "sdk.mjs")).href);

function snapshot() {
  const files = new Map();
  let size = 0n;
  function inspect(file) {
    const stat = lstatSync(file, { bigint: true });
    size += stat.size;
    requireState(stat.isFile() && stat.nlink === 1n && stat.size > 0n &&
      realpathSync(file) === file && size <= 8388608n);
    files.set(file, [stat.dev, stat.ino, stat.size, stat.mtimeNs].join("-"));
  }
  inspect(prefix + ".jsonl");
  const folder = join(prefix, "subagents");
  for (const path of [prefix, folder]) {
    const stat = lstatSync(path, { throwIfNoEntry: false });
    if (!stat) return files;
    requireState(stat.isDirectory() && realpathSync(path) === path);
  }
  for (const name of readdirSync(folder)) {
    if (!name.endsWith(".jsonl")) continue;
    requireState(/^agent-[a-zA-Z0-9_-]{1,128}\.jsonl$/.test(name) && files.size <= 32);
    inspect(join(folder, name));
  }
  return files;
}
const before = snapshot();
const info = await sdk.getSessionInfo(id, { dir });
requireState(info?.sessionId === id && info.cwd === dir && Number.isFinite(info.lastModified));
const agents = await sdk.listSubagents(id, { dir });
requireState(Array.isArray(agents) && agents.length === before.size - 1 &&
  new Set(agents).size === agents.length &&
  agents.every(a => typeof a === "string" && /^[a-zA-Z0-9_-]{1,128}$/.test(a) &&
    before.has(join(prefix,"subagents","agent-" + a + ".jsonl"))));

const project = basename(dirname(prefix));
const data = new Map();
const ids = new Map();
let summary;
let total = 0;
function key(k) {
  requireState(k.projectKey === project && k.sessionId === id &&
    (k.subpath === undefined || agents.some(a => k.subpath === "subagents/agent-" + a)));
  return k.subpath ?? "";
}
const store = {
  async append(k, batch) {
    const name = key(k);
    const rows = data.get(name) ?? [];
    const seen = ids.get(name) ?? new Map();
    const added = [];
    for (const entry of batch) {
      requireState(++total <= 16384 && typeof entry?.type === "string");
      if (entry.uuid !== undefined) {
        requireState(typeof entry.uuid === "string" && entry.uuid.length > 0);
        if (seen.has(entry.uuid)) {
          requireState(JSON.stringify(seen.get(entry.uuid)) === JSON.stringify(entry));
          continue;
        }
        seen.set(entry.uuid, entry);
      }
      added.push(entry);
    }
    if (!name) summary = sdk.foldSessionSummary(summary, k, added, {mtime:info.lastModified});
    data.set(name, rows.concat(added));
    ids.set(name, seen);
  },
  async load(k) { return data.get(key(k)) ?? null; },
  async listSubkeys(k) { key(k); return [...data.keys()].filter(Boolean); },
  async listSessions(p) {
    requireState(p === project);
    return [{sessionId:id, mtime:info.lastModified}];
  },
  async listSessionSummaries(p) {
    requireState(p === project && summary?.sessionId === id);
    return [summary];
  },
};
await sdk.importSessionToStore(id, store, {dir, includeSubagents:true});
requireState(data.size === before.size && summary?.sessionId === id);
const list = await sdk.listSessions({dir, sessionStore:store, includeWorktrees:false});
requireState(list.length === 1 && list[0].sessionId === id && list[0].cwd === dir);

let messages = 0, children = 0, replies = 0;
for (const agent of [null, ...agents]) {
  const read = options => agent === null ? sdk.getSessionMessages(id, options) :
    sdk.getSubagentMessages(id, agent, options);
  const original = await read({dir, limit:4097});
  const imported = await read({dir, limit:4097, sessionStore:store});
  requireState(original.length > 0 && original.length === imported.length &&
    original.length <= 4096 && new Set(original.map(r => r.uuid)).size === original.length);
  for (const [i, row] of original.entries()) {
    const copy = imported[i];
    requireState(typeof row.uuid === "string" && row.uuid.length && row.uuid === copy.uuid &&
      row.session_id === id && copy.session_id === id &&
      (row.type === "user" || row.type === "assistant") && row.type === copy.type &&
      JSON.stringify(row.message) === JSON.stringify(copy.message));
    if (agent === null) messages++;
    else {
      requireState(++children <= 4096);
      if (row.type === "assistant" && Array.isArray(row.message?.content) &&
          row.message.content.some(c => c?.type === "text" && typeof c.text === "string" && c.text)) {
        replies++;
      }
    }
  }
}
const after = snapshot();
requireState(before.size === after.size && [...before].every(([k,v]) => v === after.get(k)));
process.stdout.write(JSON.stringify({kind:"records",messages,agents:agents.length,children,replies}));
