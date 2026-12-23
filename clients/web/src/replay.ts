import { historicalUsage } from "./display";
import { parseDisplay, type Display } from "./display";
import { Failure, record, request, text, type Identity } from "./api";
import {
  check,
  rows,
  sequence,
  parseSnapshot,
  source,
  type Snapshot,
} from "./sessions";

type Data = Record<string, unknown>;
export type Activity = {
  seq: number;
  timestamp: string;
  label: string;
  type: string;
  turnId: string;
  itemId: string;
  detail: string;
  refusedRequest?: string;
};
export type Timeline = Snapshot & {
  events: Activity[];
  activity: (Activity & { length: number })[];
  high: number;
};
export function initial(room: Snapshot): Timeline {
  return { ...room, events: [], activity: [], high: room.through };
}

function validTimestamp(value: string) {
  if (
    !/^\d{4}-\d{2}-\d{2}T(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d+)?(?:Z|[+-](?:[01]\d|2[0-3]):[0-5]\d)$/i.test(
      value,
    )
  )
    return false;
  // Date.parse normalizes some impossible dates. Check the written day before applying the offset.
  const day = value.slice(0, 10);
  const date = new Date(day + "T00:00:00Z");
  return (
    Number.isFinite(date.getTime()) &&
    date.toISOString().slice(0, 10) === day &&
    Number.isFinite(Date.parse(value))
  );
}

function frame(item: Data, sid: string) {
  check(item.kind === "event" && item.version === 1 && item.sessionId === sid);
  const timestamp = text(item.timestamp);
  check(validTimestamp(timestamp));
  const type = text(item.type),
    seq = sequence(item.seq),
    payload = record(item.payload);
  check(seq > 0);
  if (type === "event.redacted") {
    check(!Object.keys(payload).length);
    return {
      seq,
      timestamp,
      label: type,
      detail: "",
      type,
      payload,
      actor: "",
      requestId: "",
      turnId: "",
      itemId: "",
    };
  }
  const actor = source(item.attribution),
    turnId =
      type.startsWith("queue.") && type !== "queue.dispatched"
        ? ""
        : text(item.turnId);
  const requestId = text(item.requestId);
  const itemId =
    type.startsWith("message.") || type.startsWith("tool.")
      ? text(item.itemId)
      : "";
  let detail = "";
  switch (type) {
    case "tool.started":
      detail = text(payload.name);
      break;
    case "tool.delta":
      detail = text(payload.text);
      break;
    case "tool.completed":
      check(Number.isSafeInteger(payload.exitCode));
      detail = String(payload.exitCode);
      break;
    case "agent.spawned":
      detail = text(payload.agentId);
      break;
    case "agent.completed":
      detail = text(payload.agentId) + " " + text(payload.state);
      break;
    case "message.started":
      detail = text(payload.role);
      break;
    case "message.delta":
      text(payload.text);
      break;
    case "message.completed":
    case "tool.failed":
      break;
    case "approval.requested":
    case "approval.resolved":
    case "approval.expired":
    case "approval.invalidated":
      text(payload.approvalId);
      if (type === "approval.requested") {
        check(Array.isArray(payload.options) && payload.options.length > 0);
        for (const option of payload.options) text(option);
      }
      sequence(payload.revision);
      break;
    case "input.requested":
    case "input.resolved":
    case "input.invalidated":
      text(payload.inputId);
      if (type === "input.requested") text(payload.prompt);
      sequence(payload.revision);
      break;
    case "queue.added":
    case "queue.updated":
    case "queue.claimed":
    case "queue.cancelled":
    case "queue.blocked":
    case "queue.dispatched":
      text(payload.entryId);
      sequence(payload.revision);
      break;
    case "turn.completed":
      sequence(payload.revision);
      detail = historicalUsage(payload.usage, item.attribution, turnId);
      break;
    case "session.updated":
    case "turn.accepted":
    case "turn.started":
    case "turn.cancelling":
    case "turn.failed":
    case "turn.interrupted":
    case "dispatch.unknown":
    case "dispatch.resolved":
      sequence(payload.revision);
      break;
    default:
      throw new Failure(0);
  }
  return {
    seq,
    type,
    detail,
    payload,
    actor,
    requestId,
    turnId,
    itemId,
    timestamp,
    label: [type, detail, itemId || turnId, actor].filter(Boolean).join(" · "),
  };
}
function project(next: Timeline, event: ReturnType<typeof frame>) {
  const { type, turnId, itemId, actor, payload } = event;
  if (type === "event.redacted") return;
  // Pending entries have no active turn. Promotion is projected separately
  // through turn.accepted and the normal turn lifecycle.
  if (type.startsWith("queue.")) {
    if (type === "queue.dispatched") check(next.active?.turnId === turnId);
    const revision = sequence(payload.revision);
    check(revision >= next.revision);
    next.revision = revision;
    return;
  }
  if (
    type.startsWith("approval.") ||
    type.startsWith("input.") ||
    type === "session.updated" ||
    (type === "dispatch.resolved" &&
      (payload.operation === "turn.follow_up" ||
        payload.operation === "turn.steer"))
  ) {
    check(next.active?.turnId === turnId);
    const revision = sequence(payload.revision);
    check(revision >= next.revision);
    next.revision = revision;
    return;
  }
  if (type === "turn.accepted") {
    check(!next.active);
    next.active = { turnId, state: "accepted", source: actor };
  }
  check(next.active?.turnId === turnId);
  if (type.startsWith("turn.") || type.startsWith("dispatch.")) {
    const revision = sequence(payload.revision);
    check(revision >= next.revision);
    next.revision = revision;
    if (
      [
        "turn.completed",
        "turn.interrupted",
        "turn.failed",
        "dispatch.resolved",
      ].includes(type)
    ) {
      if (type === "turn.completed")
        check(
          next.active.source === actor && !next.messages.some((m) => m.open),
        );
      next.active = null;
      for (const m of next.messages) m.open = false;
    } else if (type !== "turn.accepted") {
      next.active.state =
        type === "turn.started"
          ? "running"
          : type === "turn.cancelling"
            ? "cancelling"
            : "unknown";
    }
  }
  if (!type.startsWith("message.")) return;
  const found = next.messages.find((m) => m.itemId === itemId);
  if (type === "message.started") {
    check(!found);
    next.messages.push({
      itemId,
      turnId,
      source: actor,
      text: "",
      role: text(payload.role),
      open: true,
    });
  } else {
    check(found?.open && found.turnId === turnId && found.source === actor);
    if (type === "message.delta") {
      found.text += text(payload.text);
      check(found.text.length <= 1048576);
    } else found.open = false;
  }
}

// A single answer can span several tools and several pages. Retain offsets
// into the authorized message body instead of a second copy of the text.
const activityLimit = 512;
function appendActivity(
  items: Timeline["activity"],
  entry: Timeline["activity"][number],
) {
  const prior = items.at(-1);
  if (
    entry.length &&
    prior?.length &&
    prior.itemId === entry.itemId &&
    prior.turnId === entry.turnId
  ) {
    items[items.length - 1] = { ...prior, length: prior.length + entry.length };
  } else items.push(entry);
}

// Validate the entire page before publishing a cursor or any visible changes.
export function applyPage(
  previous: Timeline,
  server: string,
  data: Data,
  history = false,
) {
  check(
    data.serverId === server &&
      data.sessionId === previous.sid &&
      data.epoch === previous.epoch,
  );
  const through = sequence(data.throughSeq),
    high = sequence(data.highSeq);
  const frames = rows(data.items).map((item) => frame(item, previous.sid));
  check(frames.length <= 100 && through <= high && high >= previous.high);
  if (
    !history &&
    !frames.length &&
    through === previous.through &&
    high === through
  )
    return previous;
  let last = 0;
  const next: Timeline = {
    ...previous,
    high,
    active: previous.active && { ...previous.active },
    messages: previous.messages.map((m) => ({ ...m })),
    events: [...previous.events],
    activity: [...previous.activity],
  };
  for (const event of frames) {
    check(!last || event.seq === last + 1);
    last = event.seq;
    if (history) check(last <= previous.through);
    else {
      if (last <= previous.through) continue;
      check(last === next.through + 1);
      project(next, event);
      next.through = last;
    }
    const entry = {
      seq: last,
      timestamp: event.timestamp,
      label: event.label,
      type: event.type,
      detail: event.detail,
      turnId: event.turnId,
      itemId: event.itemId,
    };
    next.events.push(entry);
    if (next.native) {
      const length =
        entry.type === "message.delta" ? text(event.payload.text).length : 0;
      const refused =
        next.native.provider === "rpi" &&
        event.type === "turn.failed" &&
        event.payload.notDispatched === true &&
        event.requestId;
      appendActivity(next.activity, {
        ...entry,
        length,
        ...(refused && { refusedRequest: refused }),
      });
    }
  }
  check(through === (last || previous.through));
  if (history)
    check(
      through === previous.through &&
        frames.length === Math.min(previous.through, 64),
    );
  else check(frames.length > 0 || high === previous.through);
  next.events = next.events.slice(-64);
  next.activity = next.activity.slice(-activityLimit);
  next.messages = next.messages.slice(-64);
  return next;
}

async function page(user: Identity, state: Timeline, history = false) {
  const after = history ? Math.max(0, state.through - 64) : state.through;
  const url =
    "sessions/" +
    state.sid +
    "/events?epoch=" +
    encodeURIComponent(state.epoch) +
    "&afterSeq=" +
    after +
    "&limit=" +
    (history ? state.through - after : 100);
  return applyPage(state, user.serverId, await request(url, user), history);
}

// Backfill the conversation through the oldest visible message. Bound each
// poll so long, heavily streamed turns cannot block current activity.
async function backfill(user: Identity, state: Timeline) {
  const oldest = state.messages[0];
  if (!state.native || !oldest || state.shared) return state;
  for (let pageIndex = 0; pageIndex < 4; pageIndex++) {
    const first = state.activity[0];
    if (
      !first ||
      first.seq === 1 ||
      state.activity.length >= activityLimit ||
      state.activity.some(
        (e) => e.type === "message.started" && e.itemId === oldest.itemId,
      )
    )
      break;
    const prior = await page(
      user,
      { ...state, through: first.seq - 1, events: [], activity: [] },
      true,
    );
    const activity = prior.activity;
    for (const entry of state.activity) appendActivity(activity, entry);
    state = {
      ...state,
      high: prior.high,
      activity: activity.slice(-activityLimit),
    };
  }
  return state;
}
// A replacement snapshot has matching cursors before any events are read.
// Review requires the validated, continuous window ending at that snapshot.
export function hasEvidence(state: Timeline) {
  return (
    state.through > 0 &&
    state.events.length === Math.min(64, state.through) &&
    state.events.at(-1)?.seq === state.through
  );
}

// Keep private display values outside the replay history and room seed.
async function pollSnapshot(user: Identity, sid: string) {
  const data = await request({ liveSnapshot: sid }, user);
  const next = parseSnapshot(data, user.serverId, sid);
  return {
    next,
    display: next.archived
      ? undefined
      : parseDisplay(data.display, sid, next.bindingId, next.through),
  };
}
export async function advance(
  user: Identity,
  state: Timeline,
): Promise<{ next: Timeline; display?: Display | undefined }> {
  try {
    // A grant can narrow after a decision without moving either cursor.
    // Replace the authorized history window before appending any new rows.
    const recheck =
      state.shared &&
      state.events.some(
        (e) => e.type.startsWith("approval.") || e.type.startsWith("input."),
      );
    const history =
      state.through > 0 &&
      (!state.events.length ||
        (state.active?.state === "unknown" && !hasEvidence(state)) ||
        recheck);
    let next = history
      ? await page(user, { ...state, events: [], activity: [] }, true)
      : await page(user, state);
    next = await backfill(user, next);
    if (next.through === state.through && next.high > state.through) {
      next = await page(user, next);
      check(next.through > state.through);
    }
    // An empty events response alone cannot prove execution visibility.
    const { next: visible, display } = await pollSnapshot(user, state.sid);
    if (visible.epoch !== next.epoch)
      return { next: initial(visible), display };
    check(visible.through >= next.through);
    if (
      visible.shared !== next.shared ||
      visible.bindingId !== next.bindingId ||
      visible.profile !== next.profile ||
      visible.profileRevision !== next.profileRevision ||
      JSON.stringify(visible.native) !== JSON.stringify(next.native) ||
      visible.messages.some((m) =>
        next.messages.some(
          (old) => old.itemId === m.itemId && old.source !== m.source,
        ),
      ) ||
      (visible.active &&
        next.active &&
        visible.active.turnId === next.active.turnId &&
        visible.active.source !== next.active.source)
    )
      return { next: initial(visible), display };
    // Archive transitions advance the revision without a new message.
    if (visible.through === next.through && visible.revision >= next.revision)
      return {
        display,
        next: {
          ...next,
          active: visible.active,
          controls: visible.controls,
          archived: visible.archived,
          handoff: visible.handoff,
          revision: visible.revision,
        },
      };
    // Do not arm an action until its snapshot and the event cursor agree.
    check(visible.through > next.through);
    return { next: { ...next, high: Math.max(next.high, visible.through) } };
  } catch (error) {
    if (!(error instanceof Failure) || ![0, 410].includes(error.status))
      throw error;
    const { next: fresh, display } = await pollSnapshot(user, state.sid);
    check(fresh.epoch !== state.epoch || fresh.through >= state.through);
    return { next: initial(fresh), display };
  }
}
