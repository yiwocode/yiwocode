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
    setStatus() {},
    setWidget() {},
    setTitle() {},
    notify() {},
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
