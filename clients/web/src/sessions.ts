import { Failure, id, record, request, text, type Identity } from "./api";

type Data = Record<string, unknown>;
export function check(condition: unknown): asserts condition {
  if (!condition) throw new Failure(0);
}
export function sequence(n: unknown) {
  check(typeof n === "number" && Number.isSafeInteger(n) && n >= 0);
  return n;
}
export function rows(items: unknown) {
  check(Array.isArray(items));
  return items.map(record);
}

function project(data: Data) {
  return { id: id(data.id), name: text(data.name) };
}
function workspace(data: Data) {
  check(typeof data.execute === "boolean");
  return { id: id(data.id), execute: data.execute };
}
function profile(data: Data) {
  const models = data.models;
  check(typeof data.available === "boolean" && Array.isArray(models));
  // M2 profiles bind one server-selected model.
  check(!data.available || models.length === 1);
  return {
    id: text(data.id),
    model: data.available ? text(models[0]) : null,
    remedy: data.available ? null : text(data.remedy),
  };
}
function card(data: Data) {
  return {
    id: id(data.id),
    workspaceId: id(data.workspaceId),
    title: text(data.title),
    profileId: data.profileId === undefined ? null : text(data.profileId),
    model: data.model === undefined ? null : text(data.model),
  };
}
async function list<T extends { id: string }>(
  user: Identity,
  path: string,
  parse: (data: Data) => T,
) {
  let cursor = "";
  const seen = new Set<string>();
  const result: T[] = [];
  for (let i = 0; i < 100; i++) {
    const page = await request(
      path + (cursor ? "?cursor=" + cursor : ""),
      user,
    );
    for (const entry of rows(page.items)) {
      const item = parse(entry);
      check(!seen.has(item.id));
      seen.add(item.id);
      result.push(item);
    }
    if (page.nextCursor === null) return result;
    cursor = id(page.nextCursor);
    check(result.at(-1)?.id === cursor);
  }
  throw new Failure(0);
}
export async function library(user: Identity) {
  const [projects, sessions] = await Promise.all([
    list(user, "projects", project),
    list(user, "sessions", card),
  ]);
  return { projects, sessions: sessions.filter((s) => s.profileId && s.model) };
}
export async function choices(user: Identity, projectId: string) {
  const path = "projects/" + id(projectId);
  const spaces = await list(user, path + "/workspaces", workspace);
  const profiles = spaces.some((s) => s.execute)
    ? await list(user, path + "/profiles", profile)
    : [];
  return { spaces, profiles };
}
export async function create(
  user: Identity,
  workspaceId: string,
  profileId: string,
) {
  const result = card(
    await request(
      "sessions",
      user,
      { workspaceId, profileId },
      crypto.randomUUID(),
    ),
  );
  check(result.workspaceId === workspaceId && result.profileId === profileId);
  return result.id;
}
function message(data: Data) {
  check(typeof data.text === "string");
  return { itemId: text(data.itemId), role: text(data.role), text: data.text };
}
export function parseSnapshot(data: Data, server: string, sid: string) {
  check(data.serverId === server && data.sessionId === sid);
  const binding = record(data.binding);
  return {
    sid,
    epoch: text(data.epoch),
    profile: text(binding.profileId),
    through: sequence(data.throughSeq),
    revision: sequence(data.revision),
    messages: [...rows(data.recentItems), ...rows(data.openItems)]
      .filter((item) => item.kind === "message")
      .map(message),
  };
}
export async function snapshot(user: Identity, sid: string) {
  return parseSnapshot(
    await request("sessions/" + id(sid) + "/snapshot", user),
    user.serverId,
    sid,
  );
}
export type Library = Awaited<ReturnType<typeof library>>;
export type Choices = Awaited<ReturnType<typeof choices>>;
export type Snapshot = ReturnType<typeof parseSnapshot>;
