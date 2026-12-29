import { useState, useEffect } from "react";
import { Failure, request, type Identity } from "./api";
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
  file: string | null;
  workspace: boolean;
  pending: string | null;
};
type Mode = "ask" | "workspace" | "file";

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
  };
}
export function useGrants(
  user: Identity,
  state: Snapshot,
  ready: boolean,
  supported?: boolean | "waiting",
) {
  const [loaded, set] = useState<Policy>();
  const [issue, recordIssue] = useState<{
    scope: string;
    kind: "unsupported" | "unverified" | "failed" | "uncertain";
  }>();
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
    !!current?.file;
  const problem = issue?.scope === scope ? issue.kind : undefined;
  useEffect(() => {
    if (!enabled || busy || problem) return;
    const abort = new AbortController();
    async function read() {
      try {
        const data = parse(
          await request(
            url,
            user,
            undefined,
            undefined,
            undefined,
            abort.signal,
          ),
          state,
        );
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
    void read();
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
      const { version, policy, project, acl } = current;
      const data = await request(
        url,
        user,
        {
          mode,
          expectedRevision: revision,
          version,
          policy,
          project,
          acl,
          bindingId,
          ...(mode === "file" && { approvalId: controls.approval }),
        },
        crypto.randomUUID(),
        { method: "PUT", editRevision: null },
      );
      const next = parse(data, state);
      if (next.version !== version + 1) throw new Failure(0);
      set(next);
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
