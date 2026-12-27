import { Failure, id, request, text, type Identity } from "./api";
import type { Snapshot } from "./sessions";

export async function downloadBranch(
  user: Identity,
  state: Snapshot,
  format: "html" | "jsonl",
  signal: AbortSignal,
) {
  const sid = id(state.sid);
  const reply = await request(
    `sessions/${sid}/export`,
    user,
    { bindingId: state.bindingId, expectedRevision: state.revision, format },
    undefined,
    undefined,
    signal,
  );
  signal.throwIfAborted();
  const encoded = text(reply.content);
  if (
    reply.sessionId !== sid ||
    reply.bindingId !== state.bindingId ||
    reply.revision !== state.revision ||
    reply.format !== format ||
    encoded.length > 4 * 1024 * 1024
  )
    throw new Failure(0);
  const bytes = Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0));
  if (!bytes.length || bytes.length > 3 * 1024 * 1024 - 1024)
    throw new Failure(0);
  // Never open native HTML in the service origin.
  const url = URL.createObjectURL(
    new Blob([bytes], { type: "application/octet-stream" }),
  );
  try {
    const link = document.createElement("a");
    link.href = url;
    link.download = `yiwo-${sid.slice(0, 8)}.${format}`;
    link.click();
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  }
}
