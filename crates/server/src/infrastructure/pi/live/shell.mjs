// A direct native command uses the same single-use workspace approval as
// an agent tool. No model, extension or local shell fallback participates.
async function runShell(start) {
  const { command, turn, generation } = start;
  if (start.type !== "shell" || !turn || !Number.isSafeInteger(generation) ||
      typeof command !== "string" || command.trim() !== command || !command ||
      Buffer.byteLength(command) > 4096 || /[\p{Cc}\p{Bidi_Control}\u2028\u2029]/u.test(command)) fail();
  const file = sessionManager.getSessionFile();
  if (!file || (history && digest(file) !== history)) fail();
  const prior = sessionManager.getLeafId();
  let denied = false, stopped = false, done = false, invoked = false;
  const operations = {
    async exec(value, root, { onData, signal }) {
      if (invoked || value !== command || root !== cwd || !signal) fail();
      invoked = true;
      let reply;
      try {
        reply = await invokeTool(workspace, "bash", {command}, signal);
      } catch (error) {
        // Stopping the sandbox can close its socket before stdin delivers
        // the matching cancellation. A disconnect alone proves nothing.
        if (!signal.aborted) await new Promise(resolve => {
          const timer = setTimeout(fail, 1000);
          signal.addEventListener("abort", () => { clearTimeout(timer); resolve(); }, {once:true});
        });
        throw error;
      }
      if (reply.isError) {
        denied = true;
        throw Error("Workspace declined the command");
      }
      if (!Number.isInteger(reply.exitCode) || typeof reply.data !== "string") fail();
      onData(Buffer.from(reply.data));
      return {exitCode:reply.exitCode};
    },
  };
  send("shell_started");
  const run = session.executeBash(command, undefined, { operations, excludeFromContext:true });
  read().then(input => {
    if (done) return;
    if (input.type !== "abort" || input.turn !== turn || input.generation !== generation) fail();
    stopped = true;
    session.abortBash();
  }, () => { if (!done) fail(); });
  const result = await run.catch(() => { if (!denied) fail(); });
  done = true;
  if (!invoked || session.isBashRunning || session.hasPendingBashMessages) fail();
  const leaf = sessionManager.getLeafEntry();
  if (denied) {
    if (result || sessionManager.getLeafId() !== prior) fail();
  } else if (leaf?.type !== "message" || leaf.parentId !== prior ||
      leaf.message.role !== "bashExecution" || leaf.message.command !== command ||
      !leaf.message.excludeFromContext || result.fullOutputPath ||
      leaf.message.output !== result.output || leaf.message.exitCode !== result.exitCode ||
      result.cancelled !== stopped) fail();
  const hash = sealLocal(file);
  session.dispose();
  send("end", {reason: stopped ? "aborted" : result?.exitCode === 0 ? "shell" : "error", hash});
  process.stdin.destroy();
}

function sealLocal(file) {
  // Pi defers creation until the first conversation message. A shell-only
  // first turn still needs a durable session ID and a verifiable receipt.
  if (!history) {
    const bytes = [sessionManager.getHeader(), ...sessionManager.getEntries()]
      .map(e => JSON.stringify(e) + "\n").join("");
    writeFileSync(file, bytes, {flag:"wx",mode:0o600});
  }
  const hash = digest(file);
  const persisted = SessionManager.open(file, directory);
  if (persisted.getSessionId() !== id || persisted.getCwd() !== cwd ||
      hash !== expected(sessionManager) || hash !== expected(persisted)) fail();
  return hash;
}
