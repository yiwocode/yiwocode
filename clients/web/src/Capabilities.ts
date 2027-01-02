import { msg, type Copy } from "./i18n";
import { parseComposer } from "./native";
import { inspections } from "./claudeSession";
import { useEffect, useRef, useState } from "react";
import { Failure, request, record, text, type Identity } from "./api";
import {
  check,
  nativeModel,
  rows as parseRows,
  type Snapshot,
} from "./sessions";
import { agyHost } from "./agyHost";
import { promptResources, type PromptResource } from "./promptResource";
import { sessionTree } from "./sessionTree";
import { claudeSession, lookupQuery } from "./claudeSession";

type Feature = { reported: string; integration: string; effective: string };
type TurnDefaults = {
  hostTools?: string[] | undefined;
  retry: boolean;
  autoCompact: boolean;
  steer: "one-at-a-time" | "all";
  followUp: "one-at-a-time" | "all";
};
type Report = {
  effort: string;
  composer?: ReturnType<typeof parseComposer>;
  state: string;
  agyRole?: { state: string; name?: string } | undefined;
  grokPlan?: boolean;
  grokContext?: { used: number; limit: number } | undefined;
  agyHost?: ReturnType<typeof agyHost> | undefined;
  defaults?: TurnDefaults | undefined;
  resources?: PromptResource[] | undefined;
  turnCycle?: { id: string; efforts: string[] }[] | undefined;
  tree?: ReturnType<typeof sessionTree> | undefined;
  claude?: ReturnType<typeof claudeSession> | undefined;
  observed?: string[] | undefined;
  status: string;
  version: string;
  generation: string;
  literal: boolean;
  features: Map<string, Feature>;
};
function decision(value: unknown) {
  const d = record(value);
  check(["available", "unknown", "unavailable"].includes(text(d.state)));
  return text(d.state);
}
export function parseReport(
  data: Record<string, unknown>,
  state: Snapshot,
): Report {
  check(
    state.native &&
      data.sessionId === state.sid &&
      data.bindingId === state.bindingId &&
      data.profileId === state.profile &&
      data.profileRevision === state.profileRevision &&
      data.model === state.native.model &&
      data.effort === state.native.effort &&
      data.revision === state.revision &&
      data.state === (state.active?.state ?? "idle") &&
      typeof data.literal === "boolean" &&
      (!data.literal || data.status === "ready") &&
      /^[a-f0-9]{64}$/.test(text(data.generation)),
  );
  const catalog = record(data.capabilityCatalog);
  check(catalog.mode === (state.native.provider === "acp" ? "acp" : "native"));
  const features = new Map<string, Feature>();
  const rows = Object.entries(record(catalog.features));
  check(rows.length <= 2048);
  for (const [name, raw] of rows) {
    check(
      /^[a-z][a-zA-Z0-9]*(?:\.[a-zA-Z][a-zA-Z0-9]*)*$/.test(name) &&
        name.length <= 96,
    );
    const row = record(raw);
    const reported = decision(row.reported),
      integration = decision(row.integration),
      effective = decision(row.effective);
    check(
      (catalog.mode !== "acp" || reported === "available") &&
        (effective !== "available" ||
          (integration === "available" &&
            reported === "available" &&
            data.status === "ready")),
    );
    features.set(name, { reported, integration, effective });
  }
  let agyRole;
  if (data.agyRole !== undefined) {
    const role = record(data.agyRole);
    check(
      state.native.provider === "agy" &&
        typeof data.profileRevision === "number" &&
        data.profileRevision >= 2 ** 52 &&
        Number.isSafeInteger(data.profileRevision),
    );
    const stateName = text(role.state);
    if (stateName === "selected") {
      const name = text(role.name);
      check(
        data.status === "ready" &&
          Object.keys(role).length === 2 &&
          /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(name) &&
          (data.agyHost === undefined ||
            record(data.agyHost).selectedAgent === name),
      );
      agyRole = { state: stateName, name };
    } else {
      check(
        Object.keys(role).length === 1 &&
          ((stateName === "missing" && data.status === "unsupported") ||
            (stateName === "unavailable" && data.status === "unavailable")),
      );
      agyRole = { state: stateName };
    }
  }
  let grokContext;
  if (data.grokContext !== undefined) {
    const pair = record(data.grokContext);
    const { used, limit } = pair;
    check(
      state.native.provider === "grok" &&
        data.status === "ready" &&
        data.state === "idle" &&
        Object.keys(pair).length === 2 &&
        typeof used === "number" &&
        Number.isSafeInteger(used) &&
        used >= 0 &&
        used <= 4294967295 &&
        typeof limit === "number" &&
        Number.isSafeInteger(limit) &&
        limit > 0 &&
        limit <= 4294967295,
    );
    grokContext = { used, limit };
  }
  if (data.grokPlan !== undefined)
    check(
      data.grokPlan === true &&
        state.native.provider === "grok" &&
        data.status === "ready" &&
        data.state === "idle",
    );
  if (data.agyHost !== undefined)
    check(
      state.native.provider === "agy" &&
        data.status === "ready" &&
        data.state === "idle",
    );
  if (data.claudeSession !== undefined)
    check(
      state.native.provider === "claude" &&
        data.state === "idle" &&
        data.status === "ready",
    );
  if (data.sessionTree !== undefined)
    check(
      data.state === "idle" &&
        data.status === "ready" &&
        features.get("session.tree")?.effective === "available" &&
        features.get("session.stats")?.effective === "available",
    );
  let defaults: TurnDefaults | undefined;
  if (data.turnDefaults !== undefined) {
    const row = record(data.turnDefaults);
    const { retry, autoCompact, steer, followUp, hostTools } = row;
    check(
      data.state === "idle" &&
        data.status === "ready" &&
        Object.keys(row).length === (hostTools === undefined ? 4 : 5) &&
        (hostTools === undefined ||
          (Array.isArray(hostTools) &&
            hostTools.length <= 64 &&
            new Set(hostTools).size === hostTools.length &&
            hostTools.every(
              (n) =>
                typeof n === "string" && /^[a-zA-Z0-9_.-]{1,128}$/u.test(n),
            ))) &&
        typeof retry === "boolean" &&
        typeof autoCompact === "boolean" &&
        (steer === "all" || steer === "one-at-a-time") &&
        (followUp === "all" || followUp === "one-at-a-time"),
    );
    defaults = { retry, autoCompact, steer, followUp, hostTools };
  }
  const resources =
    data.promptResources === undefined
      ? undefined
      : promptResources(data.promptResources);
  if (resources)
    check(
      data.status === "ready" &&
        data.state === "idle" &&
        resources.every(
          (r) =>
            features.get(
              r.kind === "template" ? "prompt.template" : "skills.invoke",
            )?.effective === "available",
        ),
    );
  const turnCycle =
    data.turnCycle === undefined
      ? undefined
      : parseRows(data.turnCycle).map((row) => {
          const id = text(row.id);
          check(
            Array.isArray(row.efforts) &&
              row.efforts.length > 0 &&
              row.efforts.length <= 64 &&
              new Set(row.efforts).size === row.efforts.length,
          );
          const efforts = row.efforts.map((e) => {
            const level = text(e);
            check(
              nativeModel(id) && /^[A-Za-z0-9][A-Za-z0-9-]{0,31}$/.test(level),
            );
            return level;
          });
          return { id, efforts };
        });
  if (turnCycle) {
    const first = turnCycle[0];
    const source = state.native.model.includes("/")
      ? state.native.model.split("/")[0]
      : undefined;
    check(
      data.status === "ready" &&
        data.state === "idle" &&
        first &&
        first.id === state.native.model &&
        first.efforts.includes(state.native.effort) &&
        (first.efforts.length === 1 ||
          features.get("thinking.level.cycle")?.effective === "available") &&
        (turnCycle.length === 1 ||
          (features.get("model.set")?.effective === "available" &&
            features.get("model.cycle")?.effective === "available")) &&
        turnCycle.length <= 512 &&
        new Set(turnCycle.map((m) => m.id)).size === turnCycle.length &&
        (!source ||
          turnCycle.every(
            (m) =>
              m.id.startsWith(source + "/") &&
              m.id.split("/").every(nativeModel),
          )),
    );
  }
  const observed = data.observedMcpTools;
  if (observed !== undefined)
    check(
      data.status === "ready" &&
        Array.isArray(observed) &&
        observed.length <= 64 &&
        observed.every(
          (item) =>
            typeof item === "string" &&
            /^mcp__[A-Za-z0-9._-]{1,123}$/.test(item),
        ),
    );
  return {
    composer: parseComposer(data.composer),
    defaults,
    resources,
    turnCycle,
    tree:
      data.sessionTree === undefined
        ? undefined
        : sessionTree(data.sessionTree),
    claude:
      data.claudeSession === undefined
        ? undefined
        : claudeSession(data.claudeSession),
    agyRole,
    grokPlan: data.grokPlan === true,
    grokContext,
    agyHost: data.agyHost === undefined ? undefined : agyHost(data.agyHost),
    effort: state.native.effort,
    observed: observed as string[] | undefined,
    status: text(data.status),
    state: text(data.state),
    version: data.version == null ? "" : text(data.version),
    literal: data.literal,
    generation: text(data.generation),
    features,
  };
}

export async function fetchReport(
  user: Identity,
  state: Snapshot,
  query: string,
  signal: AbortSignal,
) {
  return parseReport(
    await request(
      "sessions/" + state.sid + "/capabilities" + query,
      user,
      undefined,
      undefined,
      undefined,
      signal,
    ),
    state,
  );
}

export function useCapabilities(
  user: Identity,
  state: Snapshot,
  connected: boolean,
  refusedCommand?: string,
  prepared?: Report,
) {
  const [attempt, setAttempt] = useState(0);
  const [requested, lookup] = useState<{ scope: string; query: string }>();
  const scopeFor = (id: number) =>
    JSON.stringify([
      user.serverId,
      user.username,
      user.deviceId,
      state.epoch,
      state.sid,
      state.bindingId,
      state.profile,
      state.native?.model,
      state.native?.effort,
      state.profileRevision,
      state.revision,
      state.active?.state,
      refusedCommand,
      id,
    ]);
  const scope = scopeFor(attempt);
  const [answer, setAnswer] = useState<
    | {
        scope: string;
        report?: Report;
        denied?: boolean;
        missing?: boolean;
      }
    | undefined
  >(() => (prepared ? { scope, report: prepared } : undefined));

  const query =
    requested?.scope === scope && !state.active ? requested.query : "";
  const live = connected && !state.shared && !state.archived;
  const seeded = useRef(!!prepared);
  const latest = useRef({ user, state });
  latest.current = { user, state };
  useEffect(() => {
    if (seeded.current) {
      seeded.current = false;
      if (live && answer?.scope === scope) return;
    }
    if (!live) {
      lookup(undefined);
      setAnswer(undefined);
      return;
    }
    const { user, state } = latest.current;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      fetchReport(user, state, query, controller.signal)
        .then((report) => {
          if (!controller.signal.aborted) setAnswer({ scope, report });
        })
        .catch((error: unknown) => {
          if (!controller.signal.aborted)
            setAnswer({
              scope,
              denied: error instanceof Failure && error.status === 403,
              missing: error instanceof Failure && error.status === 404,
            });
        });
    }, 160);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [live, scope, query]);
  const current = live && answer?.scope === scope ? answer : undefined;
  const report = current?.report;
  return {
    report,
    denied: current?.denied,
    missing: current?.missing,
    loading: live && !current,
    inspect: (name: string) => {
      const query = lookupQuery(name);
      if (!query) return;
      lookup({
        scope: scopeFor(attempt + 1),
        query,
      });
      setAttempt(attempt + 1);
    },
    refresh: () => setAttempt((n) => n + 1),
    // The host can change the cycle without changing the session revision.
    recheck: async (signal: AbortSignal) => {
      const report = await fetchReport(user, state, "", signal);
      signal.throwIfAborted();
      if (
        !live ||
        latest.current.state.bindingId !== state.bindingId ||
        latest.current.state.revision !== state.revision ||
        latest.current.state.sid !== state.sid
      )
        throw new Failure(409);
      setAnswer({ scope, report });
      return report;
    },
    has: (name: string) =>
      report?.features.get(name)?.effective === "available",
  };
}
export function availableModel(
  report: Report | undefined,
  current: string,
  id: string,
  effort?: string,
) {
  if (id === current && (!effort || effort === report?.effort)) return true;
  if (report?.status !== "ready" || report.state !== "idle") return false;
  if (report.turnCycle)
    return report.turnCycle.some(
      (m) => m.id === id && (!effort || m.efforts.includes(effort)),
    );
  if (id === current)
    return (
      report.features.get("reasoning")?.effective === "available" ||
      !!report.composer?.catalogModels
    );
  return !!report.composer?.catalogModels;
}
export type Availability = ReturnType<typeof useCapabilities>;

export function recheckInspection(
  agent: string,
  current: string,
  mayInspectHistory: boolean,
) {
  if (
    agent === "Claude Code" &&
    !mayInspectHistory &&
    (current === "history" || current === "records")
  )
    return "";
  return current;
}

export function historyTarget(
  agent: string,
  current: string,
  search: string,
  available: boolean,
) {
  if (!available) return;
  const basic =
    !current ||
    inspections.some((item) => item.name === current && !item.query);
  if (
    agent !== "Claude Code" ||
    (!basic && current !== "history" && current !== "records")
  )
    return;
  const name = search.trim().toLowerCase();
  if ((name === "records" || name === "history") && current !== name)
    return name;
}

export function reason(
  status: string | undefined,
  t: Copy,
  agent?: string,
  inspection?: string,
  role?: string,
) {
  if (agent === "AGY" && status === "unsupported" && role === "missing")
    return msg(t, "capabilities.agyRoleMissingRestoreTheOriginalRole");
  if (agent === "AGY" && status === "unavailable" && role === "unavailable")
    return msg(t, "capabilities.cannotVerifyAGYRolesCheckAgyAgent");
  if (agent === "AGY" && status === "unsupported")
    return msg(t, "capabilities.agyIdentityOrSettingsUnverifiedRestoreThe");
  if (agent === "AGY" && status === "signedOut")
    return msg(t, "capabilities.useAgyLoginOnTheServiceHost");
  if (
    (agent === "Pi" || agent === "RPi" || agent === "Codex") &&
    status === "unsupported"
  )
    return msg(t, "capabilities.agentserviceunverifiedRestorethe", {
      agent: agent,
    });
  if (
    agent === "Pi" &&
    ["signedOut", "unsupportedLogin", "missingModel"].includes(status ?? "")
  )
    return msg(t, "capabilities.onTheHostCheckTheModelAnd");
  if (
    status === "unavailable" &&
    agent === "Claude Code" &&
    (inspection === "history" || inspection === "records")
  )
    return msg(t, "capabilities.couldNotVerifyHistoryCheckTheNative");
  if (status === "unavailable" && agent === "Claude Code" && inspection === "")
    return msg(t, "capabilities.checkTheHostConnectionAndAnyExisting");
  if (agent === "Grok" && status === "unavailable")
    return msg(t, "capabilities.checkTheGrokLoginAndHistoryIf");
  if (agent === "ACP" && status === "unavailable")
    return msg(t, "capabilities.checkTheACPHostAfterDisconnectingVerify");
  switch (status) {
    case "denied":
      return msg(t, "capabilities.accessDeniedCheckProjectAccess");
    case "ready":
      return msg(t, "capabilities.ready");
    case "missing":
      return msg(t, "capabilities.installThisAgentOnTheServerHost");
    case "signedOut":
    case "unsupportedLogin":
      if (agent === "Claude Code")
        return msg(t, "capabilities.haveTheHostOperatorCheckClaudeAuth");
      return msg(t, "capabilities.signInOnTheServerHostThen");
    case "missingModel":
      return msg(t, "capabilities.restoreTheSelectedModelOnTheHost");
    case "unsupported":
      return msg(t, "capabilities.thisActionIsUnsupportedCheckTheAgent");
    default:
      return msg(t, "capabilities.checkTheConnectionAndRetry");
  }
}
