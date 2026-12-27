export type Fields = Record<
  string,
  "boolean" | "integer" | "string" | "number"
>;

export function validFields(value: Fields) {
  const fields = Object.entries(value);
  return (
    fields.length > 0 &&
    fields.length <= 16 &&
    fields.every(
      ([key, ty]) =>
        /^[A-Za-z][A-Za-z0-9_]{0,31}$/.test(key) &&
        !["constructor", "prototype"].includes(key) &&
        ["integer", "string", "boolean", "number"].includes(ty),
    )
  );
}

export function structured(draft: string) {
  const parsed = /^\/json ([^\s]+)\s([\s\S]+)$/u.exec(draft.trimStart());
  if (!parsed?.[1] || !parsed[2]?.trim()) return;
  const rows = parsed[1].split(",").map((s) => s.split(":"));
  if (rows.some((r) => r.length !== 2)) return;
  const fields = Object.fromEntries(rows) as Fields;
  if (!validFields(fields) || Object.keys(fields).length !== rows.length)
    return;
  return { fields, prompt: parsed[2] };
}

export const skills = [
  "batch",
  "claude-api",
  "dataviz",
  "deep-research",
  "doctor",
  "fewer-permission-prompts",
  "loop",
  "plugin-authoring",
  "run",
  "run-skill-generator",
  "simplify",
  "update-config",
  "verify",
  "workflow-authoring",
];
export const agents = ["claude", "Plan", "Explore", "general-purpose"];
export const styles = [
  "default",
  "Proactive",
  "Explanatory",
  "Learning",
  "Concise",
];
export type McpTool = { name: string; generation: string; resource?: string };
export function validMcp(v: unknown): v is McpTool {
  return (
    !!v &&
    typeof v === "object" &&
    Object.keys(v).length === ("resource" in v ? 3 : 2) &&
    "name" in v &&
    typeof v.name === "string" &&
    /^mcp__[A-Za-z][A-Za-z0-9-]{0,31}__[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(
      v.name,
    ) &&
    (!("resource" in v) ||
      (typeof v.resource === "string" &&
        v.resource.length <= 192 &&
        /^ui:\/\/[A-Za-z][A-Za-z0-9-]{0,31}\/[A-Za-z0-9_-]+(\/[A-Za-z0-9_-]+)*$/u.test(
          v.resource,
        ) &&
        v.resource.split("/")[2] === v.name.split("__")[1])) &&
    "generation" in v &&
    typeof v.generation === "string" &&
    /^[0-9a-f]{64}$/.test(v.generation)
  );
}
export function textOnlyCommand(draft: string) {
  return /^\s*\/(init|skill|code-review)(?:\s|$)/u.exec(draft)?.[1];
}

export const choices = [
  ["native-archive", "session.archive"],
  ["native-unarchive", "session.unarchive"],
  ["native-title", "session.name.set"],
  ["native-tag", "session.metadata.update"],
  ["native-untag", "session.metadata.update"],
  ["code-review", "command.review"],
  ["rename", "session.name.set"],
  ["color", "display.theme"],
  ["recap", "nativeCommands.invoke"],
  ["list-agents", "agent.list"],
  ["goal", "session.goal.get"],
  ["read-state", "session.readState.update"],
  ["root", "workspace.addRoot"],
  ["init", "nativeCommands.invoke"],
  ["skill", "skills.invoke"],
  ["suggest", "option.promptSuggestions"],
  ["deny-tools", "tools.deny"],
  ["checkpoint", "session.checkpoint"],
  ["rewind", "session.rewind"],
  ["budget", "cost.budget"],
  ["bare", "option.bare"],
  ["dynamic", "option.excludeDynamicSystemPromptSections"],
  ["system", "prompt.system"],
  ["append", "prompt.append"],
  ["prompts", "option.permissionPrompts"],
  ["delegate", "agent.delegate"],
  ["language", "config.session"],
  ["receipt", "option.replayUserMessages"],
  ["use-model", "model.set"],
  ["mode", "permission.mode"],
  ["thinking", "thinking.level.set"],
  ["fetch", "tools.webFetch"],
  ["monitor", "tools.process"],
  ["job", "tools.shell.background"],
  ["watch", "hooks.events"],
  ["mcp-read", "mcpServer.resource.read"],
  ["mcp-reconnect", "mcp.call"],
  ["mcp-call", "mcp.call"],
  ["mcp-tool", "mcp.call"],
  ["wake", "tools.select"],
  ["cron", "tools.select"],
  ["report", "tools.select"],
  ["tools", "tools.select"],
  ["json", "output.structured"],
  ["style", "config.session"],
  ["agent", "agent.select"],
  ["autocompact", "option.autocompact"],
] as const;
export type Choice =
  | { readState: "latest" }
  | { repoRoot: string }
  | { projectGuide: true }
  | { skill: string }
  | { promptSuggestions: boolean }
  | { denyTools: string[] }
  | { fileCheckpoint: true }
  | { rewindFiles: "latest" }
  | { budgetMicros: number }
  | { bare: true }
  | { excludeDynamic: true }
  | { systemPreset: "outline" }
  | { appendPreset: "outline" }
  | { permissionPrompts: "host" }
  | { delegate: "general-purpose" }
  | { language: "Chinese" | "English" }
  | { replayUser: true }
  | { useModel: "current" }
  | { permissionMode: "plan" }
  | { thinkingBudget: 0 }
  | { webFetch: string }
  | { monitorShell: true }
  | { backgroundShell: true }
  | { hookEvents: true }
  | { mcpRead: McpTool }
  | { mcpReconnect: McpTool }
  | { mcpCall: McpTool }
  | { mcpTool: McpTool }
  | { toolSet: string[] }
  | { outputFields: Fields }
  | { agent: string }
  | { outputStyle: string }
  | { autoCompactTokens: number };

const cronTools = ["CronCreate", "CronDelete", "CronList"];
function cron(names: string[]) {
  return (
    names.length === cronTools.length &&
    names.every((v, i) => v === cronTools[i])
  );
}

export function fetchPage(page: unknown): page is string {
  return (
    typeof page === "string" &&
    page.length <= 200 &&
    /^https:\/\/(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}\/(?:[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*(?:\/[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*)*\/?)?$/u.test(
      page,
    )
  );
}
export function validChoice(value: object): boolean {
  if (Object.keys(value).length !== 1) return false;
  if ("fileCheckpoint" in value) return value.fileCheckpoint === true;
  if ("rewindFiles" in value) return value.rewindFiles === "latest";
  if ("budgetMicros" in value)
    return (
      typeof value.budgetMicros === "number" &&
      Number.isSafeInteger(value.budgetMicros) &&
      value.budgetMicros >= 1 &&
      value.budgetMicros <= 1000000
    );
  if ("bare" in value) return value.bare === true;
  if ("excludeDynamic" in value) return value.excludeDynamic === true;
  if ("systemPreset" in value) return value.systemPreset === "outline";
  if ("appendPreset" in value) return value.appendPreset === "outline";
  if ("permissionPrompts" in value) return value.permissionPrompts === "host";
  if ("delegate" in value) return value.delegate === "general-purpose";
  if ("language" in value)
    return value.language === "English" || value.language === "Chinese";
  if ("replayUser" in value) return value.replayUser === true;
  if ("useModel" in value) return value.useModel === "current";
  if ("permissionMode" in value) return value.permissionMode === "plan";
  if ("thinkingBudget" in value) return value.thinkingBudget === 0;
  if ("webFetch" in value) return fetchPage(value.webFetch);
  if ("monitorShell" in value) return value.monitorShell === true;
  if ("backgroundShell" in value) return value.backgroundShell === true;
  if ("hookEvents" in value) return value.hookEvents === true;
  if ("mcpRead" in value)
    return validMcp(value.mcpRead) && !!value.mcpRead.resource;
  if ("mcpReconnect" in value) return validMcp(value.mcpReconnect);
  if ("mcpCall" in value) return validMcp(value.mcpCall);
  if ("mcpTool" in value) return validMcp(value.mcpTool);
  if ("readState" in value) return value.readState === "latest";
  if ("repoRoot" in value)
    return (
      typeof value.repoRoot === "string" &&
      value.repoRoot.length <= 240 &&
      value.repoRoot.split(/[./]/u).every((s) => /^[A-Za-z0-9_-]+$/u.test(s))
    );
  if ("projectGuide" in value) return value.projectGuide === true;
  if ("skill" in value)
    return typeof value.skill === "string" && skills.includes(value.skill);
  if ("promptSuggestions" in value)
    return typeof value.promptSuggestions === "boolean";
  if ("denyTools" in value)
    return (
      Array.isArray(value.denyTools) &&
      value.denyTools.length > 0 &&
      value.denyTools.every((t) =>
        ["Read", "Write", "Edit", "AskUserQuestion", "Bash"].includes(t),
      ) &&
      validChoice({ toolSet: value.denyTools })
    );
  if ("toolSet" in value)
    return (
      Array.isArray(value.toolSet) &&
      (cron(value.toolSet) ||
        (value.toolSet.length === 2 &&
          value.toolSet.includes("Read") &&
          value.toolSet.includes("NotebookEdit")) ||
        (value.toolSet.length === 1 && value.toolSet[0] === "ScheduleWakeup") ||
        (value.toolSet.length === 2 &&
          value.toolSet.includes("EnterPlanMode") &&
          value.toolSet.includes("ExitPlanMode")) ||
        ((!value.toolSet.includes("ToolSearch") ||
          value.toolSet.some(
            (t) => typeof t === "string" && t.startsWith("Task"),
          )) &&
          new Set(value.toolSet).size === value.toolSet.length &&
          value.toolSet.every(
            (v: unknown) =>
              typeof v === "string" &&
              [
                "Read",
                "Write",
                "Edit",
                "AskUserQuestion",
                "Bash",
                "Glob",
                "Grep",
                "ListAgents",
                "ReportFindings",
                "ToolSearch",
                "TaskCreate",
                "TaskGet",
                "TaskUpdate",
                "TaskList",
              ].includes(v),
          )))
    );
  if ("outputFields" in value)
    return (
      !!value.outputFields &&
      typeof value.outputFields === "object" &&
      validFields(value.outputFields as Fields)
    );
  if ("agent" in value)
    return typeof value.agent === "string" && agents.includes(value.agent);
  if ("outputStyle" in value)
    return (
      typeof value.outputStyle === "string" &&
      styles.includes(value.outputStyle)
    );
  if ("autoCompactTokens" in value) {
    const n = value.autoCompactTokens;
    return (
      typeof n === "number" &&
      Number.isInteger(n) &&
      n >= 100000 &&
      n <= 1000000
    );
  }
  return false;
}

export type LocalPart =
  | {
      type: "native_command";
      name:
        | "recap"
        | "list-agents"
        | "native-archive"
        | "native-unarchive"
        | "native-untag";
      argument?: never;
    }
  | {
      type: "native_command";
      name: "rename" | "color" | "native-tag" | "native-title" | "code-review";
      argument: string;
    }
  | {
      type: "native_command";
      name: "goal";
      argument?: "clear" | `run ${string}`;
    };
export function validLocal(part: LocalPart) {
  if (
    part.name === "recap" ||
    part.name === "list-agents" ||
    part.name === "native-archive" ||
    part.name === "native-unarchive" ||
    part.name === "native-untag"
  )
    return !("argument" in part);
  if (
    part.name === "rename" ||
    part.name === "native-tag" ||
    part.name === "native-title"
  )
    return (
      /^[A-Za-z0-9一-鿿][A-Za-z0-9一-鿿 _-]{0,79}$/u.test(part.argument) &&
      !part.argument.endsWith(" ")
    );
  if (part.name === "code-review")
    return (
      /^text [A-Za-z0-9一-鿿][ -?A-_a-~一-鿿]{0,1999}$/u.test(part.argument) &&
      !part.argument.includes("  ") &&
      !part.argument.endsWith(" ")
    );
  if (part.name === "color")
    return [
      "red",
      "blue",
      "green",
      "yellow",
      "purple",
      "orange",
      "pink",
      "cyan",
    ].includes(part.argument);
  return (
    part.name === "goal" &&
    (part.argument === undefined ||
      part.argument === "clear" ||
      (/^run [A-Za-z0-9一-鿿][A-Za-z0-9一-鿿 _.,!?，。！？-]{0,3999}$/u.test(
        part.argument,
      ) &&
        !part.argument.endsWith(" ") &&
        part.argument.toLowerCase() !== "run clear"))
  );
}
type Discovery = {
  listing?: { kind: string; archived?: boolean; tagged?: boolean } | undefined;
  projectGuide?: boolean;
  fetchPage?: string;
  builtinSkills?: string[];
  sessionActions?: string[];
  resumed?: boolean;
  thinkingOff?: boolean;
  agents: string[];
  styles: string[];
  limit: number;
  auto: boolean;
};
export function turn(
  draft: string,
  scope: Discovery | undefined,
  shell = false,
  mcp: McpTool[] = [],
):
  | { prompt: string; choice: Choice }
  | { native: LocalPart; choice?: never }
  | undefined {
  if (!scope) return;
  const action = draft.trim();
  if (
    scope.resumed &&
    draft.trimStart().startsWith("/cron ") &&
    action !== "/cron"
  )
    return {
      prompt: draft.trimStart().slice("/cron ".length),
      choice: { toolSet: [...cronTools] },
    };
  if (draft.trimStart().startsWith("/wake ") && action !== "/wake")
    return {
      prompt: draft.trimStart().slice("/wake ".length),
      choice: { toolSet: ["ScheduleWakeup"] },
    };
  if (draft.trimStart().startsWith("/report ") && action !== "/report")
    return {
      prompt: draft.trimStart().slice("/report ".length),
      choice: { toolSet: ["Read", "ReportFindings"] },
    };
  if (action.startsWith("/native-")) {
    const info = scope.listing;
    if (
      !scope.resumed ||
      info?.kind !== "history" ||
      typeof info.tagged !== "boolean"
    )
      return;
    const name = action.slice(1);
    if (
      (name === "native-archive" && info.archived === false) ||
      (name === "native-unarchive" && info.archived === true) ||
      (name === "native-untag" && info.tagged)
    )
      return { native: { type: "native_command", name } };
    const command = draft.trimStart().startsWith("/native-title ")
      ? "native-title"
      : "native-tag";
    if (
      (command === "native-title" || !info.tagged) &&
      draft.trimStart().startsWith("/" + command + " ")
    ) {
      const native: LocalPart = {
        type: "native_command",
        name: command,
        argument: draft.trimStart().slice(command.length + 2),
      };
      if (validLocal(native)) return { native };
    }
    return;
  }
  if (action === "/recap" || action === "/list-agents") {
    const name = action === "/recap" ? "recap" : "list-agents";
    return scope.resumed && scope.sessionActions?.includes(name)
      ? { native: { type: "native_command", name } }
      : undefined;
  }
  const local = /^\/(rename|code-review|color|goal) (.+)$/u.exec(
    draft.trimStart(),
  );
  if (local) {
    const name = local[1],
      arg = local[2];
    if (
      !arg ||
      !name ||
      !scope.resumed ||
      !scope.sessionActions?.includes(name)
    )
      return;
    if (name === "goal") {
      if (arg === "status") return { native: { type: "native_command", name } };
      if (arg.startsWith("run ")) {
        const native: LocalPart = {
          type: "native_command",
          name,
          argument: `run ${arg.slice(4)}`,
        };
        if (validLocal(native)) return { native };
      }
      if (arg === "clear")
        return { native: { type: "native_command", name, argument: arg } };
    } else if (
      name === "rename" ||
      name === "code-review" ||
      name === "color"
    ) {
      const native: LocalPart = { type: "native_command", name, argument: arg };
      if (validLocal(native)) return { native };
    }
    return;
  }
  const connection = /^\/(mcp-read|mcp-reconnect) ([^\s]+)$/u.exec(
    draft.trimStart(),
  );
  if (connection && scope.resumed) {
    const item = mcp.find((t) => t.name === connection[2]);
    if (!item || !validMcp(item)) return;
    if (connection[1] === "mcp-reconnect")
      return { prompt: item.name, choice: { mcpReconnect: item } };
    if (item.resource) return { prompt: item.name, choice: { mcpRead: item } };
    return;
  }
  if (scope.resumed && draft.trimStart() === "/rewind latest")
    return { prompt: "latest", choice: { rewindFiles: "latest" } };
  const json = structured(draft);
  if (json)
    return { prompt: json.prompt, choice: { outputFields: json.fields } };
  const parts =
    /^\/(agent|style|autocompact|tools|mcp-call|mcp-tool|watch|job|fetch|monitor|read-state|root|init|skill|suggest|deny-tools|checkpoint|budget|bare|dynamic|system|append|prompts|delegate|language|receipt|use-model|mode|thinking) ([^\s]+)\s([\s\S]+)$/u.exec(
      draft.trimStart(),
    );
  if (!parts?.[2] || !parts[3]?.trim()) return;
  const value = parts[2],
    prompt = parts[3];
  if (
    parts[1] === "agent" &&
    agents.includes(value) &&
    scope.agents.includes(value)
  )
    return { prompt, choice: { agent: value } };
  if (
    parts[1] === "style" &&
    styles.includes(value) &&
    scope.styles.includes(value)
  )
    return { prompt, choice: { outputStyle: value } };
  if (
    parts[1] === "delegate" &&
    value === "general-purpose" &&
    scope.agents.includes(value)
  )
    return { prompt, choice: { delegate: value } };
  if (
    parts[1] === "suggest" &&
    (value === "off" || (value === "on" && scope.resumed))
  )
    return { prompt, choice: { promptSuggestions: value === "on" } };
  if (parts[1] === "deny-tools") {
    const denyTools = value.split(",");
    if (validChoice({ denyTools })) return { prompt, choice: { denyTools } };
  }
  if (
    ((parts[1] === "init" && scope.projectGuide && value === "project") ||
      (parts[1] === "skill" &&
        scope.builtinSkills?.includes(value) &&
        skills.includes(value))) &&
    new TextEncoder().encode(prompt).length <= 16384 &&
    prompt.trim() === prompt &&
    !prompt.startsWith("/") &&
    !prompt.includes("\r") &&
    !prompt.includes("\0") &&
    !prompt.includes("@") &&
    !/<\/?command-/u.test(prompt)
  )
    return {
      prompt,
      choice: parts[1] === "init" ? { projectGuide: true } : { skill: value },
    };
  if (parts[1] === "root" && validChoice({ repoRoot: value }))
    return { prompt, choice: { repoRoot: value } };
  if (parts[1] === "read-state" && scope.resumed && value === "latest")
    return { prompt, choice: { readState: value } };
  if (parts[1] === "checkpoint" && value === "on")
    return { prompt, choice: { fileCheckpoint: true } };
  if (parts[1] === "budget" && /^(?:[1-9][0-9]{0,5}|1000000)$/u.test(value))
    return { prompt, choice: { budgetMicros: Number(value) } };
  if (parts[1] === "bare" && value === "on")
    return { prompt, choice: { bare: true } };
  if (parts[1] === "dynamic" && value === "off")
    return { prompt, choice: { excludeDynamic: true } };
  if (parts[1] === "system" && value === "outline")
    return { prompt, choice: { systemPreset: value } };
  if (parts[1] === "append" && value === "outline")
    return { prompt, choice: { appendPreset: value } };
  if (parts[1] === "prompts" && value === "host")
    return { prompt, choice: { permissionPrompts: value } };
  if (parts[1] === "language" && (value === "English" || value === "Chinese"))
    return { prompt, choice: { language: value } };
  if (parts[1] === "receipt" && value === "on")
    return { prompt, choice: { replayUser: true } };
  if (parts[1] === "use-model" && value === "current")
    return { prompt, choice: { useModel: "current" } };
  if (parts[1] === "mode" && value === "plan")
    return { prompt, choice: { permissionMode: "plan" } };
  if (parts[1] === "thinking" && value === "off" && scope.thinkingOff)
    return { prompt, choice: { thinkingBudget: 0 } };
  if (parts[1] === "fetch" && fetchPage(value) && scope.fetchPage === value)
    return { prompt: draft.trimStart().slice(7), choice: { webFetch: value } };
  if (parts[1] === "monitor" && value === "shell" && shell)
    return { prompt, choice: { monitorShell: true } };
  if (parts[1] === "job" && value === "shell" && shell)
    return { prompt, choice: { backgroundShell: true } };
  if (parts[1] === "watch" && value === "hooks")
    return { prompt, choice: { hookEvents: true } };
  if (parts[1] === "mcp-call" && scope.resumed) {
    const item = mcp.find((t) => t.name === value);
    if (
      !item ||
      !validMcp(item) ||
      new TextEncoder().encode(prompt).length > 4096
    )
      return;
    try {
      const input: unknown = JSON.parse(prompt);
      if (input && typeof input === "object" && !Array.isArray(input))
        return { prompt, choice: { mcpCall: item } };
    } catch {
      return;
    }
  }
  if (parts[1] === "mcp-tool") {
    const item = mcp.find((t) => t.name === value);
    if (item && validMcp(item)) return { prompt, choice: { mcpTool: item } };
  }
  if (parts[1] === "tools") {
    const toolSet = value === "none" ? [] : value.split(",");
    if (cron(toolSet) && !scope.resumed) return;
    if (validChoice({ toolSet }) && (shell || !toolSet.includes("Bash")))
      return { prompt, choice: { toolSet } };
  }
  const n = Number(value);
  if (
    parts[1] === "autocompact" &&
    scope.auto &&
    /^[1-9][0-9]*$/.test(value) &&
    n >= 100000 &&
    n <= Math.min(scope.limit, 1000000)
  )
    return { prompt, choice: { autoCompactTokens: n } };
}
