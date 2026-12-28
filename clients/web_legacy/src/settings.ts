import { current, record, request, text, type Identity } from "./api";
import { check, sequence } from "./sessions";

const policy = {
  activeTurns: ["nextAdmission"],
  residentAgents: ["nextAdmission"],
  idleMinutes: ["nextIdleCheck"],
  disconnect: ["lastDisconnect", "continue", "interrupt"],
  disconnectGraceSeconds: ["lastDisconnect"],
  approval: ["nextApproval", "wait", "deny"],
  approvalTimeoutMinutes: ["nextApproval"],
  restart: ["nextRestart", "resumeRecoverable", "historyOnly"],
  history: ["fixed", "longTerm"],
} as const;
export type Key = keyof typeof policy;
export type Draft = Partial<Record<Key, string | null>>;
export type Changes = Partial<Record<Key, string | number | null>>;
export type Field = {
  key: Key;
  activation: (typeof policy)[Key][0];
  editable: boolean;
  overridden: boolean;
  value: string | number;
  initial: string | number;
  effective: string | number | null;
  limits:
    { min: number; max: number; host: number | null } | { choices: string[] };
};
export type SettingsView = { revision: number; fields: Field[] };

export function parseField(key: Key, raw: unknown): Field {
  const data = record(raw);
  const [activation, ...allowed] = policy[key];
  const { editable, source, effectiveSource } = data;
  check(
    data.activation === activation &&
      typeof editable === "boolean" &&
      (key !== "history" || !editable),
  );
  check(source === "administrator" || source === "default");
  check(source !== "default" || data.value === data.default);
  check(typeof data.enforced === "boolean");
  check(
    effectiveSource === "host" ||
      effectiveSource === "administrator" ||
      effectiveSource === "default" ||
      effectiveSource === "inactive",
  );
  check((effectiveSource === "inactive") === (data.effective === null));
  check(!data.enforced || data.effective !== null);
  const host = data.hostMax === undefined ? null : sequence(data.hostMax);
  check(
    host === null ||
      (host > 0 && (key === "activeTurns" || key === "residentAgents")),
  );
  check(
    effectiveSource !== "host" || (host !== null && data.effective === host),
  );
  const base = {
    key,
    activation,
    editable,
    overridden: source === "administrator",
  };
  if (allowed.length) {
    const choices = key === "history" ? ["longTerm"] : data.choices;
    check(
      Array.isArray(choices) &&
        choices.length > 0 &&
        choices.length <= allowed.length &&
        new Set(choices).size === choices.length,
    );
    check(choices.every((c) => allowed.some((v) => v === c)));
    function option(v: unknown) {
      const value = text(v);
      check(Array.isArray(choices) && choices.includes(value));
      return value;
    }
    return {
      ...base,
      limits: { choices: choices.map(text) },
      value: option(data.value),
      initial: option(data.default),
      effective: data.effective === null ? null : option(data.effective),
    };
  }
  const min = sequence(data.min),
    max = sequence(data.max);
  check(
    min > 0 && min <= max && (host === null || (min <= host && host <= max)),
  );
  function number(v: unknown) {
    const n = sequence(v);
    check(n >= min && n <= max);
    return n;
  }
  const effective = data.effective === null ? null : number(data.effective);
  check(host === null || (effective !== null && effective <= host));
  return {
    ...base,
    limits: { min, max, host },
    value: number(data.value),
    initial: number(data.default),
    effective,
  };
}

export function parseSettings(raw: unknown): SettingsView {
  const data = record(raw),
    items = record(data.items),
    revision = sequence(data.revision);
  check(data.scope === "server" && revision > 0);
  return {
    revision,
    fields: (Object.keys(policy) as Key[]).map((key) =>
      parseField(key, items[key]),
    ),
  };
}

export function changes(fields: Field[], draft: Draft): Changes {
  const result: Changes = {};
  for (const { key, value, editable, overridden, limits } of fields) {
    const input = draft[key];
    if (input === undefined) continue;
    check(editable);
    if (input === null) {
      if (overridden) result[key] = null;
    } else if ("choices" in limits) {
      check(limits.choices.includes(input));
      if (value !== input) result[key] = input;
    } else {
      const n = Number(input);
      check(
        /^[0-9]+$/.test(input) &&
          Number.isSafeInteger(n) &&
          n >= limits.min &&
          n <= limits.max,
      );
      if (
        value !== n ||
        (!overridden && limits.host !== null && limits.host > n)
      )
        result[key] = n;
    }
  }
  return result;
}

// Without an override the host supplies the count. An explicit override
// is capped by that same host limit, even when it equals the default.
export function projectedLimit(field: Field, next: string | number | null) {
  if (field.key !== "activeTurns" && field.key !== "residentAgents") return;
  check("host" in field.limits && typeof field.initial === "number");
  const host = field.limits.host;
  if (next === null) return host ?? field.initial;
  check(typeof next === "number");
  return Math.min(next, host ?? next);
}

export async function loadSettings(user: Identity, signal: AbortSignal) {
  await current(user);
  const data = await request(
    "settings",
    user,
    undefined,
    undefined,
    undefined,
    signal,
  );
  await current(user);
  return parseSettings(data);
}

export async function authorize(
  user: Identity,
  credentials: FormData,
  signal: AbortSignal,
  action: "settings" | "role" | "disable" | "revokeDevice" = "settings",
) {
  const factor = credentials.get("factor");
  const proof = await request(
    "auth/reauth",
    user,
    {
      action,
      password: text(credentials.get("password")),
      ...(factor
        ? /^\d{6}$/.test(text(factor))
          ? { code: factor }
          : { recoveryCode: factor }
        : {}),
    },
    undefined,
    undefined,
    signal,
  );
  const token = text(proof.recentAuth);
  check(
    proof.action === action &&
      /^\d{1,16}\.[a-f0-9]{64}$/.test(token) &&
      Number.isFinite(Date.parse(text(proof.expiresAt))),
  );
  return token;
}

export async function saveSettings(
  user: Identity,
  revision: number,
  updates: Changes,
  recentAuth: string,
  signal: AbortSignal,
) {
  const data = await request(
    "settings",
    user,
    { changes: updates },
    crypto.randomUUID(),
    { method: "PATCH", editRevision: revision, recentAuth },
    signal,
  );
  await current(user);
  const result = parseSettings(data);
  check(result.revision === revision + 1);
  for (const field of result.fields) {
    const sent = updates[field.key];
    if (sent !== undefined)
      check(
        sent === null
          ? !field.overridden
          : field.overridden && sent === field.value,
      );
  }
  return result;
}
