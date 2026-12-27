// Run only inside the offline SDK sandbox. No host content is mounted.
// The program and every argument, file and test service below are fixed.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { isDeepStrictEqual } from "node:util";
function check(ok) {
  if (!ok) throw Error("Local CLI check failed");
}
function run(args, status = 0) {
  const p = spawnSync("/claude", args, {
    input: "",
    maxBuffer: 256 * 1024,
    timeout: 2000,
    killSignal: "SIGKILL",
    encoding: "utf8",
  });
  check(!p.error && !p.signal && p.status === status);
  return p;
}
function cli(...args) {
  return run(args).stdout;
}
function report(...args) {
  return JSON.parse(cli(...args, "--json"));
}
function write(path, contents, flag = "wx") {
  fs.writeFileSync(path, contents, { mode: 0o600, flag });
}
function identity() {
  check(cli("--version").trim() === "2.1.353 (Claude Code)");
  const account = JSON.parse(run(["auth", "status", "--json"], 1).stdout);
  check(!account.loggedIn && account.authMethod === "none");
  check(
    run(["auth", "status", "--text"], 1).stdout.startsWith("Not logged in."),
  );
  check(isDeepStrictEqual(report("agents"), []));
  const baseline = JSON.parse(cli("auto-mode", "defaults"));
  check(
    Array.isArray(baseline.allow) &&
      baseline.allow.length > 0 &&
      isDeepStrictEqual(JSON.parse(cli("auto-mode", "config")), baseline),
  );
}
function mcp() {
  // A single static stdio service. Its only capability is an empty tool list.
  const path = "/workspace/check.mjs";
  write(
    path,
    `import {createInterface} from 'node:readline';
 for await(const line of createInterface({input:process.stdin})){
    const request=JSON.parse(line);
    if(!("id" in request))continue;
    const response={id:request.id,jsonrpc:"2.0"};
    if(request.method==="initialize")response.result={protocolVersion:request.params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:"fixture",version:"1.0.0"}};
    else if(request.method==="tools/list")response.result={tools:[]};
    else response.error={code:-32601,message:"Unsupported"};
    console.log(JSON.stringify(response));
 }`,
  );
  const name = "fixture";
  for (const [scope, expected] of [
    ["local", "✔ Connected"],
    ["project", "Pending approval"],
    ["user", "Not checked (folder not trusted"],
  ]) {
    const args =
      scope === "local"
        ? ["mcp", "add", "--scope", scope, name, "/node", "--", path]
        : [
            "mcp",
            "add-json",
            "--scope",
            scope,
            name,
            JSON.stringify({ command: "/node", args: [path] }),
          ];
    cli(...args);
    if (scope === "local")
      check(run(args, 1).stderr.includes("already exists in local config"));
    const info = cli("mcp", "get", name);
    check(
      info.startsWith("fixture:") &&
        info.includes(expected) &&
        info.toLowerCase().includes("scope: " + scope + " config"),
    );
    const listed = cli("mcp", "list");
    check(
      listed.includes("fixture: /node " + path) && listed.includes(expected),
    );
    cli("mcp", "remove", "--scope", scope, name);
    check(
      run(["mcp", "get", name], 1).stderr.includes(
        'No MCP server named "fixture"',
      ),
    );
  }
  check(cli("mcp", "list").startsWith("No MCP servers configured."));
}
function plugins() {
  const registry = "/workspace/registry";
  const dir = registry + "/plugins/fixture";
  const market = registry + "/.claude-plugin/marketplace.json";
  const name = "fixture@local-test";
  fs.mkdirSync(registry + "/.claude-plugin", { recursive: true });
  fs.mkdirSync(dir + "/.claude-plugin", { recursive: true });
  function manifest(version, flag) {
    write(
      dir + "/.claude-plugin/plugin.json",
      JSON.stringify({
        name: "fixture",
        description: "Local test plugin",
        version,
      }),
      flag,
    );
    write(
      market,
      JSON.stringify({
        name: "local-test",
        owner: { name: "Atlas" },
        plugins: [{ name: "fixture", source: "./plugins/fixture", version }],
      }),
      flag,
    );
  }
  function operation(action) {
    const r = report("plugin", action, name);
    check(
      r.command === action &&
        r.outcome === "ok" &&
        r.plugin === name &&
        r.scope === "user",
    );
  }
  function state(version, enabled) {
    const rows = report("plugin", "list").filter((p) => p.id === name);
    if (!version) {
      check(!rows.length);
      return;
    }
    check(
      rows.length === 1 &&
        rows[0].version === version &&
        rows[0].scope === "user" &&
        rows[0].enabled === enabled &&
        rows[0].readFromFolder === dir,
    );
  }
  function marketplace(action) {
    const r = report(
      "plugin",
      "marketplace",
      action,
      action === "add" ? registry : "local-test",
    );
    check(
      r.command === "marketplace-" + action &&
        r.outcome === "ok" &&
        r.marketplace === "local-test",
    );
  }
  manifest("1.0.0");
  cli("plugin", "validate", market);
  cli("plugin", "validate", dir);
  marketplace("add");
  const list = report("plugin", "marketplace", "list");
  check(
    list.length === 1 &&
      list[0].name === "local-test" &&
      list[0].source === "directory" &&
      list[0].path === registry,
  );
  operation("install");
  state("1.0.0", true);
  check(cli("plugin", "details", name).startsWith("fixture 1.0.0\n"));
  operation("disable");
  state("1.0.0", false);
  operation("enable");
  state("1.0.0", true);
  manifest("1.0.1", "w");
  marketplace("update");
  operation("update");
  state("1.0.1", true);
  operation("uninstall");
  state();
  marketplace("remove");
  check(isDeepStrictEqual(report("plugin", "marketplace", "list"), []));
}
function scaffold() {
  cli(
    "plugin",
    "init",
    "example",
    "--author",
    "Atlas",
    "--description",
    "Test only",
  );
  const source = "/home/reader/.claude/skills/example";
  const meta = JSON.parse(
    fs.readFileSync(source + "/.claude-plugin/plugin.json", "utf8"),
  );
  check(
    meta.name === "example" &&
      meta.description === "Test only" &&
      fs.statSync(source + "/SKILL.md").size > 0,
  );
  cli("plugin", "validate", source);
  check(
    report("plugin", "list").some(
      (p) => p.id === "example@skills-dir" && p.enabled,
    ),
  );
  cli("plugin", "eval", "init", "example", "--bare", "--eval-dir", "trial");
  check(
    ["prompt.md", "graders/criteria.md"].every(
      (name) => fs.statSync("/workspace/trial/example/" + name).size > 0,
    ),
  );
}
identity();
mcp();
plugins();
scaffold();
process.stdout.write("verified");
