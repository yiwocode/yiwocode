import { record, text, type Identity } from "./api";
import { check, sequence, type Snapshot } from "./sessions";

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
  command: string;
  value: string;
  turnId: string | null;
  revision: number;
};

type Composition = {
  draft: string;
  unsent: string[];
  submitted: Submission | null;
};

type Saved = {
  composition: Composition;
  selection: Selection | null;
  expanded?: number[];
  reading: Reading | null;
  focus: "log" | "composer";
};

function empty(): Saved {
  return {
    composition: { draft: "", unsent: [], submitted: null },
    selection: null,
    reading: null,
    focus: "composer",
  };
}

function message(value: unknown) {
  check(typeof value === "string" && value.length <= 8192);
  return value;
}

function restore(raw: string, scope: string): Saved {
  const data = record(JSON.parse(raw));
  check(data.scope === scope);
  const { composition, selection, reading, focus, expanded } = record(
    data.saved,
  );
  check(focus === "log" || focus === "composer");
  const body = record(composition);
  const draft = message(body.draft);
  const sent = body.submitted === null ? null : record(body.submitted);
  const saved = empty();
  saved.focus = focus;
  if (Array.isArray(expanded) && expanded.length <= 64)
    saved.expanded = expanded.map(sequence);
  check(Array.isArray(body.unsent));
  saved.composition = {
    draft,
    unsent: body.unsent.map(message),
    submitted: sent && {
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
  return saved;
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

export function draftScope(room: Snapshot) {
  if (room.archived || room.shared || room.profile === "rpi-history")
    return null;
  if (!room.native) return "";
  return JSON.stringify([
    room.epoch,
    room.bindingId,
    room.profile,
    room.profileRevision,
    room.native,
  ]);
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
  hasDraft(sid: string) {
    const entry = this.entries.get(sid);
    return (
      this.generation === generation &&
      (entry ? !!entry.data.composition.draft : this.marked.has(sid))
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
    ack: { revision: number; turnId: string | undefined } | null,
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
      const submitted =
        room.native?.provider === "rpi" && ack.turnId
          ? { ...sent, turnId: ack.turnId, revision: ack.revision }
          : null;
      entry.save({ composition: { ...body, submitted } });
    } else {
      entry.save(
        body.draft
          ? {
              composition: {
                ...body,
                submitted: null,
                unsent: [...body.unsent, sent.value],
              },
            }
          : {
              composition: { ...body, submitted: null, draft: sent.value },
              selection: null,
            },
      );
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
    const previous = this.entries.get(sid);
    if (scope !== null && this.generation === generation) {
      if (previous) {
        if (previous.scope === scope) initial = { ...previous.data };
      } else if (scope) {
        try {
          const raw = sessionStorage.getItem(
            this.marked.has(sid) ? marked : base,
          );
          if (raw) initial = restore(raw, scope);
        } catch {
          // Ignore unavailable, malformed or mismatched tab data.
        }
      }
    }
    const listeners = new Set<() => void>();
    const entry: SessionDraft = {
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      scope,
      data: initial,
      activate: () => {
        if (this.generation !== generation) return;
        if (!scope) this.delete(sid);
        if (scope === null) return;
        this.entries.set(sid, entry);
        entry.save({});
      },
      save: (patch) => {
        Object.assign(entry.data, patch);
        if (patch.composition) for (const listener of listeners) listener();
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
          const key = composition.draft ? marked : base;
          sessionStorage.removeItem(composition.draft ? base : marked);
          if (
            !composition.draft &&
            !composition.unsent.length &&
            !composition.submitted &&
            !reading &&
            !entry.data.expanded?.length &&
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

export type SessionDraft = {
  scope: string | null;
  data: Saved;
  subscribe: (listener: () => void) => () => void;
  activate: () => void;
  save: (patch: Partial<Saved>) => void;
};
