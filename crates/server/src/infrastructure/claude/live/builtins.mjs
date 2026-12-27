import fs from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { query } from "/sdk/sdk.mjs";

function check(ok) {
  if (!ok) throw new Error("Inventory did not match");
}
const pkg = JSON.parse(fs.readFileSync("/sdk/package.json", "utf8"));
check(
  pkg.name === "@anthropic-ai/claude-agent-sdk" && pkg.version === "0.3.353",
);
const catalog = process.argv[1]
  .trim()
  .split("\n")
  .map((row) => row.split(" "));
function names(group, all = false) {
  return catalog
    .filter(([key, flag]) => key === group && (all || flag === "+"))
    .map(([, , name]) => name);
}
function exact(group, items) {
  check(isDeepStrictEqual(names(group).sort(), [...items].sort()));
}

async function* inspect() {
  yield {
    type: "user",
    session_id: "",
    parent_tool_use_id: null,
    message: { role: "user", content: "/list-agents" },
  };
}
let attempted = false;
const q = query({
  prompt: {
    async *[Symbol.asyncIterator]() {
      await new Promise(() => {});
    },
  },
  options: {
    cwd: "/workspace",
    model: "haiku",
    pathToClaudeCodeExecutable: "/claude",
    persistSession: false,
    tools: names("tools", true),
    strictMcpConfig: true,
    env: { ...process.env },
    extraArgs: { "safe-mode": null, restricted: null },
    settingSources: [],
    permissionMode: "default",
    canUseTool: async () => {
      attempted = true;
      return { behavior: "deny", message: "Inspection only" };
    },
  },
});

const empty = "No subagents, teammates or other Claude sessions.";
async function verify() {
  const init = await q.initializationResult();
  check(
    init.claude_code_version === "2.1.353" &&
      init.account.tokenSource === "none",
  );
  exact("caps", init.capabilities);
  exact(
    "commands",
    init.commands.map((c) => c.name),
  );
  exact(
    "aliases",
    init.commands.flatMap((c) =>
      (c.aliases ?? []).map((alias) => alias + "=" + c.name),
    ),
  );
  exact(
    "agents",
    init.agents.map((a) => a.name),
  );
  exact("styles", init.available_output_styles);
  exact(
    "models",
    init.models.map((m) => m.value),
  );
  check(
    init.commands.filter((c) => c.name === "list-agents" && c.builtin === true)
      .length === 1,
  );
  const sent = q.streamInput(inspect()).then(
    () => true,
    () => false,
  );
  let sid;
  let receipt = false;
  for await (const msg of q) {
    if (msg.type === "system" && msg.subtype === "ui_invalidate") continue;
    if (!sid) {
      check(msg.type === "system" && msg.subtype === "init");
      sid = msg.session_id;
      check(
        sid &&
          msg.claude_code_version === "2.1.353" &&
          msg.tools.includes("Task"),
      );
      exact(
        "tools",
        msg.tools.map((name) => (name === "Task" ? "Agent" : name)),
      );
      exact("commands", msg.slash_commands);
      exact("terminal", msg.terminal_slash_commands);
      exact("skills", msg.skills);
      exact("cap", msg.capabilities);
      exact(
        "plugins",
        msg.plugins.map((p) => p.name),
      );
      check(
        msg.plugins.every(
          (p) => p.path === "builtin" && p.source === p.name + "@builtin",
        ),
      );
    } else if (!receipt) {
      check(
        msg.session_id === sid &&
          msg.type === "assistant" &&
          msg.local_command_run?.command === "list-agents" &&
          msg.local_command_run.args === "" &&
          msg.local_command_source ===
            "<local-command-stdout>" + empty + "</local-command-stdout>" &&
          msg.message.content.length === 1 &&
          msg.message.content[0].text === empty,
      );
      receipt = true;
    } else {
      check(
        msg.type === "result" &&
          msg.session_id === sid &&
          msg.subtype === "success" &&
          msg.result === empty &&
          msg.is_error === false &&
          msg.num_turns === 0 &&
          msg.total_cost_usd === 0 &&
          msg.duration_api_ms === 0 &&
          !attempted &&
          isDeepStrictEqual(msg.modelUsage, {}) &&
          isDeepStrictEqual(msg.permission_denials, []),
      );
      check(await sent);
      return;
    }
  }
  throw new Error("Incomplete inventory");
}
try {
  await verify();
} finally {
  q.close();
}
process.stdout.write("verified");
