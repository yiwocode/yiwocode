// Host-selected read-only SDK. These four optional configuration files are
// snapshots in an empty, network-isolated mount namespace. No external CLI.
import { readFileSync, writeFileSync } from "node:fs";
function requireState(ok) {
  if (!ok) process.exit(1);
}
const pkg = JSON.parse(readFileSync("/sdk/package.json", "utf8"));
requireState(pkg.name === "@anthropic-ai/claude-agent-sdk" && pkg.version === "0.3.353");
const [model, names] = process.argv.slice(1);
const known = new Set(names.trim().split("\n"));
const paths = [
  "/home/reader/.claude/settings.json",
  "/workspace/.claude/settings.json",
  "/workspace/.claude/settings.local.json",
  "/etc/claude-code/managed-settings.json",
];
const sources = ["user", "project", "local", "managed"];
const data = readFileSync(0);
let pos = 0;
const files = paths.map(path => {
  const size = data.readUInt32BE(pos);
  pos += 4;
  if (!size) return false;
  requireState(size <= 65536 && pos + size <= data.length);
  const bytes = data.subarray(pos, pos + size);
  pos += size;
  const value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  requireState(value && typeof value === "object" && !Array.isArray(value));
  writeFileSync(path, bytes, {flag:"wx",mode:0o600});
  return Object.keys(value);
});
requireState(pos === data.length);
const sdk = await import("./sdk.mjs");
const result = await sdk.resolveSettings({cwd:"/workspace", settingSources:["user","project","local"]});
requireState(result.machinePolicy?.didNotLoad === false);
const effective = sdk.filterEscalatingDefaultMode(result);
const match = await sdk.matchDeniedModels([model], effective.deniedModels);
requireState(match.denied.length === 1 && typeof match.denied[0] === "boolean" && Array.isArray(match.warnings) && match.warnings.length <= 1024);
function group(settings) {
  const keys = Object.keys(settings);
  const fields = keys.filter(name => known.has(name)).sort();
  return { fields, hidden: keys.length - fields.length };
}
const rows = new Map(result.sources.map(s => [s.source, s.settings]));
requireState(rows.size === result.sources.length && [...rows.keys()].every(x=>sources.includes(x)));
const groups = sources.map((source,i) => {
  if (files[i]?.length === 0 && !rows.has(source)) return group({});
  requireState(rows.has(source) === Boolean(files[i]));
  return files[i] ? group(rows.get(source)) : null;
});
// Aliases can normalize to another key. Absence here does not establish
// that the corresponding value was rejected or that policy changed.
const notReturned = files.map((names,i) => names
  ? names.filter(name => known.has(name) && !groups[i].fields.includes(name)).sort()
  : []);
process.stdout.write(JSON.stringify({
  state:"read", groups, notReturned, effective:group(effective),
  filtered:result.effective.permissions?.defaultMode !== effective.permissions?.defaultMode,
  denied:match.denied[0], warnings:match.warnings.length,
}));
