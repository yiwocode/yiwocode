const declarations = catalog.map(({ name, description, parameters }) => ({
  name: name.slice("mcp__yiwo__".length),
  description,
  inputSchema: parameters,
}));

// Only this fixed set is exposed to the native RPi MCP client.
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";
const directory = dirname(fileURLToPath(import.meta.url));
const lines = toolLines({ input: process.stdin, terminal: false });
const pending = new Map();
function reply(id, message) {
  process.stdout.write(
    JSON.stringify({ jsonrpc: "2.0", id, ...message }) + "\n",
  );
}
async function handle({ id, method, params }) {
  if (method === "notifications/cancelled") {
    pending.get(params.requestId)?.abort();
    return;
  }
  if (id == null) return;
  if (method === "initialize")
    return reply(id, {
      result: {
        protocolVersion: "2025-06-18",
        capabilities: { tools: {} },
        serverInfo: { name: "yiwo", version: "1.0.0" },
      },
    });
  if (method === "tools/list")
    return reply(id, { result: { tools: declarations } });
  if (method === "ping") return reply(id, { result: {} });
  if (
    method !== "tools/call" ||
    !declarations.some((t) => t.name === params?.name)
  )
    return reply(id, {
      error: { code: -32601, message: "Unsupported method" },
    });
  if (pending.has(id) || pending.size >= 16) process.exit(1);
  const controller = new AbortController();
  pending.set(id, controller);
  try {
    const result = await invokeTool(
      directory,
      params.name,
      params.arguments,
      controller.signal,
    );
    reply(id, { result });
  } catch {
    reply(id, {
      error: { code: -32603, message: "Workspace request withdrawn" },
    });
  } finally {
    pending.delete(id);
  }
}
for await (const line of lines) {
  if (Buffer.byteLength(line) > 131072) process.exit(1);
  handle(JSON.parse(line)).catch(() => process.exit(1));
}
for (const controller of pending.values()) controller.abort();
