import { id, request, type Identity } from "./api";
import { check, create, rows, safeText, sequence, snapshot } from "./sessions";

export async function browse(
  user: Identity,
  path: string,
  signal: AbortSignal,
) {
  const data = await request(
    "projects/directories",
    user,
    { path },
    crypto.randomUUID(),
    { editRevision: null },
    signal,
  );
  check(
    data.path === path &&
      typeof data.git === "boolean" &&
      Array.isArray(data.directories) &&
      data.directories.length <= 200,
  );
  const directories = data.directories.map(safeText);
  check(
    new Set(directories).size === directories.length &&
      directories.every(
        (name) => name !== "." && name !== ".." && !/[\\/]/.test(name),
      ),
  );
  return { host: safeText(data.host), path, git: data.git, directories };
}

export type Directory = Awaited<ReturnType<typeof browse>>;
export type Target = { id: string; workspaceId: string; name: string };
export type Profile = {
  slot: number;
  revision: number;
  name: string;
  model: string;
  effort: string;
};
export type Choice = { action: "save" | "select"; profile: Profile };

export function parseNative(
  data: Record<string, unknown>,
  workspaceId: string,
) {
  const { status, git, canManage } = data;
  check(
    id(data.workspaceId) === workspaceId &&
      typeof git === "boolean" &&
      typeof canManage === "boolean",
  );
  check(
    status === "ready" ||
      status === "missing" ||
      status === "signedOut" ||
      status === "unsupportedLogin" ||
      status === "unsupported" ||
      status === "unavailable",
  );
  const models = rows(data.models).map((row) => {
    check(Array.isArray(row.efforts) && Array.isArray(row.inputs));
    const inputs = row.inputs.map((item: unknown) => {
      check(item === "text" || item === "image" || item === "audio");
      return item;
    });
    check(inputs.includes("text") && new Set(inputs).size === inputs.length);
    const efforts = row.efforts.map(safeText);
    const defaultEffort = safeText(row.defaultEffort);
    check(
      efforts.includes(defaultEffort) &&
        new Set(efforts).size === efforts.length,
    );
    return { id: safeText(row.id), inputs, efforts, defaultEffort };
  });
  check(
    new Set(models.map((m) => m.id)).size === models.length &&
      (status !== "ready" || models.length > 0),
  );
  const profiles = rows(data.profiles).map((row) => {
    const slot = sequence(row.slot),
      revision = sequence(row.revision);
    check((slot === 1 || slot === 2) && revision > 0);
    return {
      slot,
      revision,
      name: safeText(row.name),
      model: safeText(row.model),
      effort: safeText(row.effort),
    };
  });
  check(new Set(profiles.map((p) => p.slot)).size === profiles.length);
  return {
    host: safeText(data.host),
    root: safeText(data.root),
    status,
    git,
    canManage,
    models,
    profiles,
    version: data.version === null ? null : safeText(data.version),
  } as const;
}

export type Native = ReturnType<typeof parseNative>;

export async function createCodex(
  user: Identity,
  target: Target,
  native: Native,
  profile: Profile,
  signal: AbortSignal,
) {
  check(
    available(native, profile) &&
      (profile.slot === 0 ||
        matching(native, profile)?.revision === profile.revision),
  );
  const id = profile.slot ? "codex-" + profile.slot : "codex";
  const revision = profile.slot ? profile.revision : 1;
  const { model, effort } = profile;
  const project = Array.from(target.name).slice(0, 100).join("");
  const started = new Date().toISOString().slice(0, 19).replace("T", " ");
  const sid = await create(
    user,
    target.workspaceId,
    { id, model, revision },
    { effort, title: project + " · " + started + " UTC" },
    signal,
  );
  signal.throwIfAborted();
  const room = await snapshot(user, sid);
  check(
    !room.shared &&
      !room.archived &&
      room.profile === id &&
      room.profileRevision === revision &&
      room.codex?.model === model &&
      room.codex.effort === effort &&
      room.codex.host === native.host &&
      room.codex.root === native.root,
  );
  return room;
}

export function available(native: Native, profile: Profile) {
  return (
    native.status === "ready" &&
    native.models.some(
      (m) => m.id === profile.model && m.efforts.includes(profile.effort),
    )
  );
}

export function matching(native: Native, profile: Profile) {
  return native.profiles.find(
    (p) =>
      p.slot === profile.slot &&
      p.name === profile.name &&
      p.model === profile.model &&
      p.effort === profile.effort,
  );
}

export async function discover(
  user: Identity,
  target: Target,
  signal: AbortSignal,
  change?: Choice,
) {
  const path = "projects/" + id(target.id) + "/native";
  const data = change
    ? await request(
        path,
        user,
        {
          action: change.action,
          workspaceId: target.workspaceId,
          ...change.profile,
        },
        crypto.randomUUID(),
        { editRevision: null },
        signal,
      )
    : await request(path, user, undefined, undefined, undefined, signal);
  const native = parseNative(data, target.workspaceId);
  if (change && native.status === "ready") {
    const { profile, action } = change;
    check(available(native, profile));
    if (profile.slot !== 0 || action === "save") {
      const saved = matching(native, profile);
      check(
        saved &&
          saved.revision === profile.revision + (action === "save" ? 1 : 0),
      );
    }
  }
  return native;
}
