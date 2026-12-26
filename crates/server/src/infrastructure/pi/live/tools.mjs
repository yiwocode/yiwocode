// Use Pi's own schemas, argument preparation, matching, diff generation,
// line selection and shell result handling. Only their I/O is remote.
import { relative, isAbsolute } from "node:path";

function sdkTools(directory, root) {
  if (!directory) return [];
  const images = new Map();
  const local = (file) => {
    const path = relative(root, file);
    if (!path || isAbsolute(path) || path === ".." || path.startsWith("../"))
      throw Error("Select a file in the current workspace");
    return path;
  };
  async function request(name, args, signal) {
    const reply = await invokeTool(directory, name, args, signal, 2097152);
    if (reply.isError) throw Error(reply.content[0].text);
    return reply;
  }
  async function access(file) {
    local(file);
  }
  async function readFile(file) {
    const path = local(file);
    images.delete(path);
    const { data } = await request("load", { path });
    if (typeof data !== "string") throw Error("File read failed");
    images.set(path, data);
    return Buffer.from(data);
  }
  async function writeFile(file, content) {
    const path = local(file);
    const before = images.get(path);
    images.delete(path);
    await request("save", { path, before, content });
    images.set(path, content);
  }
  return [
    createReadToolDefinition(root, { operations: { access, readFile } }),
    createEditToolDefinition(root, {
      operations: {
        access,
        async readFile(file) {
          const cached = images.get(local(file));
          return cached === undefined ? readFile(file) : Buffer.from(cached);
        },
        writeFile,
      },
    }),
    createWriteToolDefinition(root, {
      operations: {
        // The server opens every ancestor without following symlinks.
        async mkdir() {},
        writeFile,
      },
    }),
    createBashToolDefinition(root, {
      operations: {
        async exec(command, cwd, { timeout, onData, signal }) {
          if (cwd !== root) throw Error("Unrecognized working directory");
          images.clear();
          const { data, exitCode } = await request(
            "bash",
            { command, timeout },
            signal,
          );
          if (!Number.isInteger(exitCode) || typeof data !== "string")
            throw Error("Command result unavailable");
          onData(Buffer.from(data));
          return { exitCode };
        },
      },
    }),
  ];
}
