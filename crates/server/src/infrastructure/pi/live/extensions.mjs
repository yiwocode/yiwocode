// Pi's RPC mode has a separate UI channel. The server owns the decision
// deadline, actor and lease. No platform grant is inferred from a response.
function extensionUI() {
  let dialog;
  let cancelled = false;
  const question = (method, fields, opts) => {
    const negative = method === "confirm" ? false : undefined;
    if (cancelled || opts?.signal?.aborted) return Promise.resolve(negative);
    if (dialog) throw Error("Pi is already awaiting a reply");
    const id = crypto.randomUUID();
    return new Promise((resolve) => {
      const stop = () => {
        if (dialog?.id === id) {
          send("withdrawn");
          dialog.resolve(negative);
        }
      };
      dialog = {
        id,
        method,
        negative,
        resolve(value) {
          opts?.signal?.removeEventListener("abort", stop);
          dialog = undefined;
          resolve(value);
        },
      };
      opts?.signal?.addEventListener("abort", stop, { once: true });
      const unsupported = opts?.secret || opts?.isSecret || opts?.password;
      const request = unsupported
        ? { type: "extension_ui_request", method: "unsupported", id }
        : { type: "extension_ui_request", method, id, ...fields, timeout: opts?.timeout };
      send("extension", { request });
    });
  };
  // Keep passive observations separate from questions, including while
  // a dialog is open. A component factory never crosses the process boundary.
  // Leave the rest of the process output budget for questions and replies.
  let remaining = 256 * 1024;
  let frames = 512;
  const display = (method, fields) => {
    if (cancelled || remaining === 0) return;
    try {
      const request = { type: "extension_ui_request", method, id: crypto.randomUUID() };
      let available = Math.min(remaining, 48 * 1024);
      const text = (value) => {
        if (typeof value !== "string" || (available -= value.length) < 0 || !value.isWellFormed())
          throw Error("Invalid display text");
        return value;
      };
      for (const [key, value] of Object.entries(fields)) {
        if (value === undefined) continue;
        if (key === "widgetLines") {
          if (value.length > 256) throw Error("Too many widget lines");
          request[key] = Array.from(value, text);
        } else request[key] = text(value);
      }
      const bytes = Buffer.byteLength(JSON.stringify(request)) + 32;
      if (frames > 0 && bytes < remaining && bytes <= 64 * 1024) {
        remaining -= bytes;
        frames--;
        send("display", { request });
        return;
      }
    } catch {
      // Malformed passive data never becomes a question or a diagnostic.
    }
    remaining = 0;
    send("display_closed");
  };
  const uiContext = {
    select: (title, options, opts) => question("select", { title, options }, opts),
    confirm: (title, message, opts) => question("confirm", { title, message }, opts),
    input: (title, placeholder, opts) => question("input", { title, placeholder }, opts),
    editor: (title, prefill) => question("editor", { title, prefill }),
    // RPC does not provide a terminal surface or raw key input.
    onTerminalInput: () => () => {},
    setFooter() {},
    setHeader() {},
    setWorkingMessage() {},
    setWorkingVisible() {},
    setWorkingIndicator() {},
    setHiddenThinkingLabel() {},
    setStatus(statusKey, statusText) {
      display("setStatus", { statusKey, statusText });
    },
    setWidget(widgetKey, lines, options) {
      const widgetLines = Array.isArray(lines) ? lines : undefined;
      display("setWidget", { widgetKey, widgetLines, widgetPlacement: options?.placement });
    },
    setTitle(title) {
      display("setTitle", { title });
    },
    notify(message, notifyType) {
      display("notify", { message, notifyType });
    },
    // Match the one-way RPC contract. A private draft is never read back.
    setEditorText(text) { display("set_editor_text", { text }); },
    pasteToEditor(text) { display("set_editor_text", { text }); },
    getEditorText: () => "",
    custom: () => question("unsupported", {}),
  };
  return {
    uiContext,
    cancel() {
      cancelled = true;
      dialog?.resolve(dialog.negative);
    },
    answer({ key, response }) {
      if (cancelled) return;
      if (!dialog || response.type !== "extension_ui_response" || response.id !== dialog.id) fail();
      const value = dialog.method === "confirm" ? response.confirmed : response.value;
      if (typeof value !== (dialog.method === "confirm" ? "boolean" : "string")) fail();
      dialog.resolve(value);
      send("answered", { key });
    },
  };
}

// Discovery executes installed host factories only on this explicit turn.
// Pin the resolved native invocation (including Pi's conflict suffix) across
// the approval and never let an absent command fall through to inference.
async function runExtension(start) {
  const {command, turn, generation} = start;
  if (start.type !== "extension" || !turn || !Number.isSafeInteger(generation) ||
      typeof command !== "string" || command.trim() !== command ||
      Buffer.byteLength(command) > 4096 || /[\p{Cc}\p{Bidi_Control}\u2028\u2029]/u.test(command)) fail();
  const file = sessionManager.getSessionFile();
  if (!file || (history && digest(file) !== history)) fail();
  const before = sessionManager.getEntries().length;
  const ui = extensionUI();
  let done = false, stopped = false;
  send("extension_started");
  const controller = new AbortController();
  async function control() {
    while (!done) {
      const op = await read();
      if (done) return;
      if (op.turn !== turn || op.generation !== generation) fail();
      if (op.type === "answer") ui.answer(op);
      else if (op.type === "abort") {
        stopped = true;
        ui.cancel();
        controller.abort();
        return;
      } else fail();
    }
  }
  control().catch(() => { if (!done) fail(); });
  const runner = session.extensionRunner;
  const commands = runner.getRegisteredCommands().filter(c =>
    /^[a-zA-Z0-9._:-]{1,128}$/.test(c.invocationName));
  const registered = item => {
    const owner = resourceLoader.getExtensions().extensions.find(e =>
      e.commands.get(item.name)?.handler === item.handler && e.sourceInfo === item.sourceInfo);
    if (!owner) fail();
    const label = owner.path.split(/[\\/]/).pop();
    const tag = createHash("sha256").update(owner.path).digest("hex").slice(0,12);
    return (/^[a-zA-Z0-9._-]{1,80}$/.test(label) ? label : "host") + " #" + tag;
  };
  let reason = "error";
  if (command === "list") {
    const rows = commands.map(c => "/" + c.invocationName + " · " + registered(c));
    const text = rows.join("\n") || "No host commands. Check installed Pi extensions, then run /extension list.";
    send("text", {text:Buffer.byteLength(text) <= 65536 ? text : "Too many commands. Check enabled Pi extensions."});
    reason = "extension";
  } else {
    const [name] = command.split(" ", 1);
    const item = commands.find(c => "/" + c.invocationName === name);
    if (!item) send("text", {text:"Command unavailable. Run /extension list and check the exact name."});
    else {
      const source = registered(item);
      try {
        await approvedHostCall(workspace, "extension", {command, source}, controller.signal, async () => {
          await session.bindExtensions({ mode:"rpc", uiContext:ui.uiContext, onError:fail });
          const current = runner.getCommand(item.invocationName);
          if (stopped || current?.handler !== item.handler || registered(current) !== source ||
              (history && digest(file) !== history)) throw Error("Command changed");
          await current.handler(command.slice(name.length + 1), runner.createCommandContext());
          await runner.emit({type:"session_shutdown", reason:"quit"});
          return {isError:stopped};
        });
        reason = "extension";
      } catch (error) {
        // A direct denial already has an authoritative permission receipt.
        if (!stopped && !(error instanceof HostDenied))
          send("text", {text:"Command failed. Check host effects before retrying."});
      }
    }
  }
  done = true;
  ui.cancel();
  if (!session.isIdle) fail();
  const hash = sealLocal(file);
  if (!stopped && reason === "extension" && command !== "list") {
    // Only new messages marked for display. Never expose details, a hidden
    // message or a renderer supplied by the extension.
    const messages = sessionManager.getEntries().slice(before)
      .filter(e => e.type === "custom_message" && e.display === true)
      .map(e => typeof e.content === "string" ? e.content :
        Array.isArray(e.content) ? e.content.filter(b => b?.type === "text" &&
          typeof b.text === "string").map(b => b.text).join("") : "")
      .filter(s => s.trim() && !s.includes("\0"));
    if (messages.length) {
      const text = messages.join("\n");
      send("text",{text:Buffer.byteLength(text) <= 65536 ? text :
        "Extension output exceeds the display limit. Check the host."});
    }
  }
  session.dispose();
  send("end",{reason:stopped ? "aborted" : reason,hash});
  process.stdin.destroy();
}
