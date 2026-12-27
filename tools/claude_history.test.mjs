// Exercise the server's embedded script with a local SDK double. No credentials.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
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
    let customTitle;
    export function renameSession(id, title) {
      if (title !== "Ignore") customTitle = title;
    }
    export function getSessionInfo(sessionId, { dir }) {
      let archived;
      try {
        archived = JSON.parse(readFileSync(join(dir, sessionId, "archived.json"), "utf8")).archived;
      } catch {
        // The SDK treats both an absent marker and malformed JSON as unknown.
      }
      return { sessionId, dir, cwd: dir, archived, customTitle, lastModified: 1, fileSize: ${size} };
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
  const run = (input, source = script) => {
    const edit = input !== undefined;
    const result = spawnSync(process.execPath, [
      "--permission", "--allow-fs-read", home,
      ...(edit ? ["--allow-fs-write", prefix + "*"] : []),
      "--input-type=module", "--eval", source, "--", home, home, id, prefix,
      ...(edit ? ["edit"] : []),
    ], { input, cwd: home, encoding: "utf8", timeout: 8000,
      env: process.platform === "win32" ? { SystemRoot: process.env.SystemRoot } : {} });
    assert.ifError(result.error);
    if (!edit || input === archive) assert.equal(result.stderr, "");
    return result;
  };
  return { run, marker, home, prefix };
}

const archive = JSON.stringify({ content: [{ type: "native_command", name: "native-archive" }] });

test("native title requires exact readback without releasing the title", t => {
  const { run } = fixture(t);
  const request = argument => JSON.stringify({ content: [{type:"native_command", name:"native-title", argument}] });
  const confirmed = run(request("Atlas 2"));
  assert.equal(confirmed.status, 0);
  assert.equal(confirmed.stdout.split("\n")[1], "native-title");
  assert.equal(confirmed.stdout.includes("Atlas 2"), false);
  assert.notEqual(run(request("Ignore")).status, 0);
});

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

const records = readFileSync(new URL(
  "../crates/server/src/infrastructure/claude/live/records.mjs", import.meta.url,
), "utf8");

function storeFixture(t) {
  const { run, home, prefix } = fixture(t);
  const read = (change = "", fault = "") => {
    writeFileSync(join(home, "sdk.mjs"), `
      import { basename } from "node:path";
      const row = id => ({uuid: "one", session_id: id, type: "user", message: { content: "PRIVATE" }});
      export function getSessionInfo(sessionId, {dir}) { return {sessionId,cwd:dir,lastModified:1}; }
      export function listSubagents() { return []; }
      export function foldSessionSummary(_, k) { return k; }
      export async function importSessionToStore(id, store, {dir}) {
        await store.append({sessionId:id,projectKey:basename(dir)},[row(id)]);
      }
      export async function listSessions({dir,sessionStore}) {
        const [entry] = await sessionStore.listSessionSummaries(basename(dir));
        return [{sessionId:entry.sessionId,cwd:dir}];
      }
      const branch = "aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa";
      export async function forkSession(id, {dir,sessionStore,upToMessageId,title}) {
        const key = {projectKey:basename(dir), sessionId:id};
        const [source] = await sessionStore.load(key);
        if (!title || (upToMessageId !== undefined && upToMessageId !== source.uuid)) throw Error();
        const copy = {...source,session_id:branch,sessionId:branch,uuid:"new"};
        const target = {...key,sessionId:branch};
        const fault = ${JSON.stringify(fault)};
        if (fault==="overwrite") target.sessionId=id;
        if (fault==="other") target.projectKey="other";
        if (fault==="reuse") copy.uuid=source.uuid;
        if (fault==="partial" && upToMessageId) copy.message.content="other";
        if (fault==="parent") copy.parentUuid=source.uuid;
        const meta = {type:"custom-title", sessionId:branch, customTitle:title};
        await sessionStore.append(target,fault==="title" ? [copy] : [copy,meta]);
        return {sessionId: fault==="wrong" ? id : branch};
      }
      export async function deleteSession(sessionId,{dir,sessionStore}) {
        const fault = ${JSON.stringify(fault)};
        if (fault==="noop") return;
        await sessionStore.delete({sessionId:fault==="source"?"source":sessionId,projectKey:basename(dir)});
      }
      export async function getSessionMessages(id,{dir,sessionStore}) {
        if (!sessionStore) return [row(id)];
        const data = await sessionStore.load({sessionId:id,projectKey:basename(dir)});
        if (!data) return [];
        const [copy] = data;
        ${change}
        return [copy];
      }
    `);
    return run(undefined, records);
  };
  return { read, prefix };
}

test("verified import exposes counts only and rejects substituted messages or identities", (t) => {
  const { read } = storeFixture(t);
  const ok = read();
  assert.equal(ok.status, 0);
  assert.deepEqual(JSON.parse(ok.stdout), {kind:"records",messages:1,agents:0,children:0,replies:0,branchPreview:"verified"});
  for (const change of ['copy.session_id="other"', 'copy.uuid="other"', 'copy.message.content="changed"']) {
    const result = read(change);
    assert.equal(result.status, 1);
    assert.equal(result.stdout, "");
  }
});

test("temporary SDK branches cannot target the source or claim unchecked cleanup", (t) => {
  const { read } = storeFixture(t);
  for (const fault of ["overwrite","other","reuse","partial","title","parent","wrong","noop","source"]) {
    const result = read("", fault);
    assert.equal(result.status, 0);
    assert.deepEqual(JSON.parse(result.stdout), {
      kind:"records",messages:1,agents:0,children:0,replies:0,branchPreview:"unavailable",
    });
  }
});

test("record verification refuses oversized and linked transcripts", (t) => {
  const { read, prefix } = storeFixture(t);
  const path = prefix + ".jsonl";
  writeFileSync(path, Buffer.alloc(8388609));
  assert.equal(read().status, 1);
  if (process.platform !== "win32") {
    rmSync(path);
    symlinkSync("sdk.mjs", path);
    assert.equal(read().status, 1);
  }
});
