import { id, record, request, type Identity } from "./api";
import {
  check,
  checkAcpTarget,
  checkGrokTarget,
  checkAgyTarget,
  checkClaudeTarget,
  checkRpiTarget,
  create,
  rows,
  safeText,
  sequence,
  snapshot,
} from "./sessions";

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
export type Target = {
  id: string;
  workspaceId: string;
  name: string;
  managed?: boolean;
};
export type Profile = {
  serviceRevision?: number | undefined;
  slot: number;
  revision: number;
  name: string;
  model: string;
  effort: string;
};
export type Choice = { action: "save" | "select"; profile: Profile };
export const agentNames = {
  codex: "Codex",
  rpi: "RPi",
  claude: "Claude Code",
  pi: "Pi",
  grok: "Grok",
  agy: "AGY",
  acp: "ACP",
};
export type Provider = keyof typeof agentNames;

function grokConfiguration(raw: unknown) {
  const view = record(raw);
  check(
    Object.keys(view).length === 7 && typeof view.projectTrusted === "boolean",
  );
  const count = (key: string) => {
    const n = sequence(view[key]);
    check(n <= 65535);
    return n;
  };
  return {
    projectTrusted: view.projectTrusted,
    instructions: count("instructions"),
    agents: count("agents"),
    plugins: count("plugins"),
    mcp: count("mcp"),
    hooks: count("hooks"),
    skills: count("skills"),
  };
}

// Adapter transport support, distinct from the current turn's effective features.
export function parseComposer(raw: unknown) {
  if (raw === undefined) return;
  const {
    project,
    device,
    catalogModels,
    profileSlots,
    optionalReads,
    plan,
    bang,
    syntax,
    forkBeforeUser,
    handoffTargets,
    handoffEffort,
  } = record(raw);
  check(
    (syntax === undefined || typeof syntax === "string") &&
      (forkBeforeUser === undefined || typeof forkBeforeUser === "boolean"),
  );
  check(
    (bang === undefined || typeof bang === "boolean") &&
      (handoffEffort == null || typeof handoffEffort === "string"),
  );
  check(handoffTargets === undefined || Array.isArray(handoffTargets));
  const targets = handoffTargets?.filter(
    (key: unknown): key is Provider =>
      typeof key === "string" && Object.hasOwn(agentNames, key),
  );
  check(
    (profileSlots === undefined || typeof profileSlots === "boolean") &&
      typeof project === "boolean" &&
      typeof device === "boolean" &&
      typeof catalogModels === "boolean" &&
      typeof optionalReads === "boolean" &&
      typeof plan === "boolean",
  );
  return {
    project,
    device,
    catalogModels,
    profileSlots,
    optionalReads,
    sessionApprovals: record(raw).sessionApprovals === true,
    plan,
    bang,
    syntax,
    forkBeforeUser,
    handoffTargets: targets,
    handoffEffort,
  };
}

export function parseNative(
  data: Record<string, unknown>,
  workspaceId: string,
  provider: Provider = "codex",
) {
  const { status, git, canManage } = data;
  check(
    data.grokHost === undefined || (provider === "grok" && canManage === true),
  );
  const revision =
    provider === "acp" && status === "ready"
      ? sequence(data.profileRevision)
      : 0;
  if (provider === "acp" && status === "ready") check(revision > 0);
  check(
    id(data.workspaceId) === workspaceId &&
      typeof git === "boolean" &&
      typeof canManage === "boolean",
  );
  check(
    status === "ready" ||
      status === "missing" ||
      (provider !== "rpi" &&
        provider !== "pi" &&
        (status === "signedOut" || status === "unsupportedLogin")) ||
      ((provider === "rpi" || provider === "pi" || provider === "grok") &&
        status === "missingModel") ||
      status === "unsupported" ||
      status === "unavailable",
  );
  const agyAgents =
    data.agyAgents === undefined
      ? []
      : rows(data.agyAgents).map((row) => {
          const name = safeText(row.name),
            revision = sequence(row.revision);
          check(
            /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(name) &&
              revision >= 2 ** 52,
          );
          return { name, revision };
        });
  check(
    (data.agyRoleCheckFailed === undefined ||
      (provider === "agy" &&
        status === "ready" &&
        data.agyRoleCheckFailed === true &&
        data.agyAgents === undefined)) &&
      (data.agyAgents === undefined ||
        (provider === "agy" && status === "ready")) &&
      agyAgents.length <= 64 &&
      new Set(agyAgents.map((a) => a.name)).size === agyAgents.length &&
      new Set(agyAgents.map((a) => a.revision)).size === agyAgents.length,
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
    const serviceRevision =
      provider === "pi" ||
      ((provider === "codex" || provider === "rpi") &&
        row.serviceRevision != null)
        ? sequence(row.serviceRevision)
        : undefined;
    return {
      id: safeText(row.id),
      inputs,
      efforts,
      defaultEffort,
      serviceRevision,
    };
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
      serviceRevision:
        row.serviceRevision == null ? undefined : sequence(row.serviceRevision),
      name: safeText(row.name),
      model: safeText(row.model),
      effort: safeText(row.effort),
    };
  });
  check(new Set(profiles.map((p) => p.slot)).size === profiles.length);
  if (provider === "pi" || provider === "rpi") {
    check(profiles.length === 0 && models.length <= 512);
    check(status === "ready" || models.length === 0);
    for (const model of models) {
      check(
        ((provider === "rpi" && model.serviceRevision === undefined) ||
          (model.serviceRevision ?? 0) > 1) &&
          !model.inputs.includes("audio") &&
          model.efforts.length <= 64,
      );
      for (const level of model.efforts) checkRpiTarget(model.id, level);
    }
  } else if (provider === "agy") {
    check(
      profiles.length === 0 &&
        models.length <= 512 &&
        (status === "ready" || models.length === 0),
    );
    for (const model of models) {
      check(
        model.inputs.length === 1 &&
          model.efforts.length <= 2 &&
          model.efforts.includes("default"),
      );
      for (const level of model.efforts) checkAgyTarget(model.id, level);
    }
  } else if (provider === "grok") {
    check(
      profiles.length === 0 &&
        models.length <= 512 &&
        (status === "ready" || models.length === 0),
    );
    for (const model of models) {
      check(
        model.inputs.length === 1 &&
          model.defaultEffort === "default" &&
          model.efforts[0] === "default",
      );
      for (const level of model.efforts) checkGrokTarget(model.id, level);
    }
  } else if (provider !== "codex") {
    check(
      profiles.length === 0 && models.length === (status === "ready" ? 1 : 0),
    );
    const model = models[0];
    if (model) {
      check(
        model.inputs.length === 1 &&
          (provider === "claude" || model.efforts.length === 1),
      );
      if (provider === "acp") {
        checkAcpTarget(model.id, model.defaultEffort);
      } else {
        check(model.defaultEffort === "default");
        for (const level of model.efforts) checkClaudeTarget(model.id, level);
      }
    }
  }
  const composer = parseComposer(data.composer);
  return {
    provider,
    profileSlots:
      composer?.profileSlots ??
      (profiles.length > 0 || composer?.catalogModels === true),
    composer,
    revision,
    agyAgents,
    agyRoleCheckFailed: data.agyRoleCheckFailed === true,
    grokHost:
      data.grokHost === undefined
        ? undefined
        : grokConfiguration(data.grokHost),
    workspaceTools: data.workspaceTools === true,
    host: safeText(data.host),
    root: safeText(data.root),
    status,
    git,
    canManage,
    models,
    profiles,
    version: data.version == null ? null : safeText(data.version),
  } as const;
}

export type Native = ReturnType<typeof parseNative>;

// Only the identity of a verified creation survives a trip to Settings.
// Never retain a conversation snapshot in the launch draft.
export type LaunchReceipt = Pick<
  Awaited<ReturnType<typeof snapshot>>,
  "sid" | "bindingId" | "epoch" | "revision" | "draftReset"
>;
export async function openNative(
  user: Identity,
  target: Target,
  native: Native,
  profile: Profile,
  signal: AbortSignal,
  title: string,
  prior: LaunchReceipt | undefined,
) {
  check(validProfile(native, profile));
  const id = profile.slot
    ? native.provider + "-" + profile.slot
    : native.provider;
  const revision =
    (!profile.slot && profile.serviceRevision) || profile.revision || 1;
  const { model, effort } = profile;
  const project = Array.from(target.name).slice(0, 100).join("");
  const started = new Date().toISOString().slice(0, 19).replace("T", " ");
  const sid =
    prior?.sid ??
    (await create(
      user,
      target.workspaceId,
      { id, model, revision },
      { effort, title: title.trim() || project + " · " + started + " UTC" },
      signal,
      target.managed ? target.id : undefined,
    ));
  signal.throwIfAborted();
  const room = await snapshot(user, sid);
  check(
    (!prior ||
      (room.bindingId === prior.bindingId &&
        room.epoch === prior.epoch &&
        room.revision === prior.revision &&
        room.draftReset === prior.draftReset)) &&
      !room.shared &&
      !room.archived &&
      room.profile === id &&
      room.profileRevision === revision &&
      room.native?.provider === native.provider &&
      room.native.model === model &&
      room.native.effort === effort &&
      room.native.host === native.host &&
      room.native.root === native.root,
  );
  return room;
}

export function validProfile(native: Native, profile: Profile) {
  return (
    available(native, profile) &&
    (profile.slot === 0 ||
      matching(native, profile)?.revision === profile.revision)
  );
}

export function available(native: Native, profile: Profile) {
  return (
    native.status === "ready" &&
    (native.provider !== "acp" || native.revision === profile.revision) &&
    (native.provider !== "agy" ||
      profile.revision === 0 ||
      native.agyAgents.some((a) => a.revision === profile.revision)) &&
    native.models.some(
      (m) =>
        m.id === profile.model &&
        (native.provider === "codex"
          ? m.serviceRevision === profile.serviceRevision
          : m.serviceRevision === undefined ||
            m.serviceRevision === profile.revision) &&
        m.efforts.includes(profile.effort),
    )
  );
}

export function matching(native: Native, profile: Profile) {
  return native.profiles.find(
    (p) =>
      p.slot === profile.slot &&
      p.serviceRevision === profile.serviceRevision &&
      p.name === profile.name &&
      p.model === profile.model &&
      p.effort === profile.effort,
  );
}

export async function discover(
  user: Identity,
  target: Target,
  signal: AbortSignal,
  provider: Provider,
  change?: Choice,
) {
  const query = new URLSearchParams();
  if (target.managed && !change)
    query.set("workspaceId", id(target.workspaceId));
  if (provider !== "codex") query.set("provider", provider);
  const path =
    "projects/" + id(target.id) + "/native" + (query.size ? "?" + query : "");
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
  const native = parseNative(data, target.workspaceId, provider);
  if (target.managed) check(native.root === "yiwo-" + target.workspaceId);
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
