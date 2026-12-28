import {
  current,
  Failure,
  id,
  IdentityChanged,
  request,
  text,
  type Identity,
} from "./api";
import { check, projectList, rows, sequence } from "./sessions";

export const roles = ["Admin", "Member", "Viewer"] as const;
export const scopes = [
  "view",
  "execute",
  "gitWrite",
  "executeAndGitWrite",
] as const;
type Role = (typeof roles)[number];
type Scope = (typeof scopes)[number];
type Data = Record<string, unknown>;

function timestamp(value: unknown) {
  const ms = sequence(value) * 1000;
  check(ms <= 8.64e15);
  return ms;
}
function revision(value: unknown) {
  const n = sequence(value);
  check(n > 0);
  return n;
}
function code(value: unknown) {
  const s = text(value);
  check(/^[a-zA-Z][a-zA-Z0-9._]{0,63}$/.test(s));
  return s;
}
// Keep the canonical ID for every action, even when a name needs display escaping.
export function displayName(name: string) {
  return name.replace(/\p{Bidi_Control}/gu, "�");
}
function account(row: Data) {
  const role = roles.find((r) => r === row.role);
  const name = text(row.username);
  check(
    role &&
      typeof row.disabled === "boolean" &&
      name.length <= 256 &&
      !/\p{Cc}/u.test(name),
  );
  return {
    id: id(row.userId),
    name: displayName(name),
    role,
    disabled: row.disabled,
    revision: revision(row.revision),
  };
}
function entry(row: Data) {
  const scope = scopes.find((s) => s === row.scope);
  check(scope);
  return { id: id(row.userId), scope };
}
function device(row: Data) {
  check(
    (row.clientKind === "cli" || row.clientKind === "web") &&
      typeof row.current === "boolean",
  );
  const created = timestamp(row.createdAt),
    expires = timestamp(row.expiresAt);
  check(expires > created);
  return {
    id: id(row.loginId),
    device: id(row.deviceId),
    kind: row.clientKind,
    current: row.current,
    created,
    expires,
  };
}
function decision(row: Data, server: string) {
  check(
    row.serverId === server &&
      ["allowed", "denied", "restricted"].some((d) => d === row.decision),
  );
  return {
    id: id(row.eventId),
    action: code(row.action),
    decision: code(row.decision),
    reason: code(row.reason),
    at: timestamp(row.recordedAt),
    actor: row.actorId === null ? null : id(row.actorId),
    request: id(row.requestId),
    device: row.deviceId === undefined ? null : id(row.deviceId),
    login: row.loginId === undefined ? null : id(row.loginId),
    target: row.targetId === undefined ? null : id(row.targetId),
    project: row.projectId === undefined ? null : id(row.projectId),
  };
}

function page<T extends { id: string }>(
  raw: Data,
  parse: (r: Data) => T,
  audit = false,
) {
  check(
    raw.sharedHostRequiresTrust === true &&
      Array.isArray(raw.items) &&
      raw.items.length <= 64,
  );
  const items = rows(raw.items).map(parse);
  check(new Set(items.map((r) => r.id)).size === items.length);
  const next = raw.nextCursor === undefined ? null : text(raw.nextCursor);
  if (next)
    check(
      items.length === 64 &&
        (audit
          ? /^\d{1,19}\.[0-9a-f]{32}\.(?:[1-9]|10)\.\d{1,19}$/.test(next)
          : items.at(-1)?.id === next),
    );
  return { items, next };
}

export const accounts = (data: Data) => page(data, account);
export const devices = (data: Data) => page(data, device);
export const auditPage = (data: Data, server: string) =>
  page(data, (r) => decision(r, server), true);

type Account = ReturnType<typeof account>;
export type Query =
  | { area: "accounts"; project?: string }
  | { area: "devices"; owner: Account | null }
  | { area: "audit" };

export type Plan =
  | { action: "role"; account: Account; role: Role }
  | { action: "disable"; account: Account }
  | {
      action: "membership";
      account: Account;
      project: string;
      name: string;
      revision: number;
      scope: Scope | null;
    }
  | {
      action: "revokeDevice";
      owner: Account | null;
      device: ReturnType<typeof device>;
    };

function devicePath(owner: Account | null) {
  return owner ? "users/" + id(owner.id) + "/devices" : "devices";
}

export async function membership(
  user: Identity,
  project: string,
  signal: AbortSignal,
) {
  await current(user);
  let acl: number | null = null;
  const grants = new Map<string, Scope>();
  let next: string | null = null;
  for (let i = 0; i < 100; i++) {
    const path =
      "projects/" +
      id(project) +
      "/members" +
      (next ? "?cursor=" + id(next) : "");
    const raw = await request(
      path,
      user,
      undefined,
      undefined,
      undefined,
      signal,
    );
    const members = page(raw, entry);
    const observed = revision(raw.aclRevision);
    if (acl !== null && acl !== observed) throw new Failure(409);
    acl = observed;
    for (const item of members.items) {
      check(!grants.has(item.id));
      grants.set(item.id, item.scope);
    }
    next = members.next;
    if (!next) break;
  }
  check(!next && acl !== null);
  await current(user);
  return { acl, grants };
}

export async function load(
  user: Identity,
  query: Query,
  cursor: string | null,
  signal: AbortSignal,
) {
  const read = (path: string, after: string | null = cursor) =>
    request(
      path + (after ? "?cursor=" + after : ""),
      user,
      undefined,
      undefined,
      undefined,
      signal,
    );
  await current(user);
  if (query.area === "accounts") {
    let data;
    try {
      data = accounts(await read("users"));
    } catch (error) {
      if (
        !(error instanceof Failure) ||
        error.status !== 403 ||
        error instanceof IdentityChanged
      )
        throw error;
      await current(user);
      const own = devices(await read("devices", null));
      await current(user);
      return { area: "devices" as const, admin: false, owner: null, ...own };
    }
    const projects = await projectList(user, signal);
    const project = projects.find((p) => p.id === query.project);
    const { acl, grants } = project
      ? await membership(user, project.id, signal)
      : { acl: null, grants: new Map<string, Scope>() };
    await current(user);
    return {
      area: "accounts" as const,
      ...data,
      projects,
      project,
      acl,
      grants,
      admin: true,
    };
  }
  if (query.area === "devices") {
    const data = devices(await read(devicePath(query.owner)));
    await current(user);
    return {
      area: "devices" as const,
      ...data,
      admin: query.owner !== null,
      owner: query.owner,
    };
  }
  const data = auditPage(await read("audit"), user.serverId);
  await current(user);
  return { area: "audit" as const, ...data, admin: true };
}
export type View = Awaited<ReturnType<typeof load>>;

export async function apply(
  user: Identity,
  plan: Plan,
  proof: string | null,
  signal: AbortSignal,
) {
  const key = crypto.randomUUID();
  if (plan.action === "membership") {
    const data = await request(
      "projects/" + id(plan.project) + "/members/" + id(plan.account.id),
      user,
      plan.scope ? { scope: plan.scope } : null,
      key,
      { method: plan.scope ? "PUT" : "DELETE", editRevision: plan.revision },
      signal,
    );
    if (plan.scope) check(data.aclRevision === plan.revision + 1);
  } else {
    check(proof);
    if (plan.action === "revokeDevice") {
      await request(
        devicePath(plan.owner) + "/" + id(plan.device.id),
        user,
        null,
        key,
        { method: "DELETE", editRevision: null, recentAuth: proof },
        signal,
      );
    } else {
      const result = await request(
        "users/" + id(plan.account.id),
        user,
        plan.action === "role" ? { role: plan.role } : { disabled: true },
        key,
        {
          method: "PATCH",
          editRevision: plan.account.revision,
          recentAuth: proof,
        },
        signal,
      );
      check(result.updated === true);
    }
  }
}
