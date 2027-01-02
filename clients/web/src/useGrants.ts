import { useState, useEffect, useRef } from "react";
import { fetchReport } from "./Capabilities";
import { Failure, IdentityChanged, request, type Identity } from "./api";
import type { Snapshot } from "./sessions";

type Policy = {
  sid: string;
  bindingId: string;
  version: number;
  revision: number;
  policy: number;
  acl: number;
  project: number;
  enabled: boolean;
  actions: boolean;
  automatic: boolean;
  action: string | null;
  optional: string | null;
  file: string | null;
  workspace: boolean;
  pending: string | null;
};
type Mode = "ask" | "workspace" | "file" | "automatic" | "action";

function parse(data: Record<string, unknown>, state: Snapshot): Policy {
  const {
    version,
    revision,
    policy,
    acl,
    project,
    enabled,
    file,
    workspace,
    pending,
    actions = false,
    automatic = false,
    action = null,
    optional = null,
  } = data;
  if (
    data.sessionId !== state.sid ||
    data.bindingId !== state.bindingId ||
    typeof version !== "number" ||
    typeof revision !== "number" ||
    typeof policy !== "number" ||
    typeof acl !== "number" ||
    typeof project !== "number" ||
    ![version, revision, policy, project, acl].every(
      (n) => Number.isSafeInteger(n) && n >= 0,
    ) ||
    typeof actions !== "boolean" ||
    typeof automatic !== "boolean" ||
    !(action === null || typeof action === "string") ||
    !(optional === null || typeof optional === "string") ||
    ((automatic || action !== null) &&
      (!actions || workspace || file !== null)) ||
    (automatic && action !== null) ||
    typeof enabled !== "boolean" ||
    typeof workspace !== "boolean" ||
    !(file === null || typeof file === "string") ||
    !(pending === null || typeof pending === "string") ||
    (workspace && file !== null) ||
    (!enabled && (workspace || file !== null))
  )
    throw new Failure(0);
  return {
    sid: state.sid,
    bindingId: state.bindingId,
    version,
    revision,
    policy,
    acl,
    project,
    enabled,
    file,
    workspace,
    pending,
    actions,
    automatic,
    action,
    optional,
  };
}
async function update(
  user: Identity,
  state: Snapshot,
  current: Policy,
  mode: Mode,
) {
  const { sid, bindingId, revision, controls } = state;
  const { version, policy, project, acl } = current;
  if (
    current.sid !== sid ||
    current.bindingId !== bindingId ||
    current.revision !== revision
  )
    throw new Failure(409);
  const next = parse(
    await request(
      "sessions/" + sid + "/read-grants",
      user,
      {
        mode,
        expectedRevision: revision,
        version,
        policy,
        project,
        acl,
        bindingId,
        ...((mode === "file" || mode === "action") && {
          approvalId: controls.approval,
        }),
      },
      crypto.randomUUID(),
      { method: "PUT", editRevision: null },
    ),
    state,
  );
  if (next.version !== version + 1 || (mode === "automatic" && !next.automatic))
    throw new Failure(0);
  return next;
}

async function readPolicy(
  user: Identity,
  state: Snapshot,
  signal: AbortSignal,
) {
  return parse(
    await request(
      "sessions/" + state.sid + "/read-grants",
      user,
      undefined,
      undefined,
      undefined,
      signal,
    ),
    state,
  );
}

// Prepare only explicitly offered grants. A slow discovery must not keep
// the previous conversation on screen for the full request timeout.
export async function prepareAccess(user: Identity, state: Snapshot) {
  const signal = AbortSignal.timeout(450);
  let report;
  try {
    report = await fetchReport(user, state, "", signal);
    if (!(report.composer?.sessionApprovals || report.composer?.optionalReads))
      return { report };
    const policy = await readPolicy(user, state, signal);
    return { report, policy };
  } catch (error) {
    if (
      error instanceof IdentityChanged ||
      (error instanceof Failure && error.status === 401)
    )
      throw error;
    if (report) return { report, failed: !signal.aborted };
    return undefined;
  }
}

export async function authorizeNew(
  user: Identity,
  state: Snapshot,
  signal: AbortSignal,
) {
  const current = await readPolicy(user, state, signal);
  if (
    signal.aborted ||
    !current.actions ||
    current.version !== 0 ||
    state.active ||
    state.through ||
    current.revision !== state.revision
  )
    throw new Failure(409);
  await update(user, state, current, "automatic");
}

export function useGrants(
  user: Identity,
  state: Snapshot,
  ready: boolean,
  supported?: boolean | "waiting",
  prepared?: Awaited<ReturnType<typeof prepareAccess>>,
) {
  const [loaded, set] = useState<Policy | undefined>(prepared?.policy);
  const seeded = useRef(prepared?.policy);
  const [busy, wait] = useState(false);
  const [retry, reload] = useState(0);
  const { sid, bindingId, revision, controls } = state;
  const current =
    loaded?.sid === sid && loaded.bindingId === bindingId ? loaded : undefined;
  const url = "sessions/" + sid + "/read-grants";
  const scope = JSON.stringify([sid, bindingId, revision, supported]);
  // The caller supplies the live, binding-scoped offer. Older servers can
  // answer the read-only probe directly when that field is absent.
  const enabled =
    (supported !== false && supported !== "waiting") ||
    !!current?.workspace ||
    !!current?.file ||
    !!current?.action ||
    !!current?.automatic;
  const [issue, recordIssue] = useState<
    | {
        scope: string;
        kind: "unsupported" | "unverified" | "failed" | "uncertain";
      }
    | undefined
  >(() => (prepared?.failed ? { scope, kind: "failed" } : undefined));
  const problem = issue?.scope === scope ? issue.kind : undefined;
  useEffect(() => {
    if (!enabled || busy || problem) return;
    const abort = new AbortController();
    async function read() {
      try {
        const data = await readPolicy(user, state, abort.signal);
        if (!abort.signal.aborted) {
          set((old) =>
            JSON.stringify(old) === JSON.stringify(data) ? old : data,
          );
          recordIssue(undefined);
        }
      } catch (error) {
        if (!abort.signal.aborted) {
          const status = error instanceof Failure ? error.status : 0;
          const legacy = supported === undefined && !current;
          recordIssue({
            scope,
            kind:
              legacy && [404, 422].includes(status)
                ? "unsupported"
                : legacy && status === 403
                  ? "unverified"
                  : "failed",
          });
          set(undefined);
        }
      }
    }
    if (seeded.current?.revision !== revision) void read();
    seeded.current = undefined;
    const refresh = () => reload((x) => x + 1);
    window.addEventListener("focus", refresh);
    const timer = window.setInterval(() => {
      if (!document.hidden) refresh();
    }, 15000);
    return () => {
      abort.abort();
      window.removeEventListener("focus", refresh);
      clearInterval(timer);
    };
  }, [enabled, scope, url, user, controls.approval, busy, retry, problem]);
  const live = ready && !busy && current && current.revision === revision;
  async function change(mode: Mode) {
    if (!current || !live) return;
    wait(true);
    recordIssue(undefined);
    try {
      set(await update(user, state, current, mode));
    } catch {
      set(undefined);
      recordIssue({ scope, kind: "uncertain" });
    } finally {
      wait(false);
    }
  }
  return {
    current: enabled && current?.revision === revision ? current : undefined,
    live: enabled && live,
    change,
    busy,
    uncertain: problem === "uncertain",
    failed: problem === "failed",
    unverified: problem === "unverified",
    refreshingDefault:
      !!current &&
      !current.automatic &&
      !current.action &&
      !current.workspace &&
      !current.file,
    checking:
      !problem &&
      ((supported === "waiting" && !current) ||
        (enabled && (!current || current.revision !== revision))),
    enabled: enabled && problem !== "unsupported" && problem !== "unverified",
    retry: () => {
      recordIssue(undefined);
      reload((n) => n + 1);
    },
  };
}
