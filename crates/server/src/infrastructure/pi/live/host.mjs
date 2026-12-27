class HostDenied extends Error {}

// Only a host-selected native handler can run here. Keep one private
// connection open from the exact preview through the native result.
async function approvedHostCall(directory, tool, input, signal, run) {
  signal?.throwIfAborted();
  const json = JSON.stringify(input);
  const body =
    JSON.stringify({ name: "host", args: { tool, input: JSON.parse(json) } }) +
    "\n";
  if (Buffer.byteLength(body) >= 16384)
    throw Error("Tool input exceeds the preview limit");
  const fd = openSync(directory, "r");
  const socket = createConnection({
    path: "/proc/self/fd/" + fd + "/call",
    signal,
  });
  try {
    socket.write(body);
    for await (const decision of toolLines({
      input: socket,
      terminal: false,
    })) {
      if (decision !== "allow") throw new HostDenied("Host tool denied. Do not retry.");
      signal?.throwIfAborted();
      let ok = false;
      try {
        const result = await run(JSON.parse(json));
        ok = !!result && !result.isError;
        return result;
      } catch {
        throw Error("Host tool failed. Check the host before retrying.");
      } finally {
        await new Promise((resolve, reject) =>
          socket.write(ok ? "ok\n" : "no\n", (e) =>
            e ? reject(e) : resolve(),
          ),
        );
      }
    }
    throw Error("Host tool request withdrawn");
  } finally {
    socket.destroy();
    closeSync(fd);
  }
}

// Host extensions run as the operator. Their tools need a separate grant
// from workspace tools and cannot replace one by registering the same name.
function selectedHostTools() {
  return [
    ...new Set(
      (settings.getDefaultTools() ?? []).filter(
        (name) =>
          /^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}$/.test(name) &&
          !["read", "write", "edit", "bash", "ls", "grep", "find"].includes(
            name,
          ),
      ),
    ),
  ].slice(0, 64);
}

function hostTools(directory) {
  const names = new Set(directory ? selectedHostTools() : []);
  const guarded = new WeakSet();
  const wrap = (definition) => {
    const { name, execute } = definition;
    const tool = {
      ...definition,
      async execute(id, args, signal, update, ctx) {
        return approvedHostCall(directory, name, args, signal, (input) => {
          if (
            session.getToolDefinition(name)?.execute !== tool.execute ||
            !session.getActiveToolNames().includes(name)
          )
            throw Error("Host tool changed");
          return execute.call(definition, id, input, signal, update, ctx);
        });
      },
    };
    guarded.add(tool.execute);
    return tool;
  };
  const mcp = [...names].filter((n) => n.startsWith("mcp__"));
  const factories = [];
  if (mcp.length && typeof createMcpExtension === "function") {
    factories.push({
      builtin: true,
      name: "mcp",
      replaceable: true,
      async factory(pi) {
        const { loadMcpConfig } = await import(
          pathToFileURL(join(sdk, "dist/extensions/mcp/config.js"))
        );
        const { mcpNamespace } = await import(
          pathToFileURL(join(sdk, "..", "pi-mcp", "dist", "index.js"))
        );
        const selected = new Map();
        const connect = createMcpExtension({
          loadConfig() {
            const config = loadMcpConfig({
              agentDir,
              cwd,
              projectTrusted: false,
            });
            // Underscores are valid in both server and tool identifiers.
            // Never launch two possible recipients for an ambiguous name.
            const servers = new Set();
            selected.clear();
            for (const name of mcp) {
              const matches = config.servers.filter((s) =>
                name.startsWith(mcpNamespace(s.name) + "__"),
              );
              if (matches.length === 1) {
                servers.add(matches[0]);
                selected.set(name, mcpNamespace(matches[0].name));
              }
            }
            return { ...config, servers: [...servers] };
          },
        });
        // Start the selected MCP connections once, after dispatch authorization
        // and before Pi snapshots tools for the first request. Interactive
        // extensions still start only after the user entry is durable.
        // The built-in integration reports file paths and transport errors,
        // including notifications that settle after the UI channel is bound.
        const context = (ctx) =>
          Object.create(ctx, {
            ui: {
              value: {
                notify: () =>
                  ctx.ui.notify(
                    "Check MCP on the host with pi mcp list.",
                    "warning",
                  ),
              },
            },
          });
        let start;
        await connect({
          ...pi,
          // Only the operator's global MCP file can select a process or URL.
          // Extension registrations, including late ones, have no such grant.
          getMcpServers: () => [],
          registerTool(definition) {
            if (
              !selected.has(definition.name) ||
              selected.get(definition.name) !== definition.namespace?.name
            )
              return;
            const active =
              !definition.exposure || definition.exposure === "direct";
            pi.registerTool(
              wrap(active ? definition : { ...definition, exposure: "hidden" }),
            );
          },
          on(type, handler) {
            if (type === "session_start") {
              start = handler;
              return;
            }
            if (type === "before_agent_start")
              return pi.on(type, async (event, original) => {
                const ctx = context(original);
                if (start) {
                  await start(
                    { type: "session_start", reason: "startup" },
                    ctx,
                  );
                  start = undefined;
                }
                return handler(event, ctx);
              });
            return pi.on(type, (event, ctx) => handler(event, context(ctx)));
          },
        });
      },
    });
  }
  return {
    configured: names.size > 0,
    factories,
    select(loader) {
      const selected = new Set(mcp);
      for (const extension of loader.getExtensions().extensions) {
        for (const [name, registered] of extension.tools) {
          if (
            !names.has(name) ||
            name.startsWith("mcp__") ||
            (registered.definition.exposure ?? "direct") !== "direct"
          )
            continue;
          registered.definition = wrap(registered.definition);
          selected.add(name);
        }
      }
      return [...selected];
    },
    checkCalls(session) {
      if (!names.size) return;
      const agent = session.agent;
      const before = agent.beforeToolCall;
      agent.beforeToolCall = async (context) => {
        const result = await before?.call(agent, context);
        if (result?.block) return result;
        const name = context.toolCall.name;
        if (
          names.has(name) &&
          !guarded.has(session.getToolDefinition(name)?.execute)
        ) {
          return {
            block: true,
            reason: "Host tool changed. Check the host before retrying.",
          };
        }
        return result;
      };
    },
    current(session) {
      return session
        .getActiveToolNames()
        .filter(
          (name) =>
            names.has(name) &&
            guarded.has(session.getToolDefinition(name)?.execute),
        );
    },
  };
}
