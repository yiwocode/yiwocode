// Public same-origin protocol. Keep transport credentials in HttpOnly cookies.
export type Identity = {
  state: "authenticated";
  username: string;
  deviceId: string;
  serverId: string;
  csrfToken: string;
};
export type Login =
  | Identity
  | ({ csrfToken: string } & (
      | { state: "guest"; canEnrollMfa: boolean }
      | {
          state: "restricted";
          next: "password" | "mfaEnroll";
          hasFactor: boolean;
        }
      | { state: "challenge"; challengeId: string }
    ));
export class Failure extends Error {
  constructor(
    readonly status: number,
    readonly code = "",
  ) {
    super("Service request failed");
  }
}
export function record(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Failure(0);
  return value as Record<string, unknown>;
}
export function text(value: unknown): string {
  if (typeof value !== "string" || !value) throw new Failure(0);
  return value;
}
export function id(value: unknown): string {
  const v = text(value);
  if (!/^[0-9a-f]{32}$/.test(v)) throw new Failure(0);
  return v;
}
export function login(value: unknown): Login {
  const data = record(value),
    csrfToken = text(data.csrfToken);
  if (!/^[0-9a-f]{64}$/.test(csrfToken)) throw new Failure(0);
  switch (data.state) {
    case "guest":
      return {
        state: data.state,
        csrfToken,
        canEnrollMfa: data.canEnrollMfa === true,
      };
    case "restricted":
      if (data.next === "password" || data.next === "mfaEnroll")
        return {
          state: data.state,
          csrfToken,
          next: data.next,
          hasFactor: data.hasFactor === true,
        };
      break;
    case "challenge":
      return {
        state: data.state,
        csrfToken,
        challengeId: text(data.challengeId),
      };
    case "authenticated":
      return {
        state: data.state,
        csrfToken,
        username: text(data.username),
        deviceId: id(data.deviceId),
        serverId: id(data.serverId),
      };
  }
  throw new Failure(0);
}

// Hints never change status handling or authorize a retry.
async function failureCode(reply: Response, expected: string | null) {
  const size = Number(reply.headers.get("content-length"));
  if (!(size > 0 && size <= 4096) || reply.headers.has("content-encoding"))
    return "";
  try {
    const data = record(await reply.json());
    if (
      data.kind !== "error" ||
      data.version !== 1 ||
      typeof data.retryable !== "boolean" ||
      typeof data.requestId !== "string" ||
      !data.requestId ||
      data.requestId.length > 128 ||
      (expected !== null && data.requestId !== expected) ||
      (data.code === "OUTCOME_UNKNOWN" && data.retryable) ||
      ("retryAfterMs" in data &&
        (typeof data.retryAfterMs !== "number" ||
          !Number.isSafeInteger(data.retryAfterMs) ||
          data.retryAfterMs < 0)) ||
      typeof data.message !== "string" ||
      !data.message ||
      typeof data.code !== "string"
    )
      return "";
    const codes: Record<number, string[]> = {
      400: ["INVALID_ARGUMENT"],
      401: ["AUTH_REQUIRED", "DEVICE_REVOKED"],
      403: ["FORBIDDEN"],
      409: ["SESSION_BUSY", "BINDING_CHANGED", "IDEMPOTENCY_CONFLICT"],
      413: ["PAYLOAD_TOO_LARGE"],
      422: ["UNSUPPORTED_CAPABILITY"],
      426: ["VERSION_UNSUPPORTED"],
      429: ["RATE_LIMITED", "CAPACITY_EXCEEDED"],
      502: ["PROVIDER_FAILURE", "PROVIDER_AUTH_REQUIRED"],
      503: ["STORAGE_UNAVAILABLE"],
      504: ["OUTCOME_UNKNOWN"],
    };
    return codes[reply.status]?.includes(data.code) ? data.code : "";
  } catch {
    return "";
  }
}
export async function request(
  target: string | { liveSnapshot: string },
  session?: Login,
  body?: object | null,
  key?: string,
  mutation?:
    | {
        editRevision: number | null;
        method?: "PUT" | "DELETE" | "POST";
        returnsBody?: boolean;
        recentAuth?: string;
      }
    | { method: "PATCH"; editRevision: number; recentAuth: string },
  signal?: AbortSignal,
) {
  signal?.throwIfAborted();
  const headers = new Headers();
  if (session?.state === "authenticated")
    headers.set("X-Yiwo-Device", session.deviceId);
  if (key) headers.set("Idempotency-Key", key);
  const write = body !== undefined;
  const path =
    typeof target === "string"
      ? target
      : "sessions/" + id(target.liveSnapshot) + "/snapshot";
  if (
    !write &&
    session?.state === "authenticated" &&
    path.startsWith("sessions/") &&
    path.includes("/events?")
  )
    headers.set("Yiwo-Display-Kinds", "metric");
  if (typeof target !== "string") {
    if (write || session?.state !== "authenticated") throw new Failure(0);
    headers.set(
      "Yiwo-Display-Kinds",
      "metric,status,badge,widget,panel,progress,notification",
    );
  }
  if (mutation) {
    if (!write || !key) throw new Failure(0);
    if (mutation.recentAuth !== undefined) {
      const allowed =
        mutation.method === "PATCH"
          ? path === "settings" || /^users\/[a-f0-9]{32}$/.test(path)
          : mutation.method === "DELETE" &&
            /^(users\/[a-f0-9]{32}\/)?devices\/[a-f0-9]{32}$/.test(path);
      if (!allowed || session?.state !== "authenticated") throw new Failure(0);
      headers.set("X-Recent-Auth", mutation.recentAuth);
    }
    if (mutation.editRevision !== null)
      headers.set("If-Match", '"' + mutation.editRevision + '"');
  }
  if (write) {
    if (!session) throw new Failure(0);
    const active =
      session.state === "authenticated" ? await current(session) : session;
    headers.set("X-CSRF-Token", active.csrfToken);
    if (body) headers.set("Content-Type", "application/json");
  }
  const reply = await fetch("/api/v1/" + path, {
    credentials: "same-origin",
    mode: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal: signal
      ? AbortSignal.any([signal, AbortSignal.timeout(8000)])
      : AbortSignal.timeout(8000),
    headers,
    method: mutation ? (mutation.method ?? "PUT") : write ? "POST" : "GET",
    body: body ? JSON.stringify(body) : null,
  });
  if (!reply.ok) {
    const command =
      path.endsWith("/commands") &&
      body &&
      "id" in body &&
      typeof body.id === "string"
        ? body.id
        : null;
    const hint = write && (path.startsWith("auth/") || command !== null);
    throw new Failure(
      reply.status,
      hint ? await failureCode(reply, command) : "",
    );
  }
  if (
    mutation?.method === "DELETE" &&
    reply.status !== (mutation.returnsBody ? 200 : 204)
  )
    throw new Failure(0);
  return reply.status === 204 ? {} : record(await reply.json());
}
export async function restore(): Promise<Login> {
  try {
    return login(await request("auth/browser"));
  } catch (error) {
    if (error instanceof Failure && error.status === 401)
      return login(await request("auth/browser"));
    throw error;
  }
}
export class IdentityChanged extends Failure {}
export async function current(session: Identity): Promise<Identity> {
  const latest = await restore();
  if (
    latest.state !== "authenticated" ||
    latest.serverId !== session.serverId ||
    latest.deviceId !== session.deviceId ||
    latest.username !== session.username
  )
    throw new IdentityChanged(403);
  return latest;
}
export function destination(raw: string, current: string) {
  if (!/^http:\/\/(127\.0\.0\.1|localhost|\[::1\]):[1-9]\d{0,4}$/.test(raw))
    return null;
  try {
    const url = new URL(raw);
    return url.port && url.hostname !== current ? url.origin : null;
  } catch {
    return null;
  }
}
