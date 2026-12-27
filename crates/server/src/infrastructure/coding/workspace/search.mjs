// Imported only in the read-only search sandbox. No host home or login is mounted.
import { lstatSync, readFileSync } from "node:fs";

try {
  const { tool, ...args } = JSON.parse(readFileSync(0, "utf8"));
  const core = "/opt/node_modules/@earendil-works/pi-coding-agent/dist/core/tools/";
  const cwd = "/work";
  // The server accepts only nonempty relative components or the root.
  // Check the approved root again inside the isolated mount before the SDK
  // resolves candidates. Never follow links in the search argument.
  let path = cwd;
  if (args.path !== ".") {
    for (const name of args.path.split("/")) {
      path += "/" + name;
      const stat = lstatSync(path);
      if (!stat.isFile() && !stat.isDirectory()) throw Error();
    }
  }
  args.path = path;
  let definition;
  switch (tool) {
    case "ls":
      definition = (await import(core + "ls.js")).createLsToolDefinition(cwd);
      break;
    case "find":
      definition = (await import(core + "find.js")).createFindToolDefinition(cwd);
      break;
    case "grep":
      definition = (await import(core + "grep.js")).createGrepToolDefinition(cwd);
      break;
    default:
      throw Error();
  }
  const result = await definition.execute("search", args);
  if (result.isError || !result.content.every(c => c.type === "text")) throw Error();
  process.stdout.write(result.content.map(c => c.text).join("\n"));
} catch {
  process.exitCode = 1;
}
