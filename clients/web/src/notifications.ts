import { phase, type Entry } from "./navigation";
import { current, id, record, request, text, type Identity } from "./api";
import { check, rows, sequence, snapshot, type Snapshot } from "./sessions";

const kinds = [
  "success",
  "failure",
  "approval",
  "input",
  "service",
  "auth",
] as const;
type Kind = (typeof kinds)[number];
export type Alert = {
  id: string;
  kind: Kind;
  read: boolean;
  at: number;
  target: { sid: string; seq: number; revision: number } | null;
};
export type InboxPage = { items: Alert[]; next: string | null };

export function parseInbox(data: Record<string, unknown>): InboxPage {
  check(Array.isArray(data.items) && data.items.length <= 50);
  const items = rows(data.items).map((raw): Alert => {
    const kind = kinds.find((k) => k === raw.kind);
    const at = sequence(raw.recordedAt) * 1000;
    check(kind && typeof raw.read === "boolean" && at <= 8.64e15);
    const target =
      kind === "auth"
        ? null
        : {
            sid: id(raw.sessionId),
            seq: sequence(raw.seq),
            revision: sequence(raw.revision),
          };
    if (target) check(target.seq > 0 && target.revision > 0);
    else
      check(
        raw.sessionId === undefined &&
          raw.seq === undefined &&
          raw.revision === undefined,
      );
    return { id: id(raw.id), kind, at, read: raw.read, target };
  });
  const next = data.nextCursor === null ? null : id(data.nextCursor);
  check(!next || (items.length === 50 && items.at(-1)?.id === next));
  check(new Set(items.map((i) => i.id)).size === items.length);
  return { items, next };
}

export async function list(
  user: Identity,
  cursor: string | null,
  signal: AbortSignal,
) {
  const path = "notifications" + (cursor ? "?cursor=" + id(cursor) : "");
  const page = parseInbox(
    await request(path, user, undefined, undefined, undefined, signal),
  );
  signal.throwIfAborted();
  return page;
}

export async function mark(
  user: Identity,
  item: Alert,
  signal: AbortSignal,
  through = false,
) {
  const reply = await request(
    "notifications/" + id(item.id) + (through ? "/read-through" : "/read"),
    user,
    null,
    crypto.randomUUID(),
    undefined,
    signal,
  );
  check(
    (through ? reply.through : reply.id) === item.id && reply.read === true,
  );
}

export function matchesPrompt(
  item: Alert,
  room: Snapshot,
  event: Record<string, unknown>,
) {
  const target = item.target;
  check(
    target &&
      target.sid === room.sid &&
      event.version === 1 &&
      event.kind === "event" &&
      event.sessionId === target.sid &&
      event.seq === target.seq,
  );
  if (event.type === "event.redacted") return false;
  const data = record(event.payload);
  check(
    event.type === item.kind + ".requested" &&
      data.revision === target.revision,
  );
  const active =
    item.kind === "approval" ? room.controls.approval : room.controls.input?.id;
  return (
    !room.archived &&
    !!active &&
    active === text(data[item.kind + "Id"]) &&
    event.turnId === room.active?.turnId &&
    room.revision >= target.revision
  );
}

// The same session can be waiting on a different prompt by the time an
// alert is opened. Never turn the original notification into a command.
export async function destination(
  user: Identity,
  item: Alert,
  signal: AbortSignal,
) {
  check(item.target);
  const { sid, seq, revision } = item.target;
  const room = await snapshot(user, sid);
  signal.throwIfAborted();
  check(room.through >= seq && room.revision >= revision);
  let live = true;
  if (item.kind === "input" || item.kind === "approval") {
    const path =
      "sessions/" +
      sid +
      "/events?epoch=" +
      encodeURIComponent(room.epoch) +
      "&afterSeq=" +
      (seq - 1) +
      "&limit=1";
    const data = await request(
      path,
      user,
      undefined,
      undefined,
      undefined,
      signal,
    );
    check(
      data.serverId === user.serverId &&
        data.sessionId === sid &&
        data.epoch === room.epoch &&
        data.throughSeq === seq,
    );
    const events = rows(data.items);
    check(events.length === 1 && events[0]);
    live =
      sequence(data.highSeq) === room.through &&
      matchesPrompt(item, room, events[0]);
  }
  await current(user);
  signal.throwIfAborted();
  return live ? room : null;
}

export function pendingItems(entries: Entry[], unread: Alert[]) {
  // Keep the newest historical notice per session. Independent account
  // notices and the full activity stream retain their individual identities.
  const counts = new Map<string, number>();
  const alerts = unread.filter((item) => {
    if (!item.target) return true;
    const sid = item.target.sid;
    const count = counts.get(sid) ?? 0;
    counts.set(sid, count + 1);
    return !count;
  });
  const sessions = entries.filter(
    (e) =>
      !counts.has(e.session.id) &&
      (phase(e.session.activity) === "requests" ||
        e.unread ||
        e.session.activity === "unknown"),
  );
  return { alerts, sessions, counts };
}
