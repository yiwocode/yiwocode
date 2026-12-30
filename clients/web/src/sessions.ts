import { fetchReport } from "./Capabilities";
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
  return {
    id: id(data.id),
    name: text(data.name),
    workspaceId: id(data.workspaceId),
  };
}
function workspace(data: Data) {
  check(typeof data.execute === "boolean");
  const managed = data.default === false;
  check(data.default === undefined || typeof data.default === "boolean");
  check(
    (!managed && data.busy === undefined) || typeof data.busy === "boolean",
  );
  if (managed) {
    check(
      typeof data.gitWrite === "boolean" &&
        typeof data.writableOverlap === "boolean" &&
        /^[a-f0-9]{40}$/.test(text(data.expectedOid)),
    );
  }
  return {
    id: id(data.id),
    root: data.root === undefined ? undefined : safeText(data.root),
    branch: managed ? safeText(data.branch) : null,
    expectedOid: managed ? text(data.expectedOid) : null,
    busy: data.busy === true,
    overlap: data.writableOverlap === true,
    execute: data.execute,
    gitWrite: data.gitWrite === true,
  };
}
export function profile(data: Data) {
  const models = data.models;
  check(typeof data.available === "boolean" && Array.isArray(models));
  const revision = sequence(data.revision);
  check(revision > 0);
  check(!data.available || models.length === 1);
  const name = data.name === undefined ? null : text(data.name);
  let edit = null;
  if (data.editRevision !== undefined) {
    const editRevision = sequence(data.editRevision);
    check(
      editRevision >= revision &&
        name &&
        data.adapter === "mock" &&
        data.executable === "mock" &&
        data.available &&
        (models[0] === "compact" || models[0] === "deterministic") &&
        /^mock-[a-z0-9]{1,24}$/.test(text(data.id)) &&
        (data.environment === "standard" || data.environment === "alternate"),
    );
    edit = {
      editRevision,
      name,
      environment: text(data.environment),
      model: text(models[0]),
    };
  }
  return {
    id: text(data.id),
    name,
    edit,
    revision,
    model: data.available ? text(models[0]) : null,
    remedy: data.available ? null : text(data.remedy),
  };
}
function card(data: Data) {
  check(data.shared === undefined || typeof data.shared === "boolean");
  return {
    id: id(data.id),
    workspaceId: id(data.workspaceId),
    ...(data.projectId === undefined ? {} : { projectId: id(data.projectId) }),
    title: text(data.title),
    ...(data.updatedAt !== undefined && {
      updatedAt: sequence(data.updatedAt),
    }),
    lastSeq: sequence(data.lastSeq),
    activity:
      data.state === "archived"
        ? "archived"
        : data.activity === undefined
          ? undefined
          : text(data.activity),
    shared: data.shared === true,
    profileRevision: data.profileRevision,
    profileId: data.profileId === undefined ? null : text(data.profileId),
    model: data.model === undefined ? null : text(data.model),
  };
}
async function list<T extends { id: string }>(
  user: Identity,
  path: string,
  parse: (data: Data) => T,
  signal?: AbortSignal,
) {
  let cursor = "";
  const seen = new Set<string>();
  const result: T[] = [];
  for (let i = 0; i < 100; i++) {
    const page = await request(
      path + (cursor ? "?cursor=" + cursor : ""),
      user,
      undefined,
      undefined,
      undefined,
      signal,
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
export function projectList(user: Identity, signal?: AbortSignal) {
  return list(user, "projects", project, signal);
}
export async function library(user: Identity, signal?: AbortSignal) {
  const [projects, sessions] = await Promise.all([
    projectList(user, signal),
    list(user, "sessions", card, signal),
  ]);
  return { projects, sessions: sessions.filter((s) => s.profileId && s.model) };
}
export async function registerProject(
  user: Identity,
  name: string,
  root: string,
) {
  const result = await request(
    "projects",
    user,
    { name, root },
    crypto.randomUUID(),
  );
  const created = project(result);
  check(
    created.name === name &&
      sequence(result.revision) > 0 &&
      sequence(result.aclRevision) > 0,
  );
  const catalog = await library(user);
  check(
    catalog.projects.some(
      (item) =>
        item.id === created.id &&
        item.workspaceId === created.workspaceId &&
        item.name === name,
    ),
  );
  return { catalog, project: created.id, registered: created.workspaceId };
}
export type Workspace = ReturnType<typeof workspace>;
export async function workspaces(
  user: Identity,
  projectId: string,
  signal?: AbortSignal,
) {
  const result = await list(
    user,
    "projects/" + id(projectId) + "/workspaces",
    workspace,
    signal,
  );
  check(
    result.length <= 33 &&
      result.every((w, i) => (w.branch === null) === (i === 0)),
  );
  return result;
}
export async function choices(user: Identity, projectId: string) {
  const path = "projects/" + id(projectId);
  const spaces = await workspaces(user, projectId);
  const profiles = spaces.some((s) => s.execute)
    ? await list(user, path + "/profiles", profile)
    : [];
  return { spaces, profiles };
}
export async function create(
  user: Identity,
  workspaceId: string,
  selected: Pick<ReturnType<typeof profile>, "id" | "model" | "revision">,
  native?: {
    effort: string;
    title: string;
    forkFrom?: {
      position?: number;
      clear?: boolean;
      sessionId: string;
      bindingId: string;
      revision: number;
    };
  },
  signal?: AbortSignal,
  managedProject?: string,
) {
  const { id: profileId, model, revision: profileRevision } = selected;
  check(model);
  const result = card(
    await request(
      "sessions",
      user,
      { workspaceId, profileId, model, profileRevision, ...native },
      crypto.randomUUID(),
      undefined,
      signal,
    ),
  );
  check(
    !result.shared &&
      result.workspaceId === workspaceId &&
      result.projectId === managedProject &&
      result.profileId === profileId &&
      result.model === model &&
      result.profileRevision === profileRevision,
  );
  return result.id;
}
import { discover, agentNames, type Native, type Profile } from "./native";
export async function destinations(
  user: Identity,
  room: Snapshot,
  signal: AbortSignal,
  selected?: { native: Native; profile: Profile },
) {
  const session = card(
    await request(
      "sessions/" + id(room.sid),
      user,
      undefined,
      undefined,
      undefined,
      signal,
    ),
  );
  check(
    session.id === room.sid &&
      !session.shared &&
      session.profileId === room.profile &&
      session.profileRevision === room.profileRevision,
  );
  const projects = await list(
    user,
    "projects",
    (data) => ({ id: id(data.id), workspace: id(data.workspaceId) }),
    signal,
  );
  if (room.native) {
    if (!selected) return [];
    const { native, profile } = selected;
    const provider = native.provider;
    const report = await fetchReport(user, room, "", signal);
    if (
      !report.composer?.handoffTargets?.includes(provider) ||
      native.host !== room.native.host ||
      native.root !== room.native.root
    )
      return [];
    const targetId =
      session.projectId ??
      projects.find((p) => p.workspace === session.workspaceId)?.id;
    check(targetId);
    const info = await discover(
      user,
      {
        id: targetId,
        name: "",
        workspaceId: session.workspaceId,
        managed: !!session.projectId,
      },
      signal,
      provider,
    );
    // A service change can leave the displayed model name unchanged.
    const model = info.models.find((m) => m.id === profile.model);
    const effort = native.composer?.handoffEffort ?? profile.effort;
    if (
      info.status !== "ready" ||
      info.host !== native.host ||
      info.root !== native.root ||
      !model ||
      (model.serviceRevision ?? 1) !== (profile.revision || 1) ||
      info.composer?.handoffEffort !== native.composer?.handoffEffort ||
      !model.efforts.includes(effort)
    )
      return [];
    return [
      {
        id: provider,
        name: agentNames[provider],
        revision: model.serviceRevision ?? 1,
        model: model.id,
        effort,
        edit: null,
        remedy: null,
      },
    ];
  }
  const match = projects.filter((p) => p.workspace === session.workspaceId);
  const target = match[0];
  check(match.length === 1 && target);
  const options = await list(
    user,
    "projects/" + target.id + "/profiles",
    profile,
    signal,
  );
  return options.filter(
    (p) =>
      p.model &&
      /^mock(-[a-z0-9]{1,24})?$/.test(p.id) &&
      (p.id !== room.profile || p.revision !== room.profileRevision),
  );
}

function token(value: unknown) {
  const string = text(value);
  check(/^[A-Za-z0-9._~-]+$/.test(string));
  return string;
}
export function source(value: unknown) {
  const data = record(value);
  const actor = record(data.actor);
  const who = token(actor.actorId) + "/" + token(actor.clientKind);
  if (data.execution === undefined) return who;
  const exec = record(data.execution);
  return [
    who,
    token(exec.profileId) + "@" + sequence(exec.profileRevision),
    token(exec.provider),
    token(exec.bindingId),
  ].join(" · ");
}
export function turnModel(value: unknown): string | undefined {
  if (value === undefined) return;
  const group = record(value).execution;
  if (group === undefined) return;
  const exec = record(group);
  if (exec.turnModel === undefined) return;
  const model = text(exec.turnModel);
  // Attribution describes a historical turn, independent of the current adapter.
  check(nativeModel(model));
  return model;
}
function message(data: Data, open: boolean) {
  check(data.kind === "message" && typeof data.text === "string");
  return {
    turnModel: turnModel(data.attribution),
    itemId: text(data.itemId),
    turnId: text(data.turnId),
    role: text(data.role),
    text: data.text,
    source:
      !open && data.attribution === undefined ? null : source(data.attribution),
    open,
  };
}
// Only a frozen owner snapshot identifies a candidate. The service must
// still verify its lease generation and durable audit at confirmation.
function resolution(data: Data, active: Data | null, binding: string) {
  if (active?.state !== "unknown" || data.shared || data.state !== "active")
    return null;
  const dispatches = rows(data.dispatches ?? []);
  if (!dispatches.length) return null;
  // A Pi writer can have several live inputs. Only the mock runtime
  // supports manual reconciliation of a frozen dispatch.
  if (record(data.binding).profileId === "pi") return null;
  check(dispatches.length <= 2);
  const seen = new Set<string>();
  let root = false;
  const attempts = dispatches.map((row) => {
    const attemptId = id(row.attemptId);
    const operation = text(row.operation);
    const child = operation === "turn.steer" || operation === "turn.follow_up";
    check(
      !seen.has(attemptId) &&
        id(row.turnId) === active.turnId &&
        id(row.bindingId) === binding,
    );
    seen.add(attemptId);
    if (child) {
      check(
        ["unknown", "completed", "cancelled", "failed"].includes(
          text(row.state),
        ),
      );
    } else {
      check(
        !root &&
          ["turn.start", "queue.add", "queue.update"].includes(operation) &&
          row.state === "unknown",
      );
      root = true;
    }
    return { attemptId, operation, child, frozen: row.state === "unknown" };
  });
  check(root);
  const frozen = attempts.filter((a) => a.frozen);
  return frozen.find((a) => a.child) ?? frozen[0] ?? null;
}

export type ReplyFormat =
  | { kind: "select"; options: string[] }
  | { kind: "confirm" | "editor" | "input" };

function replyFormat(raw: unknown): ReplyFormat | undefined {
  if (raw === undefined) return;
  const format = record(raw);
  const kind = format.kind;
  if (kind === "select") {
    check(
      Array.isArray(format.options) &&
        format.options.length > 0 &&
        format.options.length <= 64,
    );
    const options = format.options.map((v) => text(v));
    const encoder = new TextEncoder();
    check(
      options.every(
        (s) =>
          s.trim() &&
          !s.includes("\n") &&
          !s.includes("\r") &&
          encoder.encode(s).length <= 4096,
      ) &&
        new Set(options).size === options.length &&
        options.reduce((n, s) => n + encoder.encode(s).length, 0) <= 8192,
    );
    return { kind, options };
  }
  check(kind === "editor" || kind === "confirm" || kind === "input");
  return { kind };
}

function controls(
  data: Data,
  active: Data | null,
  binding: string,
  nativeDecision: boolean,
) {
  const pending = (key: string) => {
    const requests = rows(data[key] === undefined ? [] : data[key]);
    check(requests.length <= 1);
    for (const item of requests) {
      check(
        active &&
          item.turnId === active.turnId &&
          ["waiting_approval", "waiting_input"].includes(text(active.state)),
      );
    }
    return requests[0];
  };
  const approval = pending("approvals");
  const input = pending("inputs");
  const questionCount =
    input?.questionCount === undefined ? 1 : sequence(input.questionCount);
  const format = replyFormat(input?.replyFormat);
  if (format) check(nativeDecision && questionCount === 1);
  if (input && nativeDecision) {
    check(
      active?.state === "waiting_input" &&
        questionCount > 0 &&
        questionCount <= 8,
    );
    const prompt = text(input.prompt);
    check(prompt.trim() && new TextEncoder().encode(prompt).length <= 16384);
  }
  let canAllow = false;
  let detail: string | null = null;
  if (approval) {
    check(
      approval.canRespond === true &&
        Array.isArray(approval.options) &&
        approval.options.includes("deny") &&
        ((approval.options.length === 2 &&
          approval.options.includes("allow")) ||
          (nativeDecision && approval.options.length === 1)),
    );
    if (nativeDecision) {
      check(active?.state === "waiting_approval");
      detail = text(approval.detail);
      check(detail.trim());
    }
    canAllow = approval.options.includes("allow");
  }
  const queue = rows(data.queue === undefined ? [] : data.queue).map((row) => {
    const state = token(row.state);
    check(
      (row.bindingId === binding ||
        (state === "blocked" && id(row.bindingId))) &&
        ["queued", "claimed", "attempting", "blocked", "unknown"].includes(
          state,
        ),
    );
    const revision = sequence(row.revision);
    check(revision > 0 && revision <= sequence(data.revision));
    return {
      entryId: token(row.entryId),
      text: row.text === undefined ? undefined : text(row.text),
      revision,
      state,
      source: source(row.attribution),
    };
  });
  check(
    queue.length <= 64 &&
      new Set(queue.map((q) => q.entryId)).size === queue.length,
  );
  const live = active?.liveActions === undefined ? [] : active.liveActions;
  check(
    Array.isArray(live) &&
      live.length <= 2 &&
      new Set(live).size === live.length &&
      live.every(
        (value) => value === "turn.steer" || value === "turn.follow_up",
      ),
  );
  check(!live.length || active?.state === "running");
  check(
    active?.platformQueue === undefined ||
      typeof active.platformQueue === "boolean",
  );
  const platformQueue = active?.platformQueue === true;
  check(!data.shared || (!queue.length && !live.length && !platformQueue));
  return {
    queue,
    platformQueue,
    resolution: resolution(data, active, binding),
    blocksStart: queue.some(
      (entry) => entry.state === "queued" || entry.state === "claimed",
    ),
    steer: live.includes("turn.steer"),
    followUp: live.includes("turn.follow_up"),
    approval: approval ? token(approval.approvalId) : null,
    canAllow,
    detail,
    input: input
      ? {
          id: token(input.inputId),
          prompt: text(input.prompt),
          questionCount,
          ...(format && { replyFormat: format }),
        }
      : null,
  };
}

export function safeText(value: unknown) {
  const result = text(value);
  check(!/[\p{Cc}\p{Bidi_Control}]/u.test(result));
  return result;
}

export function checkAcpTarget(model: string, effort: string) {
  if (model.includes("/")) checkProviderModel(model);
  else check(nativeModel(model));
  check(effort === "default");
}
export function nativeModel(id: string) {
  return /^[A-Za-z0-9._/:@+][A-Za-z0-9._/:@+-]{0,127}$/u.test(id);
}

export function checkGrokTarget(model: string, effort: string) {
  check(
    nativeModel(model) &&
      [
        "default",
        "none",
        "minimal",
        "low",
        "medium",
        "high",
        "xhigh",
        "max",
      ].includes(effort),
  );
}
export function checkAgyTarget(model: string, effort: string) {
  check(
    nativeModel(model) &&
      ["default", "none", "low", "medium", "high", "xhigh", "max"].includes(
        effort,
      ),
  );
}
export function checkClaudeTarget(model: string, effort: string) {
  check(
    nativeModel(model) &&
      ["default", "low", "medium", "high", "xhigh", "max"].includes(effort),
  );
}

function checkProviderModel(model: string) {
  const parts = model.split("/");
  check(
    model.length <= 128 &&
      parts.length >= 2 &&
      /^[A-Za-z0-9._][A-Za-z0-9._-]*$/.test(parts[0] ?? "") &&
      parts.slice(1).every(nativeModel),
  );
}

export function checkRpiTarget(model: string, effort: string) {
  checkProviderModel(model);
  check(/^[A-Za-z0-9][A-Za-z0-9-]{0,31}$/.test(effort));
}

function nativeTarget(binding: Data) {
  const profile = text(binding.profileId);
  const rpi = profile === "rpi" || profile === "pi";
  if (
    !rpi &&
    profile !== "acp" &&
    profile !== "grok" &&
    profile !== "agy" &&
    profile !== "claude" &&
    !/^codex(?:-[12])?$/.test(profile)
  )
    return null;
  const provider: "rpi" | "pi" | "codex" | "claude" | "grok" | "agy" | "acp" =
    rpi ||
    profile === "acp" ||
    profile === "grok" ||
    profile === "agy" ||
    profile === "claude"
      ? profile
      : "codex";
  const revision = sequence(binding.profileRevision);
  check(
    binding.provider === provider &&
      (provider === "codex" || provider === "acp" || rpi
        ? revision > 0
        : revision === 1 || (provider === "agy" && revision >= 2 ** 52)),
  );
  const model = safeText(binding.model);
  const effort = safeText(binding.effort);
  if (provider === "acp") checkAcpTarget(model, effort);
  if (provider === "grok") checkGrokTarget(model, effort);
  if (provider === "agy") checkAgyTarget(model, effort);
  if (provider === "claude") checkClaudeTarget(model, effort);
  if (rpi) checkRpiTarget(model, effort);
  return {
    provider,
    host: safeText(binding.host),
    root: safeText(binding.root),
    model,
    effort,
  } as const;
}

export function parseSnapshot(data: Data, server: string, sid: string) {
  check(data.serverId === server && data.sessionId === sid);
  check(
    data.state === undefined ||
      data.state === "active" ||
      data.state === "archived",
  );
  check(data.shared === undefined || typeof data.shared === "boolean");
  const binding = record(data.binding);
  // Shared timelines deliberately omit host paths and execution metadata.
  const native = data.shared ? null : nativeTarget(binding);
  const handoff = data.handoff == null ? null : record(data.handoff);
  if (handoff)
    check(
      !data.shared &&
        ["previewed", "confirmed", "unknown"].includes(text(handoff.state)),
    );
  const active = data.activeTurn === null ? null : record(data.activeTurn);
  const messages = [
    ...rows(data.recentItems).map((x) => message(x, false)),
    ...rows(data.openItems).map((x) => message(x, true)),
  ];
  check(new Set(messages.map((m) => m.itemId)).size === messages.length);
  check(messages.every((m) => !m.open || m.turnId === active?.turnId));
  return {
    sid,
    handoff: handoff
      ? {
          state: text(handoff.state),
          mode: text(handoff.mode),
          target: text(handoff.targetProfileId),
          attempt:
            handoff.attemptId === undefined ? null : id(handoff.attemptId),
        }
      : null,
    archived: data.state === "archived",
    native,
    controls: controls(data, active, text(binding.bindingId), !!native),
    shared: data.shared === true,
    epoch: text(data.epoch),
    draftReset: data.draftReset === undefined ? 0 : sequence(data.draftReset),
    profile: text(binding.profileId),
    bindingId: text(binding.bindingId),
    profileRevision: sequence(binding.profileRevision),
    through: sequence(data.throughSeq),
    revision: sequence(data.revision),
    messages,
    active: active
      ? {
          turnId: text(active.turnId),
          state: text(active.state),
          source: source(active.attribution),
          turnModel: turnModel(active.attribution),
        }
      : null,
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

export function draftScope(room: Snapshot) {
  const privateAcp = room.profile === "acp" && room.native?.provider === "acp";
  if (
    (room.archived && !privateAcp) ||
    room.shared ||
    room.profile === "rpi-history"
  )
    return null;
  if (!room.native) return "";
  return JSON.stringify([
    room.epoch,
    room.bindingId,
    room.profile,
    room.profileRevision,
    room.native,
    ...(room.draftReset ? [room.draftReset] : []),
  ]);
}
