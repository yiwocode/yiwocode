// This process has no authority to run a workspace action. One private
// connection represents one call and receives only its own result.
import { createConnection } from "node:net";
import { openSync, closeSync } from "node:fs";
import { createInterface as toolLines } from "node:readline";

async function invokeTool(directory, name, args, signal, limit = 16384) {
  signal?.throwIfAborted();
  const body = JSON.stringify({ name, args }) + "\n";
  if (Buffer.byteLength(body) > limit)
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
