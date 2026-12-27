// Build a detached branch from an allowlist. Raw native headers, paths,
// internal correlations, system entries, tools and thinking never enter it.
function visibleBranch(source) {
  const clean = SessionManager.inMemory("/");
  let count = 0;
  for (const entry of source.getBranch()) {
    if (entry.type !== "message") continue;
    const { role, content, timestamp, stopReason, yiwo } = entry.message;
    if (!(role === "user" && yiwo) && !(role === "assistant" && stopReason === "stop")) continue;
    const visible = content.filter(b => b.type === "text" && typeof b.text === "string")
      .map(b => ({type: "text", text: b.text}));
    if (!visible.length || !Number.isSafeInteger(timestamp)) continue;
    const item = {role, content: visible, timestamp};
    if (role === "assistant") Object.assign(item, {
      stopReason, provider: entry.message.provider, model: entry.message.model, api: entry.message.api,
    });
    clean.appendMessage(item);
    count++;
  }
  return count ? clean : undefined;
}

async function exportConversation(source, target, format, folder) {
  if (!["html", "jsonl"].includes(format) || readdirSync(folder).length) fail();
  const clean = visibleBranch(source) ?? fail();
  const path = join(folder, "conversation.jsonl");
  const { session } = await previewSession(target, clean);
  try {
    if (session.exportToJsonl(path) !== path) fail();
  } finally {
    session.dispose();
  }
  if (format === "html") {
    const manager = SessionManager.open(path, folder);
    const { session } = await previewSession(target, manager);
    const file = join(folder, "conversation.html");
    try {
      if (await session.exportToHtml(file) !== file) fail();
      // Allow the SDK's standalone viewer, but never load remote content
      // (including Markdown images) when a downloaded file is opened.
      const html = readFileSync(file, "utf8");
      if (!html.includes("<head>")) fail();
      const policy = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'";
      writeFileSync(file, html.replace("<head>", `<head><meta http-equiv="Content-Security-Policy" content="${policy}">`));
    } finally {
      session.dispose();
    }
  }
}

// A draft for the owner, never a published bug report. Use only the same
// visible copy as a text export. The sealed session remains untouched.
async function draftReport(start, original) {
  const file = original.getSessionFile();
  const {hint, generation, turn} = start;
  if (start.type !== "report" || !turn || !Number.isSafeInteger(generation) ||
      !hint || typeof hint !== "string" || hint.trim() !== hint ||
      Buffer.byteLength(hint) > 4096 || /[\p{Cc}\p{Bidi_Control}\u2028\u2029]/u.test(hint) ||
      digest(file) !== history || expected(original) !== history) fail();
  send("started", {entry:original.getLeafId()});
  const controller = new AbortController();
  let done = false, text;
  read().then(command => {
    if (done) return;
    if (command.type !== "abort" || command.turn !== turn || command.generation !== generation) fail();
    controller.abort();
  }).catch(() => {if (!done) fail();});
  try {
    text = await session.summarizeForBugReport({hint, signal:controller.signal});
  } catch {
    // Native diagnostics can include provider data. Return a bounded failure.
  }
  done = true;
  if (digest(file) !== history || expected(original) !== history) fail();
  const complete = !controller.signal.aborted && typeof text === "string" &&
    text.trim() && !text.includes("\0") && Buffer.byteLength(text) <= 65536;
  if (complete) send("text",{text});
  session.dispose();
  send("end", {reason:complete ? "reported" : controller.signal.aborted ? "aborted" : "error", hash:history});
  process.stdin.destroy();
}
