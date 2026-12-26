// This process has no authority to run a workspace action. One private
// connection represents one call and receives only its own result.
import { createConnection } from "node:net";
import { openSync, closeSync } from "node:fs";
import { createInterface as toolLines } from "node:readline";

const declarations = catalog.map(({ name, description, parameters }) => ({
  name: name.slice("mcp__yiwo__".length),
  description,
  inputSchema: parameters,
}));

async function invokeTool(directory, name, args, signal) {
  signal?.throwIfAborted();
  const body = JSON.stringify({ name, args }) + "\n";
  if (Buffer.byteLength(body) > 16384)
    throw Error("Tool input exceeds the preview limit");
  const fd = openSync(directory, "r");
  const socket = createConnection({
    path: "/proc/self/fd/" + fd + "/call",
    signal,
  });
  try {
    socket.write(body);
    const lines = toolLines({ input: socket, terminal: false });
    for await (const line of lines) return JSON.parse(line);
    throw Error("Workspace request withdrawn");
  } finally {
    socket.destroy();
    closeSync(fd);
  }
}

function sdkTools(directory) {
  if (!directory) return [];
  return declarations.map(({ name, description, inputSchema }) => ({
    name: "workspace_" + name,
    label: name,
    description,
    parameters: inputSchema,
    async execute(_id, args, signal) {
      const result = await invokeTool(directory, name, args, signal);
      if (result.isError) throw Error(result.content[0].text);
      return result;
    },
  }));
}
