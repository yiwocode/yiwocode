import { pathOf } from "./workspace";
import {
  Failure,
  current,
  id,
  record,
  request,
  text,
  type Identity,
} from "./api";
import { check, rows, sequence, type Snapshot, type Choices } from "./sessions";

export type Target = Choices["profiles"][number] & { effort?: string };
export type Draft = {
  mode: "Summary" | "Empty" | "Full";
  summary: string;
  references: string;
  selection: string[];
  first: string;
};
export const blank: Draft = {
  mode: "Summary",
  summary: "",
  references: "",
  selection: [],
  first: "",
};
type Context = { user: Identity; room: Snapshot; signal: AbortSignal };
export function validReferences(paths: string[]) {
  try {
    return (
      paths.length <= 8 &&
      new Set(paths).size === paths.length &&
      paths.every((path) => !!path.trim() && pathOf(path) === path)
    );
  } catch {
    return false;
  }
}
export function fields(draft: Draft) {
  const { mode, first, summary, references, selection } = draft;
  const paths = references ? references.split("\n") : [];
  check(!first || first.trim());
  if (mode === "Summary")
    check((!summary || summary.trim()) && validReferences(paths));
  if (mode === "Full")
    check(
      selection.length > 0 &&
        selection.length <= 20 &&
        new Set(selection).size === selection.length,
    );
  return {
    mode,
    ...(first ? { firstMessage: first } : {}),
    ...(mode === "Summary" && summary ? { summary } : {}),
    ...(mode === "Summary" && paths.length ? { references: paths } : {}),
    ...(mode === "Full" ? { selection } : {}),
  };
}

function strings(value: unknown) {
  check(Array.isArray(value));
  return value.map(text);
}
function hash(value: unknown) {
  const s = text(value);
  check(/^[a-f0-9]{64}$/.test(s));
  return s;
}
function same(left: unknown, right: unknown) {
  check(JSON.stringify(left) === JSON.stringify(right));
}
function only(data: Record<string, unknown>, keys: string[]) {
  check(Object.keys(data).every((k) => keys.includes(k)));
}

// Validate every outbound field, including the chosen order. Extra content
// or any unreviewable attachment must prevent confirmation.
function outbound(value: unknown, draft: Draft, room: Snapshot) {
  const data = record(value),
    input = fields(draft);
  check(data.mode === draft.mode && data.firstMessage === input.firstMessage);
  const allowed = ["mode", "firstMessage"];
  if (draft.mode === "Summary") {
    allowed.push("summary", "references");
    check(
      text(data.summary).trim() &&
        (!draft.summary || draft.summary === data.summary),
    );
    const paths = rows(data.references).map((item) => {
      only(item, ["path", "bytes", "digest"]);
      hash(item.digest);
      sequence(item.bytes);
      return text(item.path);
    });
    same(paths, input.references ?? []);
  } else if (draft.mode === "Full") {
    allowed.push("messages");
    const selected = rows(data.messages).map((item) => {
      only(item, ["itemId", "text", "role", "attachments"]);
      const known = room.messages.find((m) => m.itemId === item.itemId);
      check(
        known &&
          !known.open &&
          known.text === item.text &&
          known.role === item.role,
      );
      same(item.attachments, []);
      return known.itemId;
    });
    same(selected, draft.selection);
  }
  only(data, allowed);
  return data;
}

const path = (room: Snapshot) => "sessions/" + id(room.sid) + "/handoffs";

export async function reserve(
  { user, room, signal }: Context,
  target: Target,
  draft: Draft,
) {
  check(!room.handoff && !room.active && !room.shared && !room.archived);
  const p = await request(
    path(room),
    user,
    {
      targetProfileId: target.id,
      ...(target.effort
        ? {
            targetModel: target.model,
            targetEffort: target.effort,
            targetProfileRevision: target.revision,
          }
        : {}),
      ...fields(draft),
    },
    crypto.randomUUID(),
    { editRevision: room.revision, method: "POST" },
    signal,
  );
  const revision = sequence(p.revision);
  const expires = Date.parse(text(p.expiresAt));
  check(
    p.state === "previewed" &&
      revision === room.revision + 1 &&
      Number.isFinite(expires) &&
      expires > Date.now(),
  );
  check(
    p.sessionId === room.sid &&
      p.sourceBindingId === room.bindingId &&
      p.sourceThroughSeq === room.through &&
      p.sourceProfileId === room.profile &&
      p.sourceProfileRevision === room.profileRevision &&
      p.targetProfileId === target.id &&
      (target.effort
        ? p.targetIdentity === target.name &&
          p.targetEffort === target.effort &&
          p.sourceModel === room.native?.model
        : p.targetIdentity === "Mock / " + target.id + "@" + target.revision) &&
      p.targetProfileRevision === target.revision &&
      p.targetModel === target.model &&
      p.newContext === true &&
      p.targetAccount === null,
  );
  const transfer = outbound(p.transfer, draft, room);
  const size = sequence(p.transferBytes);
  check(
    new TextEncoder().encode(JSON.stringify(transfer)).length === size &&
      size <= sequence(p.capacityBytes),
  );
  const permissions = record(p.permissions);
  check(
    permissions.source === "ownerExecute" &&
      permissions.target === "ownerExecute" &&
      permissions.inheritGrants === false &&
      permissions.inheritApprovals === false,
  );
  check(
    p.estimatedTokens === null &&
      p.estimatedCost === null &&
      p.queueDisposition === "keepSource",
  );
  const held = strings(p.heldEntryIds);
  same(
    held,
    room.controls.queue.map((q) => q.entryId),
  );
  same(p.queueEntryIds, held);
  const risks = strings(p.risks);
  check(risks.includes("workspaceVisible") && risks.includes("contextLoss"));
  const previous =
    p.previousCoverage === null ? null : sequence(p.previousCoverage);
  const missing = strings(p.missingTurnIds).map(id);
  check(
    (previous === null ? missing.length === 0 : previous <= room.through) &&
      missing.length <= 4096 &&
      new Set(missing).size === missing.length,
  );
  hash(p.digest);
  return {
    revision,
    expires,
    handle: hash(p.previewId),
    original: JSON.stringify(p),
    transfer,
    size,
    capacity: sequence(p.capacityBytes),
    target,
    sourceModel: text(p.sourceModel),
    identity: text(p.targetIdentity),
    sourceTools: strings(p.sourceTools),
    targetTools: strings(p.targetTools),
    changes: strings(p.capabilityChanges),
    risks,
    held,
    previous,
    missing,
  };
}
export type Preview = Awaited<ReturnType<typeof reserve>>;
export async function cancel({ user, room, signal }: Context, p: Preview) {
  const reply = await request(
    path(room) + "/" + p.handle,
    user,
    null,
    crypto.randomUUID(),
    { editRevision: p.revision, method: "DELETE", returnsBody: true },
    signal,
  );
  check(reply.state === "cancelled" && reply.revision === p.revision + 1);
}
export async function verify({ user, room, signal }: Context, p: Preview) {
  if (Date.now() >= p.expires || p.revision !== room.revision)
    throw new Failure(410);
  const reply = await request(
    path(room) + "/" + p.handle + "/verify",
    user,
    null,
    crypto.randomUUID(),
    { editRevision: p.revision, method: "POST" },
    signal,
  );
  check(p.original === JSON.stringify(reply));
  if (Date.now() >= p.expires) throw new Failure(410);
}
function acknowledgement(
  ack: Record<string, unknown>,
  key: string,
  p: Preview,
) {
  check(
    ack.kind === "ack" &&
      ack.version === 1 &&
      ack.status === "accepted" &&
      ack.requestId === key &&
      ack.revision === p.revision + 1 &&
      ack.turnId === undefined &&
      ack.entryId === undefined,
  );
  return id(ack.handoffAttemptId);
}

export async function confirm(
  { user, room, signal }: Context,
  p: Preview,
  key: string,
) {
  const route = "sessions/" + id(room.sid) + "/commands";
  let accepted: string | undefined;
  try {
    const ack = await request(
      route,
      user,
      {
        kind: "command",
        version: 1,
        id: key,
        sessionId: room.sid,
        type: "handoff.confirm",
        expectedRevision: p.revision,
        payload: { previewId: p.handle },
      },
      undefined,
      undefined,
      signal,
    );
    accepted = acknowledgement(ack, key, p);
  } catch (error) {
    signal.throwIfAborted();
    // Only a command error envelope correlated to this request proves expiry.
    // An uncorrelated 410 still needs the original receipt check.
    if (error instanceof Failure && error.status >= 400 && error.status < 500) {
      if (error.status !== 410) throw error;
      if (error.code === "PREVIEW_EXPIRED") return "expired";
    }
    // Lost or malformed reply. Check the original request, never resubmit.
  }
  await current(user);
  signal.throwIfAborted();
  let receipt: Record<string, unknown>;
  try {
    receipt = await request(
      route + "/" + key,
      user,
      undefined,
      undefined,
      undefined,
      signal,
    );
  } catch (error) {
    signal.throwIfAborted();
    if (error instanceof Failure && [401, 403].includes(error.status))
      throw error;
    return "unknown";
  }
  const attempt = acknowledgement(record(receipt.ack), key, p);
  check(!accepted || attempt === accepted);
  const actual = record(receipt.attempt);
  check(actual.turnId === undefined && actual.entryId === undefined);
  check(
    receipt.operation === "handoff.confirm" &&
      actual.operation === receipt.operation &&
      actual.bindingId === room.bindingId &&
      actual.attemptId === attempt &&
      actual.state === receipt.state,
  );
  const outcome = receipt.state;
  check(
    outcome === "completed" ||
      outcome === "failed" ||
      outcome === "unknown" ||
      outcome === "closed",
  );
  return outcome;
}

// Reconcile only the observed attempt. Lost responses permit a receipt read, never another command.
export async function closeUnknown(
  { user, room, signal }: Context,
  key: string,
) {
  const hold = room.handoff;
  check(hold?.state === "unknown" && hold.attempt);
  const attempt = id(hold.attempt);
  const route = "sessions/" + id(room.sid) + "/commands";
  try {
    await request(
      route,
      user,
      {
        kind: "command",
        version: 1,
        id: key,
        sessionId: room.sid,
        type: "dispatch.resolve",
        expectedRevision: room.revision,
        payload: {
          attemptId: attempt,
          decision: "closeWithoutRetry",
          acknowledgeRisk: true,
        },
      },
      undefined,
      undefined,
      signal,
    );
  } catch (e) {
    signal.throwIfAborted();
    if (e instanceof Failure && e.status >= 400 && e.status < 500) throw e;
  }
  const result = await request(
    route + "/" + key,
    user,
    undefined,
    undefined,
    undefined,
    signal,
  );
  const ack = record(result.ack),
    actual = record(result.attempt);
  check(
    result.operation === "dispatch.resolve" &&
      result.state === "closed" &&
      ack.handoffAttemptId === attempt &&
      ack.requestId === key &&
      ack.status === "accepted" &&
      ack.version === 1 &&
      ack.kind === "ack" &&
      ack.revision === room.revision + 1 &&
      actual.attemptId === attempt &&
      actual.bindingId === room.bindingId &&
      actual.operation === "handoff.confirm" &&
      actual.state === "closed",
  );
}
