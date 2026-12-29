import { id, request, text, type Identity } from "./api";
import { check, rows, sequence, type Snapshot } from "./sessions";

const historyPath = (project: string) =>
  "projects/" + id(project) + "/histories";
const sessionPath = (sid: string) => "sessions/" + id(sid);

function selector(value: unknown) {
  const key = text(value);
  check(/^[0-9a-f]{64}$/.test(key));
  return key;
}

function occupancy(
  value: unknown,
): "available" | "external" | "unverified" | "unsupported" {
  check(
    value === "available" ||
      value === "external" ||
      value === "unverified" ||
      value === "unsupported",
  );
  return value;
}

export async function histories(user: Identity, project: string) {
  const data = await request(historyPath(project), user);
  const items = rows(data.items);
  check(items.length <= 48);
  const entries = items.map((item) => {
    const state = occupancy(item.state);
    const key = selector(item.id);
    if (item.fixture === true) {
      check(
        items.length <= 4 &&
          (item.source === "fixture-a" || item.source === "fixture-b"),
      );
      return { id: key, source: item.source, state, preview: undefined };
    }
    check(
      item.fixture === false &&
        typeof item.note === "string" &&
        typeof item.model === "string",
    );
    const session = item.sessionId === null ? undefined : id(item.sessionId);
    check(
      ((item.source === "rpi" || item.source === "claude") &&
        !session &&
        state !== "unsupported") ||
        (item.source === "acp" && !!session && state === "unsupported"),
    );
    return {
      id: key,
      source: item.source,
      state,
      preview: {
        title: text(item.title),
        note: item.note,
        model: item.model,
        root: text(item.root),
        updated: sequence(item.updatedAt),
        session,
      },
    };
  });
  check(new Set(entries.map((item) => item.id)).size === entries.length);
  return entries;
}
export type Histories = Awaited<ReturnType<typeof histories>>;

export async function associate(
  user: Identity,
  project: string,
  workspace: string,
  entry: Histories[number],
) {
  check(entry.state === "available");
  const data = await request(
    historyPath(project) + "/" + selector(entry.id),
    user,
    { workspaceId: id(workspace) },
    crypto.randomUUID(),
    { editRevision: null },
  );
  const count = sequence(data.itemCount);
  check(count > 0 && count <= 20);
  const sid = id(data.sessionId);
  const detail = await request(sessionPath(sid), user);
  check(
    detail.id === sid &&
      detail.workspaceId === workspace &&
      detail.profileId ===
        (entry.source === "claude"
          ? "claude"
          : entry.source === "rpi"
            ? "rpi"
            : "rpi-history") &&
      detail.shared === undefined,
  );
  return sid;
}

export function validMember(value: string) {
  return /^[a-zA-Z0-9_-]{1,128}$/.test(value);
}
export async function viewers(
  user: Identity,
  sid: string,
  signal?: AbortSignal,
) {
  const data = await request(
    sessionPath(sid) + "/members",
    user,
    undefined,
    undefined,
    undefined,
    signal,
  );
  const revision = sequence(data.aclRevision);
  const items = rows(data.items);
  check(revision > 0 && items.length <= 100);
  const controls = new Map<string, boolean>();
  const members = items.map((item) => {
    const target = text(item.userId);
    check(
      validMember(target) &&
        typeof item.approve === "boolean" &&
        ((item.scope === "view" && !item.approve) || item.scope === "control"),
    );
    if (item.scope === "control") controls.set(target, item.approve);
    return target;
  });
  check(new Set(members).size === members.length);
  return { revision, members, controls, imported: data.imported === true };
}

export type Change =
  | { action: "archive" | "reopen" | "resume" }
  | { action: "grant" | "revoke"; target: string; revision: number };
export async function changeSession(
  user: Identity,
  room: Snapshot,
  change: Change,
) {
  check(!room.shared);
  const path = sessionPath(room.sid);
  const key = crypto.randomUUID();
  if ("target" in change) {
    check(validMember(change.target));
    const grant = change.action === "grant";
    const reply = await request(
      path + "/members/" + change.target,
      user,
      grant ? { scope: "view", approve: false } : null,
      key,
      { editRevision: change.revision, method: grant ? "PUT" : "DELETE" },
    );
    if (grant) check(reply.aclRevision === change.revision + 1);
    return;
  }
  const reply = await request(
    path + "/state",
    user,
    { action: change.action },
    key,
    { editRevision: room.revision },
  );
  check(
    reply.revision === room.revision + 1 &&
      reply.state === (change.action === "archive" ? "archived" : "active"),
  );
}
