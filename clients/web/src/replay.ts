import {
  hasTokenCount,
  type LastUsage,
  historicalReadings,
  usageText,
  type Reading,
} from "./display";
import { parseDisplay, type Display } from "./display";
import { Failure, record, request, text, type Identity } from "./api";
import {
  check,
  draftScope,
  rows,
  sequence,
  parseSnapshot,
  source,
  turnModel,
  type Snapshot,
} from "./sessions";

type Data = Record<string, unknown>;
export type Activity = {
  binding?: string;
  source?: string;
  turnModel?: string | undefined;
  seq: number;
  timestamp: string;
  label: string;
  type: string;
  turnId: string;
  itemId: string;
  detail: string;
  refusedRequest?: string;
  retryNotice?: boolean;
  agentId?: string;
  usage?: Reading[];
};
export type Timeline = Snapshot & {
  events: Activity[];
  activity: (Activity & {
    length: number;
    source: string;
    fragment: string;
    deltaEnds?: number[];
    permissionDenied?: boolean;
    rateLimited?: boolean;
    contextOverflow?: boolean;
    unsupportedQuestion?: boolean;
    toolBytes?: number;
    omitted?: boolean;
  })[];
  high: number;
  lastUsage?: LastUsage | undefined;
  usageBefore?: number;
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
      turnModel: undefined,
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
  let usage: Reading[] | undefined;
  switch (type) {
    case "tool.started":
      detail = text(payload.name);
      break;
    case "tool.delta":
      detail = text(payload.text);
      break;
    case "tool.completed":
      if ("notice" in payload) {
        check(
          payload.notice === "modelRetry" && Object.keys(payload).length === 1,
        );
        break;
      }
      if (payload.exitCode === undefined) break;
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
    case "input.expired":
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
      usage = historicalReadings(payload.usage, item.attribution, turnId);
      detail = usageText(usage);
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
    ...(type === "turn.completed" &&
      record(item.attribution).execution !== undefined && {
        binding: text(record(record(item.attribution).execution).bindingId),
      }),
    turnModel: turnModel(item.attribution),
    requestId,
    turnId,
    itemId,
    timestamp,
    usage,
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
    next.active = {
      turnId,
      state: "accepted",
      source: actor,
      turnModel: event.turnModel,
    };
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
      turnModel: event.turnModel,
      text: "",
      role: text(payload.role),
      open: true,
    });
  } else {
    check(
      found?.open &&
        found.turnId === turnId &&
        found.source === actor &&
        found.turnModel === event.turnModel,
    );
    if (type === "message.delta") {
      found.text += text(payload.text);
      check(found.text.length <= 1048576);
    } else found.open = false;
  }
}

// A single answer can span several tools and several pages. Retain offsets
// into the authorized message body instead of a second copy of the text.
const activityLimit = 512;
export function earlier(state: Timeline) {
  const first = state.activity[0];
  if (!first || first.seq === 1 || state.activity.length >= activityLimit)
    return;
  return Math.max(1, first.seq - 256);
}
// Keep the latest output within the same text budget as the TUI. Drop
// complete chunks, retaining tool identity and its independent final status.
function activityWindow(items: Timeline["activity"]) {
  const kept = items.slice(-activityLimit);
  let remaining = 2 * 1024 * 1024;
  for (let i = kept.length - 1; i >= 0; i--) {
    const entry = kept[i]!;
    if (!entry.toolBytes) continue;
    remaining -= entry.toolBytes;
    if (remaining < 0)
      kept[i] = { ...entry, detail: "", toolBytes: 0, omitted: true };
  }
  return kept;
}
function appendActivity(
  items: Timeline["activity"],
  entry: Timeline["activity"][number],
) {
  const prior = items.at(-1);
  if (
    !prior ||
    prior.itemId !== entry.itemId ||
    prior.turnId !== entry.turnId ||
    prior.source !== entry.source ||
    prior.turnModel !== entry.turnModel
  ) {
    items.push(entry);
    return;
  }
  // Legacy Codex records shared one turn-wide tool ID and carried
  // independent text. Item-scoped output is a continuous byte stream.
  if (
    prior.toolBytes &&
    entry.toolBytes &&
    prior.type === "tool.delta" &&
    entry.type === "tool.delta" &&
    entry.itemId !== entry.turnId + "-tool" &&
    prior.detail.length + entry.detail.length <= 65536
  ) {
    items[items.length - 1] = {
      ...prior,
      detail: prior.detail + entry.detail,
      toolBytes: prior.toolBytes + entry.toolBytes,
    };
    return;
  }
  // A later thinking snapshot can place a block between two adjacent
  // deltas, including within one message. Retain offsets, not extra text.
  const ends = prior.deltaEnds ?? [prior.length];
  const incoming = entry.deltaEnds ?? [entry.length];
  if (
    prior.length &&
    entry.length &&
    ends.length + incoming.length <= 128 &&
    prior.seq + ends.length === entry.seq
  ) {
    items[items.length - 1] = {
      ...prior,
      length: prior.length + entry.length,
      deltaEnds: [...ends, ...incoming.map((end) => prior.length + end)],
      fragment: prior.fragment + entry.fragment,
    };
  } else items.push(entry);
}

// Validate the entire page before publishing a cursor or any visible changes.
export function applyPage(
  previous: Timeline,
  server: string,
  data: Data,
  history = false,
  limit = 64,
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
      ...(event.type === "turn.completed" && {
        source: event.actor,
        ...("binding" in event && event.binding && { binding: event.binding }),
        ...("usage" in event && event.usage?.length && { usage: event.usage }),
      }),
      turnModel: event.turnModel,
      timestamp: event.timestamp,
      label: event.label,
      type: event.type,
      detail: event.detail,
      ...(event.type === "tool.completed" &&
      event.payload.notice === "modelRetry"
        ? { retryNotice: true }
        : {}),
      turnId: event.turnId,
      itemId: event.itemId,
    };
    const output = next.native && entry.type === "tool.delta";
    if (output) entry.label = entry.type;
    next.events.push(output ? { ...entry, detail: "" } : entry);
    if (next.native) {
      const length =
        entry.type === "message.delta" ? text(event.payload.text).length : 0;
      // Snapshot bodies already include their deltas. Retain text only for
      // earlier messages discovered beyond that authorized window.
      const fragment =
        history &&
        length &&
        !next.messages.some((m) => m.itemId === entry.itemId)
          ? text(event.payload.text)
          : "";
      // An interrupt carries its own request ID. Only the original start
      // can identify an undelivered message in this editor.
      const refused =
        event.payload.notDispatched === true &&
        (event.type === "turn.failed"
          ? event.requestId
          : event.type === "turn.interrupted" &&
            typeof event.payload.startRequestId === "string" &&
            event.payload.startRequestId);
      appendActivity(next.activity, {
        ...entry,
        length,
        source: event.actor,
        ...(output && {
          toolBytes: new TextEncoder().encode(entry.detail).length,
        }),
        fragment,
        ...(entry.type === "turn.failed" &&
          event.payload.contextOverflow === true && { contextOverflow: true }),
        ...((entry.type === "dispatch.unknown" ||
          entry.type === "turn.failed") &&
          event.payload.rateLimited === true && { rateLimited: true }),
        ...(event.payload.permissionDenied === true && {
          permissionDenied: true,
        }),
        ...(entry.type === "turn.cancelling" &&
          event.payload.unsupportedQuestion === true && {
            unsupportedQuestion: true,
          }),
        ...(entry.type.startsWith("agent.") && {
          agentId: text(event.payload.agentId),
        }),
        ...(refused && { refusedRequest: refused }),
      });
    }
  }
  check(through === (last || previous.through));
  if (history)
    check(
      through === previous.through &&
        frames.length === Math.min(previous.through, limit),
    );
  else check(frames.length > 0 || high === previous.through);
  // A long answer can evict the last completion from the visible activity
  // window. Keep just its verified counters, model and timestamps with this timeline.
  if (next.native && !next.shared && !next.archived) {
    const end = next.events.findLast(
      (e) =>
        e.type === "turn.completed" &&
        e.binding === next.bindingId &&
        e.usage?.some(hasTokenCount),
    );
    if (end?.usage && (!next.lastUsage || end.seq > next.lastUsage.end.seq)) {
      delete next.usageBefore;
      const { seq, type, turnId, timestamp, usage } = end;
      next.lastUsage = {
        end: {
          seq,
          type,
          turnId,
          turnModel: end.turnModel,
          timestamp,
          binding: next.bindingId,
          usage,
        },
      };
    }
    const sample = next.lastUsage;
    if (sample && !sample.started) {
      const started = next.activity.find(
        (e) => e.type === "turn.started" && e.turnId === sample.end.turnId,
      );
      if (started) next.lastUsage = { ...sample, started: started.timestamp };
    }
  } else delete next.lastUsage;
  next.events = next.events.slice(-64);
  next.activity = activityWindow(next.activity);
  // A native answer may still be anchored in activity after the recent
  // message window advances. Keep its sole body until its start leaves too.
  if (next.messages.length > 64) {
    const retained = new Set(
      next.activity
        .filter((e) => e.type === "message.started")
        .map((e) => e.itemId),
    );
    next.messages = next.messages.filter(
      (m, i) =>
        m.open || i >= next.messages.length - 64 || retained.has(m.itemId),
    );
  }
  return next;
}

async function page(
  user: Identity,
  state: Timeline,
  history = false,
  count = 100,
) {
  const base =
    "sessions/" +
    state.sid +
    "/events?epoch=" +
    encodeURIComponent(state.epoch);
  let limit = history ? Math.min(state.through, 64) : count;
  for (;;) {
    const after = history ? state.through - limit : state.through;
    const url = base + "&afterSeq=" + after + "&limit=" + limit;
    try {
      return applyPage(
        state,
        user.serverId,
        await request(url, user),
        history,
        limit,
      );
    } catch (error) {
      if (!(error instanceof Failure) || error.status !== 413 || limit <= 1)
        throw error;
      // Only the request size changes. Neither cursor moves on a refusal.
      limit = Math.floor(limit / 2);
    }
  }
}

// Backfill the conversation through the oldest visible message. Bound each
// poll so long, heavily streamed turns cannot block current activity.
async function backfill(user: Identity, state: Timeline, target: number) {
  const oldest = state.messages[0];
  if (!state.native || state.shared) return state;
  for (let pageIndex = 0; pageIndex < 4; pageIndex++) {
    const first = state.activity[0];
    // On reload a single turn can fill the whole activity window.
    // Continue past it one page per poll without expanding visible history.
    const sample = state.lastUsage;
    const seekUsage =
      !state.archived &&
      (!sample ||
        (!sample.started &&
          sample.end.usage?.some(
            (i) => i.key === "usage.output" && i.scope === "turn",
          )));
    if (first && state.activity.length >= activityLimit && seekUsage) {
      const before = state.usageBefore ?? first.seq;
      if (before <= 1) break;
      const prior = await page(
        user,
        { ...state, through: before - 1, events: [], activity: [] },
        true,
      );
      return {
        ...state,
        lastUsage: prior.lastUsage,
        usageBefore: prior.activity.some(
          (e) => e.binding && e.binding !== state.bindingId,
        )
          ? 1
          : (prior.activity[0]?.seq ?? 1),
      };
    }
    if (
      !first ||
      first.seq === 1 ||
      state.activity.length >= activityLimit ||
      (hasEvidence(state) &&
        !seekUsage &&
        first.seq <= target &&
        (!Number.isFinite(target) || !first.fragment) &&
        (!oldest ||
          state.activity.some(
            (e) => e.type === "message.started" && e.itemId === oldest.itemId,
          )))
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
      lastUsage: prior.lastUsage,
      activity: activityWindow(activity),
      events: [...prior.events, ...state.events].slice(-64),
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
      : parseDisplay(
          data.display,
          sid,
          next.bindingId,
          next.through,
          data.thinkingBlocks,
        ),
  };
}
export async function advance(
  user: Identity,
  state: Timeline,
  target = Infinity,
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
        // Native backfill resumes from the first retained row. Replacing
        // the page here would repeat the first batch after a size retry.
        (!state.native &&
          state.active?.state === "unknown" &&
          !hasEvidence(state)) ||
        recheck);
    let next = history
      ? await page(user, { ...state, events: [], activity: [] }, true)
      : await page(user, state);
    next = await backfill(user, next, target);
    if (next.through === state.through && next.high > state.through) {
      next = await page(user, next);
      check(next.through > state.through);
    }
    // An empty events response alone cannot prove execution visibility.
    let { next: visible, display } = await pollSnapshot(user, state.sid);
    // Publish one coherent frame when a small burst lands between reads.
    // A newer high-water mark can race the repair itself. Bound retries
    // so a busy stream still advances and unresolved gaps disable writes.
    const deadline = performance.now() + 110;
    for (let remaining = 3; remaining > 0; remaining--) {
      const gap = visible.through - next.through;
      if (
        gap <= 0 ||
        gap > 100 ||
        !next.native ||
        !draftScope(next) ||
        next.archived ||
        next.active?.state !== "running" ||
        visible.active?.turnId !== next.active.turnId ||
        visible.active.state !== "running" ||
        visible.archived ||
        visible.revision !== next.revision ||
        draftScope(visible) !== draftScope(next)
      )
        break;
      next = await page(user, next, false, gap);
      check(next.through <= visible.through);
      if (
        next.through !== visible.through ||
        next.high === next.through ||
        remaining === 1 ||
        performance.now() >= deadline
      )
        break;
      ({ next: visible, display } = await pollSnapshot(user, state.sid));
    }
    if (visible.epoch !== next.epoch)
      return { next: initial(visible), display };
    check(visible.through >= next.through);
    const byId = new Map(next.messages.map((m) => [m.itemId, m]));
    if (
      visible.shared !== next.shared ||
      visible.draftReset !== next.draftReset ||
      visible.bindingId !== next.bindingId ||
      visible.profile !== next.profile ||
      visible.profileRevision !== next.profileRevision ||
      JSON.stringify(visible.native) !== JSON.stringify(next.native) ||
      visible.messages.some((m) => {
        const old = byId.get(m.itemId);
        return (
          old && (old.source !== m.source || old.turnModel !== m.turnModel)
        );
      }) ||
      (visible.active &&
        next.active &&
        visible.active.turnId === next.active.turnId &&
        (visible.active.source !== next.active.source ||
          visible.active.turnModel !== next.active.turnModel))
    )
      return { next: initial(visible), display };
    // Archive transitions advance the revision without a new message.
    // Preserve timeline identity when only the authorized display changed.
    if (
      next === state &&
      visible.through === next.through &&
      visible.revision === next.revision &&
      visible.archived === next.archived &&
      JSON.stringify([visible.active, visible.controls, visible.handoff]) ===
        JSON.stringify([next.active, next.controls, next.handoff])
    )
      return { display, next };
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
    // The fresh snapshot authorizes this display even during cursor catch-up.
    // Input remains disabled until history reaches the same high-water mark.
    return {
      next: { ...next, high: Math.max(next.high, visible.through) },
      display,
    };
  } catch (error) {
    if (!(error instanceof Failure) || ![0, 410].includes(error.status))
      throw error;
    const { next: fresh, display } = await pollSnapshot(user, state.sid);
    check(fresh.epoch !== state.epoch || fresh.through >= state.through);
    return { next: initial(fresh), display };
  }
}
