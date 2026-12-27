// Exercise the server's embedded script with a local SDK double. No credentials.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const script = readFileSync(new URL(
  "../crates/server/src/infrastructure/claude/live/history.mjs", import.meta.url,
), "utf8");

function fixture(t, size = 3) {
  const build = new URL("../build/", import.meta.url);
  mkdirSync(build, { recursive: true });
  const home = mkdtempSync(join(realpathSync(build), "claude-history-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const id = "01c305e7-0d58-4733-8db8-a79b9d15fcdf";
  const prefix = join(home, id);
  const marker = join(prefix, "archived.json");
  mkdirSync(prefix);
  writeFileSync(prefix + ".jsonl", "{}\n".padEnd(size));
  writeFileSync(join(home, "package.json"), JSON.stringify({
    name: "@anthropic-ai/claude-agent-sdk", version: "0.3.353",
  }));
  writeFileSync(join(home, "sdk.mjs"), `
    import { readFileSync, writeFileSync } from "node:fs";
    import { join } from "node:path";
    export function getSessionInfo(sessionId, { dir }) {
      let archived;
      try {
        archived = JSON.parse(readFileSync(join(dir, sessionId, "archived.json"), "utf8")).archived;
      } catch {
        // The SDK treats both an absent marker and malformed JSON as unknown.
      }
      return { sessionId, dir, cwd: dir, archived, lastModified: 1, fileSize: ${size} };
    }
    export function getSessionMessages() { return []; }
    export function listSubagents() { return []; }
    export function unarchiveSession(id, { dir }) {
      // A resolved SDK call can still leave an unreadable marker.
      writeFileSync(join(dir, id, "archived.json"), "{");
    }
    export function archiveSession(id, { dir }) {
      writeFileSync(join(dir, id, "archived.json"), JSON.stringify({ archived: true }));
    }
  `);
  const run = (input) => {
    const edit = input !== undefined;
    const result = spawnSync(process.execPath, [
      "--permission", "--allow-fs-read", home,
      ...(edit ? ["--allow-fs-write", prefix + "*"] : []),
      "--input-type=module", "--eval", script, "--", home, home, id, prefix,
      ...(edit ? ["edit"] : []),
    ], { input, cwd: home, encoding: "utf8", timeout: 8000,
      env: process.platform === "win32" ? { SystemRoot: process.env.SystemRoot } : {} });
    assert.ifError(result.error);
    if (!edit || input === archive) assert.equal(result.stderr, "");
    return result;
  };
  return { run, marker };
}

const archive = JSON.stringify({ content: [{ type: "native_command", name: "native-archive" }] });

test("missing or partial input leaves the selected history untouched", (t) => {
  const { run, marker } = fixture(t);
  const initial = run();
  assert.equal(initial.status, 0);
  assert.equal(JSON.parse(initial.stdout).tagged, false);
  for (const input of ["", archive.slice(0, -1)]) {
    const result = run(input);
    assert.equal(result.status, 1);
    assert.equal(JSON.parse(result.stdout).archived, false);
    assert.equal(existsSync(marker), false);
  }
  const result = run(archive);
  assert.equal(result.status, 0);
  assert.equal(result.stdout.split("\n")[1], "native-archive");
  assert.equal(JSON.parse(readFileSync(marker, "utf8")).archived, true);
  assert.notEqual(run(archive).status, 0);
});

test("a malformed archive marker cannot be reported as active or overwritten", (t) => {
  const { run, marker } = fixture(t);
  const malformed = '{"archived":';
  writeFileSync(marker, malformed);
  for (const result of [run(), run(archive)]) {
    assert.equal(result.status, 1);
    assert.equal(result.stdout, "");
    assert.equal(readFileSync(marker, "utf8"), malformed);
  }
  writeFileSync(marker, JSON.stringify({ archived: true }));
  const restored = run();
  assert.equal(restored.status, 0);
  assert.equal(JSON.parse(restored.stdout).archived, true);
});

test("unarchive requires explicit false from the SDK after writing", (t) => {
  const { run, marker } = fixture(t);
  writeFileSync(marker, JSON.stringify({ archived: true }));
  const result = run(archive.replace("native-archive", "native-unarchive"));
  assert.equal(readFileSync(marker, "utf8"), "{");
  assert.equal(result.status, 1);
  assert.equal(JSON.parse(result.stdout).archived, true);
});

test("archive validation also applies without room to edit", (t) => {
  const { run, marker } = fixture(t, 8387584);
  const initial = run();
  assert.equal(initial.status, 0);
  assert.equal(JSON.parse(initial.stdout).tagged, undefined);
  writeFileSync(marker, "{");
  const result = run();
  assert.equal(result.status, 1);
  assert.equal(result.stdout, "");
});
