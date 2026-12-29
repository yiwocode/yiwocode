import type { Permission } from "./presentation";
import type { Anchor } from "./LineReview";
import { referenceLabel, restoreInputs, type TurnInputs } from "./turnInputs";
import { record, text, type Identity } from "./api";
import type { Delivery } from "./commands";
import { check, draftScope, sequence, type Snapshot } from "./sessions";

type Selection = {
  start: number;
  end: number;
  direction: HTMLTextAreaElement["selectionDirection"];
};

export type Reading = {
  item: string;
  seq: string;
  offset: number;
  top: number;
  through: number;
};

type Submission = {
  admitted?: boolean;
  delivery?: Delivery;
  inputs?: TurnInputs;
  compact?: boolean;
  consumeSlash?: boolean;
  command: string;
  value: string;
  turnId: string | null;
  revision: number;
};

type Composition = {
  earlier?: Submission[];
  delivery?: Delivery | undefined;
  inputs?: TurnInputs | undefined;
  draft: string;
  unsent: (
    string | { value: string; inputs?: TurnInputs; delivery?: Delivery }
  )[];
  submitted: Submission | null;
};

type Saved = {
  elapsed?: { turnId: string; seconds: number; durations?: (number | null)[] };
  records?: { turnId: string; inputs: TurnInputs; length: number }[];

  permission?: Permission | undefined;
  modelChoice?: Pick<TurnInputs, "modelForTurn" | "effort"> | undefined;
  composition: Composition;
  selection: Selection | null;
  expanded?: number[];
  reading: Reading | null;
  focus: "log" | "composer";
};

function receiptFor(turnId: string, inputs: TurnInputs) {
  return {
    turnId,
    files: inputs.items.map((p) =>
      "path" in p
        ? {
            project: true,
            name: referenceLabel(p),
            digest: p.sha256,
            version: p.version,
          }
        : { project: false, name: p.name, digest: p.sha256 },
    ),
  };
}

// Preserve labels and version checks for review, never device bytes or reusable uploads.
export function reviewInputs(inputs: TurnInputs): TurnInputs {
  return {
    ...inputs,
    items: inputs.items.map((p) =>
      "path" in p
        ? p
        : {
            name: p.name,
            mediaType: p.mediaType,
            size: p.size,
            sha256: p.sha256,
            key: crypto.randomUUID(),
            upload: null,
          },
    ),
  };
}

function empty(): Saved {
  return {
    composition: { draft: "", unsent: [], submitted: null },
    selection: null,
    reading: null,
    focus: "composer",
  };
}

function message(value: unknown) {
  check(typeof value === "string" && value.length <= 1048576);
  return value;
}

function delivery(value: unknown) {
  if (value === undefined) return {};
  const { type, turnId } = record(value);
  check(
    type === "queue.add" || type === "turn.steer" || type === "turn.follow_up",
  );
  const delivery: Delivery = { type, turnId: text(turnId) };
  return { delivery };
}

// An authorized handoff can recover text only through the unsent list.
// Never carry over inputs, pending requests, delivery mode or an answer.
function switched(
  previous: string | null,
  room: Snapshot,
  body: Composition,
): Saved {
  const result = empty();
  if (!previous || !room.native || !draftScope(room)) return result;
  const [epoch, binding, profile, , target, reset = 0] = JSON.parse(previous);
  if (
    epoch !== room.epoch ||
    reset !== room.draftReset ||
    binding === room.bindingId ||
    // A round trip between snapshots returns to the original profile.
    !(profile === "rpi" || profile === "claude") ||
    !(room.profile === "rpi" || room.profile === "claude") ||
    target?.host !== room.native.host ||
    target?.root !== room.native.root
  )
    return result;
  result.composition.unsent = [
    body.draft,
    ...body.unsent.map((item) =>
      typeof item === "string" ? item : item.value,
    ),
  ].filter(Boolean);
  return result;
}

function restore(raw: string, scope: string, room: Snapshot): Saved {
  const data = record(JSON.parse(raw));
  const previous = text(data.scope);
  const { composition, selection, reading, focus, expanded, modelChoice } =
    record(data.saved);
  check(focus === "log" || focus === "composer");
  const body = record(composition);
  const draft = message(body.draft);
  const sent = body.submitted === null ? null : record(body.submitted);
  const saved = empty();
  saved.focus = focus;
  const permission = record(data.saved).permission;
  if (permission === "view" || permission === "plan")
    saved.permission = permission;
  if (modelChoice !== undefined) {
    const { modelForTurn, effort } = restoreInputs({
      ...record(modelChoice),
      items: [],
      invalid: false,
    });
    if (effort) saved.modelChoice = { modelForTurn, effort };
  }
  if (Array.isArray(expanded) && expanded.length <= 64)
    saved.expanded = expanded.map(sequence);
  check(Array.isArray(body.unsent));
  saved.composition = {
    ...delivery(body.delivery),
    ...(body.inputs !== undefined && { inputs: restoreInputs(body.inputs) }),
    draft,
    unsent: body.unsent.map((value) => {
      if (typeof value === "string") return message(value);
      const copy = record(value);
      return {
        value: message(copy.value),
        ...(copy.inputs !== undefined && {
          inputs: restoreInputs(copy.inputs),
        }),
        ...delivery(copy.delivery),
      };
    }),
    ...(body.earlier !== undefined && {
      earlier: restoreEarlier(body.earlier, sent),
    }),
    submitted: sent && {
      ...(sent.admitted === true && { admitted: true }),
      ...delivery(sent.delivery),
      ...(sent.inputs !== undefined && { inputs: restoreInputs(sent.inputs) }),
      ...(sent.compact === true && {
        compact: true,
        consumeSlash: sent.consumeSlash === true,
      }),
      command: text(sent.command),
      value: message(sent.value),
      turnId: sent.turnId === null ? null : text(sent.turnId),
      revision: sequence(sent.revision),
    },
  };
  if (selection !== null) {
    const range = record(selection);
    const start = sequence(range.start),
      end = sequence(range.end),
      direction = range.direction;
    check(start <= end && end <= draft.length);
    check(
      direction === "forward" ||
        direction === "backward" ||
        direction === "none",
    );
    saved.selection = { start, end, direction };
  }
  if (reading !== null) {
    const { item, seq, offset, top, through } = record(reading);
    check(typeof item === "string" && typeof seq === "string");
    check(typeof offset === "number" && Number.isFinite(offset));
    check(typeof top === "number" && Number.isFinite(top) && top >= 0);
    saved.reading = { item, seq, offset, top, through: sequence(through) };
  }
  const elapsed = record(data.saved).elapsed;
  if (previous === scope && elapsed !== undefined) {
    try {
      const timing = record(elapsed);
      saved.elapsed = {
        turnId: text(timing.turnId),
        seconds: sequence(timing.seconds),
        ...(Array.isArray(timing.durations) &&
          timing.durations.length <= 128 && {
            durations: timing.durations.map((n) =>
              n === null ? null : sequence(n),
            ),
          }),
      };
    } catch {
      // Optional timing is independent of the user's draft.
    }
  }
  const history = record(data.saved).records;
  if (previous === scope && Array.isArray(history)) {
    try {
      saved.records = history.slice(-8).map((value) => {
        const row = record(value);
        return {
          turnId: text(row.turnId),
          inputs: reviewInputs(restoreInputs(row.inputs)),
          length: sequence(row.length),
        };
      });
    } catch {
      // An invalid receipt must not prevent draft recovery.
    }
  }
  return previous === scope
    ? saved
    : switched(previous, room, saved.composition);
}

function restoreEarlier(
  value: unknown,
  current: ReturnType<typeof record> | null,
) {
  check(current && Array.isArray(value) && value.length < 64);
  const turn = delivery(current.delivery).delivery?.turnId;
  const seen = new Set([text(current.command)]);
  return value.map((v) => {
    const row = record(v);
    const target = delivery(row.delivery).delivery;
    const command = text(row.command);
    check(
      target &&
        target.type !== "queue.add" &&
        target.turnId === turn &&
        !seen.has(command),
    );
    seen.add(command);
    return {
      command,
      delivery: target,
      admitted: true,
      revision: sequence(row.revision),
      turnId: null,
      value: message(row.value),
    };
  });
}

export function anotherInput(body: Composition, turn: string | undefined) {
  const sent = body.submitted;
  return (
    !!turn &&
    sent?.admitted === true &&
    !sent.turnId &&
    sent.delivery?.turnId === turn &&
    sent.delivery.type !== "queue.add" &&
    (body.earlier?.length ?? 0) < 63
  );
}

// Only the current receipt is polled. Return to the previous accepted
// input after a terminal result, a refusal or explicit local discard.
export function retire(body: Composition): Composition {
  if (!body.earlier?.length) return { ...body, submitted: null };
  const earlier = body.earlier.slice();
  const submitted = earlier.pop()!;
  const next: Composition = { ...body, earlier, submitted };
  if (!earlier.length) delete next.earlier;
  return next;
}

export function recover(body: Composition): Partial<Saved> {
  const sent = body.submitted;
  if (!sent) return {};
  const composition = retire(body);
  if (sent.compact) return { composition };
  if (!body.draft && !body.inputs && !body.delivery)
    return {
      composition: {
        ...composition,
        draft: sent.value,
        inputs: sent.inputs,
        delivery: sent.delivery,
      },
      selection: null,
    };
  const copy =
    sent.inputs || sent.delivery
      ? {
          value: sent.value,
          ...(sent.inputs && { inputs: sent.inputs }),
          ...(sent.delivery && { delivery: sent.delivery }),
        }
      : sent.value;
  return { composition: { ...composition, unsent: [...body.unsent, copy] } };
}

const prefix = "yiwo.draft.1.";
let generation = 0;

function discard(except?: (key: string) => boolean) {
  try {
    for (let index = sessionStorage.length - 1; index >= 0; index--) {
      const key = sessionStorage.key(index);
      if (key?.startsWith(prefix) && !except?.(key))
        sessionStorage.removeItem(key);
    }
  } catch {
    // A browser may deny all storage access.
  }
}

export function clearDrafts() {
  generation++;
  discard();
}

export class Drafts {
  private readonly owner: string;
  private readonly generation = generation;
  private readonly marked = new Set<string>();
  private readonly entries = new Map<string, SessionDraft>();

  constructor(user: Identity) {
    this.owner =
      prefix +
      JSON.stringify([
        location.origin,
        user.serverId,
        user.username,
        user.deviceId,
      ]) +
      ".";
    // A newly opened tab can inherit a copy of its opener's storage.
    const copied =
      window.opener &&
      performance.getEntriesByType("navigation")[0]?.toJSON().type ===
        "navigate";
    discard((key) => {
      if (copied || !key.startsWith(this.owner)) return false;
      if (key.endsWith(":draft"))
        this.marked.add(key.slice(this.owner.length, -6));
      return true;
    });
  }

  // The switcher needs only a marker. Never load inactive conversation
  // text from storage before a fresh authorized snapshot for that binding.
  preview(sid: string) {
    return this.entries
      .get(sid)
      ?.data.composition.draft.trim()
      .slice(0, 80)
      .replace(/[\p{Cc}\p{Bidi_Control}]/gu, " ");
  }
  hasDraft(sid: string) {
    const entry = this.entries.get(sid);
    return (
      this.generation === generation &&
      (entry
        ? !!(
            entry.data.composition.draft ||
            entry.data.composition.inputs ||
            entry.data.composition.unsent.length
          )
        : this.marked.has(sid))
    );
  }

  clear() {
    this.retain(new Set());
  }

  retain(visible: Set<string>) {
    for (const sid of this.marked)
      if (!visible.has(sid)) this.marked.delete(sid);
    for (const sid of this.entries.keys())
      if (!visible.has(sid)) this.entries.delete(sid);
    if (this.generation === generation)
      discard(
        (key) =>
          key.startsWith(this.owner) &&
          visible.has(key.slice(this.owner.length).replace(/:draft$/, "")),
      );
  }

  delete(sid: string) {
    this.entries.delete(sid);
    this.marked.delete(sid);
    if (this.generation === generation) {
      try {
        sessionStorage.removeItem(this.owner + sid);
        sessionStorage.removeItem(this.owner + sid + ":draft");
      } catch {
        // Storage is optional.
      }
    }
  }

  // A response can arrive after navigation. Only settle the matching
  // submission on the current editor for this exact authorized binding.
  settle(
    room: Snapshot,
    command: string,
    ack: {
      revision: number;
      turnId: string | undefined;
      consumed?: boolean;
    } | null,
  ) {
    const entry = this.entries.get(room.sid);
    if (
      this.generation !== generation ||
      !entry?.scope ||
      entry.scope !== draftScope(room)
    )
      return;
    const body = entry.data.composition;
    const sent = body.submitted;
    if (!sent || sent.command !== command || sent.turnId) return;
    if (ack) {
      // The agent can still cancel an accepted live command before consuming it.
      // Retain the original revision, target and request for read-only lookup.
      if (
        room.native &&
        sent.delivery &&
        sent.delivery.type !== "queue.add" &&
        !ack.consumed
      ) {
        if (!sent.admitted && ack.turnId === sent.delivery.turnId)
          entry.save({
            composition: { ...body, submitted: { ...sent, admitted: true } },
          });
        return;
      }
      if (ack.consumed) {
        entry.save({ composition: retire(body) });
        return;
      }
      if (ack.turnId && sent.inputs && !sent.delivery && !sent.compact) {
        const inputs = reviewInputs(sent.inputs);
        const records = [
          ...(entry.data.records ?? []).filter((r) => r.turnId !== ack.turnId),
          { turnId: ack.turnId, inputs, length: sent.value.length },
        ].slice(-8);
        entry.data.records = records;
        if (inputs.items.length) {
          entry.receipt = receiptFor(ack.turnId, inputs);
          entry.receipts.set(ack.turnId, entry.receipt);
        }
      }
      const submitted =
        !sent.delivery && room.native && !sent.compact && ack.turnId
          ? { ...sent, turnId: ack.turnId, revision: ack.revision }
          : null;
      // The native action carries no draft. Retire only its matching slash
      // text after an acknowledgement, including a later receipt lookup.
      if (sent.compact && sent.consumeSlash && body.draft.trim() === "/compact")
        entry.save({
          composition: { ...body, submitted, draft: "" },
          selection: null,
        });
      else entry.save({ composition: { ...body, submitted } });
    } else {
      entry.save(recover(body));
    }
  }

  // Called only with an authorized snapshot. Mock drafts stay in memory
  // across mock handoffs. A native draft belongs to one exact binding.
  open(room: Snapshot): SessionDraft {
    const { sid } = room;
    const scope = draftScope(room);
    const base = this.owner + sid;
    const marked = base + ":draft";
    let initial = empty();
    let review = reviewPosition();
    const previous = this.entries.get(sid);
    if (scope !== null && this.generation === generation) {
      if (previous) {
        if (
          previous.scope === scope &&
          previous.draftReset === room.draftReset
        ) {
          initial = { ...previous.data };
          if (scope) review = reviewPosition(previous.review);
        } else
          initial = switched(previous.scope, room, previous.data.composition);
      } else if (scope) {
        try {
          const raw = sessionStorage.getItem(
            this.marked.has(sid) ? marked : base,
          );
          if (raw) initial = restore(raw, scope, room);
        } catch {
          // Ignore unavailable, malformed or mismatched tab data.
        }
      }
    }
    const listeners = new Set<() => void>();
    // Keep edits synchronous in memory. Coalesce tab storage writes while
    // typing, but flush on lifecycle changes and all command transitions.
    let deferred: ReturnType<typeof setTimeout> | undefined;
    const entry: SessionDraft = {
      review,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      scope,
      draftReset: room.draftReset,
      ...(scope &&
        previous?.scope === scope &&
        previous.answer &&
        previous.answer.id === room.controls.input?.id &&
        previous.answer.turnId === room.active?.turnId && {
          answer: previous.answer,
        }),
      ...(scope &&
        previous?.scope === scope &&
        previous.receipt && { receipt: previous.receipt }),
      receipts:
        scope && previous?.scope === scope
          ? previous.receipts
          : new Map(
              initial.records
                ?.filter((r) => r.inputs.items.length)
                .map((r) => [r.turnId, receiptFor(r.turnId, r.inputs)]),
            ),
      data: initial,
      activate: () => {
        if (this.generation !== generation) return;
        if (!scope) this.delete(sid);
        if (scope === null) return;
        this.entries.set(sid, entry);
        entry.save({});
      },
      flush: () => {
        if (deferred !== undefined) entry.save({});
      },
      save: (patch, typing = false) => {
        Object.assign(entry.data, patch);
        if (patch.composition) for (const listener of listeners) listener();
        if (typing) {
          deferred ??= setTimeout(() => entry.flush(), 80);
          return;
        }
        clearTimeout(deferred);
        deferred = undefined;
        // A late event from a detached editor cannot undo revocation or
        // overwrite a newer instance, even during React teardown.
        if (
          !scope ||
          this.generation !== generation ||
          this.entries.get(sid) !== entry
        )
          return;
        try {
          const { composition, focus, reading } = entry.data;
          const hasDraft =
            composition.draft ||
            composition.inputs ||
            composition.unsent.length;
          const key = hasDraft ? marked : base;
          sessionStorage.removeItem(hasDraft ? base : marked);
          if (
            !hasDraft &&
            !composition.unsent.length &&
            !composition.delivery &&
            !composition.submitted &&
            !entry.data.modelChoice &&
            !entry.data.permission &&
            !reading &&
            !entry.data.expanded?.length &&
            !entry.data.records?.length &&
            !entry.data.elapsed &&
            focus === "composer"
          )
            sessionStorage.removeItem(key);
          else
            sessionStorage.setItem(
              key,
              JSON.stringify({ scope, saved: entry.data }),
            );
        } catch {
          // Never leave a stale sendable draft if a replacement exceeded quota.
          try {
            sessionStorage.removeItem(base);
            sessionStorage.removeItem(marked);
          } catch {
            // Storage disabled.
          }
        }
      },
    };
    return entry;
  }
}

// Keep only navigation and selection metadata in this tab's live draft.
// A new authorized snapshot and the current file version gate its use.
type PanePosition = {
  hash: string;
  top: number;
  list?: number;
  neighbors?: number;
  file?: number;
};

export type ReviewPosition = {
  staged?: {
    workspace: string;
    head: string | null;
    branch: string | null;
    rows: import("./reviewedIndex").Row[];
  };
  pendingGit?: {
    workspace: string;
    key: string;
    plan: Pick<import("./git").Plan, "action" | "revision">;
    preview: import("./git").Preview;
  };
  patch?: { turn: string; path: string };
  tabs:
    Readonly<{ owner: string; files?: string; review?: string }> | undefined;
  anchors: { current: Record<"files" | "review", Anchor> };
  files: PanePosition;
  review: PanePosition;
};

export function reviewPosition(previous?: ReviewPosition): ReviewPosition {
  return {
    ...(previous?.staged && { staged: previous.staged }),
    ...(previous?.pendingGit && { pendingGit: previous.pendingGit }),
    ...(previous?.patch && { patch: previous.patch }),
    tabs: previous?.tabs,
    anchors: {
      current: {
        files: { ...previous?.anchors.current.files },
        review: { ...previous?.anchors.current.review },
      },
    },
    files: { hash: "", top: 0, ...previous?.files },
    review: { hash: "", top: 0, ...previous?.review },
  };
}

export type SessionDraft = {
  review: ReviewPosition;
  // A deferred answer may follow the same pending question in this tab.
  // Keep it outside Saved so sessionStorage never receives the answer.
  answer?: { id: string; turnId: string; value: string };
  receipts: Map<string, NonNullable<SessionDraft["receipt"]>>;
  receipt?: {
    turnId: string;
    files: {
      project: boolean;
      name: string;
      digest: string;
      version?: string;
    }[];
  };
  scope: string | null;
  draftReset: number;
  data: Saved;
  subscribe: (listener: () => void) => () => void;
  activate: () => void;
  flush: () => void;
  save: (patch: Partial<Saved>, typing?: boolean) => void;
};
