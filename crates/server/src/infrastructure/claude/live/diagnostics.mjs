// The service runs this check only in a private network and filesystem.
// No host settings, model account, prompt or workspace enters the sandbox.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import { isDeepStrictEqual } from "node:util";
import {
  query,
  startup,
  prewarm,
  createSdkMcpServer,
  tool,
} from "/sdk/sdk.mjs";
function check(ok) {
  if (!ok) throw new Error("SDK check incomplete");
}
const read = (path) => JSON.parse(fs.readFileSync(path, "utf8"));
const version = read("/sdk/package.json");
check(
  version.name === "@anthropic-ai/claude-agent-sdk" &&
    version.version === "0.3.353",
);
const base = {
  pathToClaudeCodeExecutable: "/claude",
  persistSession: false,
  tools: [],
  strictMcpConfig: true,
  env: { ...process.env },
  extraArgs: { "safe-mode": null },
  settingSources: ["user", "project", "local"],
};
const target = { cwd: "/workspace", model: "haiku" };
const options = { ...base, ...target };
const prompt = {
  async *[Symbol.asyncIterator]() {
    await new Promise(() => {});
  },
};
const verified = [];
async function initialized(q) {
  const init = await q.initializationResult();
  check(init.claude_code_version === "2.1.353");
  return init;
}
async function spare() {
  const handle = await prewarm({ options: base, initializeTimeoutMs: 2500 });
  let q;
  try {
    q = handle.claim({ prompt, options: target });
    await handle.claimed;
    await initialized(q);
    verified.push("prewarm");
  } finally {
    q?.close();
    handle.close();
  }
}
async function reopen() {
  const handle = await startup({ options, initializeTimeoutMs: 2500 });
  let q;
  try {
    q = handle.query(prompt);
    const init = await initialized(q);
    check(
      init.output_style === "Concise" &&
        init.current_permission_mode === "default",
    );
    verified.push("startup");
  } finally {
    q?.close();
    handle.close();
  }
}
const serverName = "isolated";
async function refused(operation, message) {
  try {
    await operation;
  } catch (e) {
    check(e?.message === message);
    return;
  }
  throw new Error("Unexpected SDK acceptance");
}
async function idle(q) {
  const usage =
    await q.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET({
      skipBehaviors: true,
    });
  check(
    usage.session.total_cost_usd === 0 &&
      usage.session.total_api_duration_ms === 0 &&
      isDeepStrictEqual(usage.session.model_usage, {}),
  );
  const result = await q.rewindFiles("11111111-1111-4111-8111-111111111111", {
    dryRun: true,
  });
  check(
    result.canRewind === false &&
      result.error === "File rewinding is not enabled.",
  );
  check((await q.backgroundTasks("absent")) === false);
  await q.stopTask("absent");
  check(isDeepStrictEqual((await q.interrupt()).still_queued, []));
  verified.push("idle");
}
async function bridge(q) {
  const state = async () => {
    const rows = await q.mcpServerStatus();
    check(
      rows.length === 1 &&
        rows[0].name === serverName &&
        rows[0].transport === "sdk",
    );
    return rows[0];
  };
  const first = await state();
  check(
    first.status === "connected" &&
      first.tools.length === 1 &&
      first.tools[0].name === "health",
  );
  verified.push("tool");
  await refused(
    q.readMcpResource(serverName, "ui://isolated/info"),
    "mcp_read_resource does not support SDK MCP servers: the caller hosts them and can read them directly",
  );
  await refused(
    q.reconnectMcpServer(serverName),
    "SDK servers should be handled in print.ts",
  );
  const result = await q.setMcpPermissionModeOverride(serverName, "default");
  check(!result.warning);
  await q.toggleMcpServer(serverName, false);
  check((await state()).status === "disabled");
  await q.toggleMcpServer(serverName, true);
  check((await state()).status === "connected");
  const removed = await q.setMcpServers({});
  check(
    isDeepStrictEqual(removed.removed, [serverName]) &&
      !Object.keys(removed.errors).length,
  );
  check((await q.mcpServerStatus()).length === 0);
  verified.push("bridge");
}
async function settings(q, model) {
  await q.applyFlagSettings({ outputStyle: "Explanatory" });
  check((await q.reinitialize()).output_style === "Explanatory");
  await q.applyFlagSettings({ outputStyle: null });
  await q.updateSettings("localSettings", { outputStyle: "Concise" });
  const local = "/workspace/.claude/settings.local.json";
  check(read(local).outputStyle === "Concise");
  let rejected = false;
  try {
    await q.updateSettings("localSettings", { language: "English" });
  } catch (e) {
    rejected = e?.message === "update_settings keys not allowed: language";
  }
  check(rejected && isDeepStrictEqual(read(local), { outputStyle: "Concise" }));
  verified.push("local");
  await q.updateSettings("userSettings", { effortLevel: "medium" });
  check(
    read("/home/reader/.claude/settings.json").modelSettings[model]
      .effortLevel === "medium",
  );
  verified.push("user");
  // A native control source beyond the two declared SDK updateSettings sources.
  await q.updateSettings("projectConfig", {
    hasClaudeMdExternalIncludesApproved: "false",
  });
  check(
    read("/home/reader/.claude/.claude.json").projects[target.cwd]
      .hasClaudeMdExternalIncludesApproved === false,
  );
  verified.push("project");
}
async function exercise() {
  const health = tool(
    "health",
    "Isolated registration check",
    {},
    async () => ({ content: [{ type: "text", text: "OK" }] }),
  );
  const isolated = createSdkMcpServer({
    name: serverName,
    version: "1.0",
    tools: [health],
  });
  const q = query({
    prompt,
    options: { ...options, mcpServers: { isolated } },
  });
  try {
    const init = await initialized(q);
    const account = await q.accountInfo();
    check(
      account.tokenSource === "none" &&
        init.current_permission_mode === "default",
    );
    verified.push("query");
    const models = await q.supportedModels();
    const targetModel = models.find((r) => r.value === "sonnet")?.resolvedModel;
    check(
      targetModel &&
        (await q.supportedAgents()).some((r) => r.name === "claude"),
    );
    check((await q.supportedCommands()).some((r) => r.name === "compact"));
    check(
      (await q.reloadOutputStyles()).available_output_styles.includes(
        "Concise",
      ),
    );
    check(
      (await q.reloadPlugins()).error_count === 0 &&
        Array.isArray((await q.reloadSkills()).skills),
    );
    verified.push("catalog");
    await q.setModel("sonnet");
    await q.setMaxThinkingTokens(2048, "omitted");
    const usage = await q.getContextUsage();
    check(usage.model === targetModel && usage.maxTokens > 0);
    const mode = await q.setPermissionMode("plan");
    check(
      mode.mode === "plan" &&
        (await q.reinitialize()).current_permission_mode === "plan",
    );
    verified.push("model");
    const path = "/workspace/note.txt";
    fs.writeFileSync(path, "Atlas\n", { flag: "wx", mode: 0o600 });
    const file = await q.readFile(path);
    check(file.contents === "Atlas\n" && !file.lossy && file.absPath === path);
    await q.seedReadState(path, fs.statSync(path).mtimeMs);
    verified.push("read");
    await bridge(q);
    await settings(q, targetModel);
    await idle(q);
  } finally {
    q.close();
  }
}

// Observe the restricted CLI independently of the SDK's temporary settings.
function controls() {
  const session = "b8c6c72a-aac7-4b70-ab91-8ca1b383fe59";
  const missing = "918eea47-68a8-4ded-8760-6cbffcc8b973";
  const requests = [
    { subtype: "initialize" },
    { subtype: "set_has_subscribers", has_subscribers: true },
    { subtype: "set_has_subscribers", has_subscribers: false },
    { subtype: "cancel_async_message", message_uuid: missing },
    { subtype: "set_color", color: "blue" },
    {
      subtype: "rename_session",
      title: "Atlas",
      source: "host",
      session_id: session,
    },
    {
      subtype: "rename_session",
      title: "Other",
      source: "host",
      session_id: missing,
    },
  ];
  const input = requests
    .map(
      (request, i) =>
        JSON.stringify({
          type: "control_request",
          request_id: String(i),
          request,
        }) + "\n",
    )
    .join("");
  const processResult = spawnSync(
    "/claude",
    [
      "-p",
      "--model",
      "haiku",
      "--verbose",
      "--input-format",
      "stream-json",
      "--output-format",
      "stream-json",
      "--session-id",
      session,
      "--permission-mode",
      "default",
      "--permission-prompt-tool",
      "stdio",
      "--restricted",
      "--strict-mcp-config",
      "--safe-mode",
      "--tools",
      "",
      "--disable-slash-commands",
      "--no-session-persistence",
    ],
    {
      input,
      maxBuffer: 65536,
      encoding: "utf8",
      stdio: ["pipe", "pipe", "ignore"],
      timeout: 2500,
      killSignal: "SIGKILL",
    },
  );
  check(
    processResult.status === 0 &&
      !processResult.error &&
      processResult.stdout.endsWith("\n"),
  );
  const rows = processResult.stdout
    .slice(0, -1)
    .split("\n")
    .map((line) => JSON.parse(line));
  if (
    rows[0]?.type === "system" &&
    rows[0].subtype === "ui_invalidate" &&
    rows[0].session_id === session
  )
    rows.shift();
  function response(i, error) {
    const frame = rows.shift();
    const r = frame.response;
    check(
      frame.type === "control_response" &&
        r.request_id === String(i) &&
        r.subtype === (error ? "error" : "success") &&
        r.error === error,
    );
    if (i > 0 && i !== 3) check(r.response === undefined);
    return r.response;
  }
  check(response(0).claude_code_version === "2.1.353");
  response(1);
  response(2);
  check(isDeepStrictEqual(response(3), { cancelled: false }));
  response(4, "Unsupported control request subtype: set_color");
  const title = rows.shift();
  check(
    title.type === "system" &&
      title.subtype === "session_title_changed" &&
      title.session_id === session &&
      title.title === "Atlas",
  );
  response(5);
  response(6, "session_id is not the current session");
  check(!rows.length);
  verified.push("controls");
}
// No prompt or account. Only fixed values inside the private SDK sandbox.
async function launchProfile(delivery, path) {
  const viaInit = delivery === "initialize";
  const debugFile = "/workspace/" + delivery + ".log";
  const abortController = new AbortController();
  let exited;
  function spawnClaudeCodeProcess({ command, args, cwd, env, signal }) {
    check(command === "/claude" && cwd === target.cwd && !exited);
    for (const flag of [
      "--safe-mode",
      "--no-session-persistence",
      "--tools=",
      "--strict-mcp-config",
      "--max-turns=1",
      "--task-budget=2000",
      "--fallback-model=sonnet",
      "--project-config-root=/workspace/context",
      "--debug-file=" + debugFile,
    ])
      check(args.includes(flag));
    for (const flag of ["--mcp-config", "--plugin-dir=" + path, "--settings"])
      check(args.includes(flag) === !viaInit);
    check(args.includes("--initialize-fields=settings") === viaInit);
    const child = spawn(command, args, {
      cwd,
      env,
      signal,
      stdio: ["pipe", "pipe", "pipe"],
    });
    exited = new Promise((resolve) =>
      child.once("close", (code, signal) => resolve(code === 0 && !signal)),
    );
    return child;
  }
  let unexpected = false;
  const q = query({
    prompt,
    options: {
      ...options,
      spawnClaudeCodeProcess,
      abortController,
      loadTimeoutMs: 4000,
      agents: {
        example: { description: "Example", prompt: "Example", tools: [] },
      },
      pluginDelivery: delivery,
      plugins: [{ type: "local", path }],
      settingsDelivery: delivery,
      settings: { outputStyle: "Concise" },
      mcpServersDelivery: delivery,
      mcpServers: { probe: { command: "/node", args: ["--version"] } },
      debug: true,
      debugFile,
      projectConfigRoot: "/workspace/context",
      skills: [],
      maxTurns: 1,
      taskBudget: { total: 2000 },
      fallbackModel: "sonnet",
      supportedDialogKinds: ["refusal_fallback_prompt"],
      onUserDialog: async () => {
        unexpected = true;
        throw new Error("Unexpected dialog");
      },
    },
  });
  try {
    const init = await initialized(q);
    check(
      init.output_style === "Concise" &&
        init.agents.some(
          (a) => a.name === "example" && a.description === "Example",
        ),
    );
    if (viaInit)
      check(init.plugins_applied === true && init.mcp_servers_applied === true);
    const state = await q.reloadPlugins();
    check(
      state.error_count === 0 &&
        state.plugins.some(
          (p) =>
            p.path === path &&
            p.name === "example" &&
            p.source === "example@inline" &&
            p.version === "1.0.0",
        ),
    );
    check((await q.mcpServerStatus()).length === 0);
    check(
      fs.statSync(debugFile).size <= 262144 &&
        fs
          .readFileSync(debugFile, "utf8")
          .includes("--mcp-config: server ignored (safe mode): probe"),
    );
    abortController.abort();
    check(await exited);
    check(!unexpected);
  } finally {
    q.close();
  }
  verified.push(delivery);
}
async function launches() {
  let spawned = false;
  await refused(
    (async () => {
      const q = query({
        prompt,
        options: {
          ...options,
          supportedDialogKinds: ["refusal_fallback_prompt"],
          spawnClaudeCodeProcess() {
            spawned = true;
            throw Error("Unexpected process");
          },
        },
      });
      try {
        await q.initializationResult();
      } finally {
        q.close();
      }
    })(),
    "supportedDialogKinds requires an onUserDialog callback -- declaring dialog kinds without a handler would park dialogs nothing can answer. Provide onUserDialog, or omit supportedDialogKinds.",
  );
  check(!spawned);
  const path = "/workspace/addon";
  fs.mkdirSync(path + "/.claude-plugin", { recursive: true });
  fs.writeFileSync(
    path + "/.claude-plugin/plugin.json",
    JSON.stringify({
      name: "example",
      version: "1.0.0",
      description: "Local example",
    }),
    { flag: "wx", mode: 0o600 },
  );
  fs.mkdirSync("/workspace/context/.claude", { recursive: true });
  await launchProfile("initialize", path);
  await launchProfile("argv", path);
}

controls();
await launches();
await spare();
await exercise();
await reopen();
process.stdout.write(JSON.stringify(verified));
