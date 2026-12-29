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

// Only a bounded protocol envelope can supply a failure code. A failure
// code never authorizes retrying a write.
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
      ((data.code === "OUTCOME_UNKNOWN" || data.code === "NOT_FOUND") &&
        data.retryable) ||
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
      404: ["NOT_FOUND"],
      409: [
        "CONFLICT",
        "SESSION_BUSY",
        "BINDING_CHANGED",
        "IDEMPOTENCY_CONFLICT",
      ],
      410: ["PREVIEW_EXPIRED"],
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
  retried = false,
): Promise<Record<string, unknown>> {
  signal?.throwIfAborted();
  if (target === "auth/login" && session?.state === "guest" && !retried) {
    // Each tab can replace the shared pre-login cookie. Read a fresh matching
    // CSRF context and hold the lock through the single credential submission.
    return navigator.locks.request("yiwo-browser", async () => {
      const guest = await bootstrap();
      if (guest.state !== "guest") throw new IdentityChanged(403);
      return request(target, guest, body, key, mutation, signal, true);
    });
  }
  const headers = new Headers();
  if (session?.state === "authenticated")
    headers.set("X-Yiwo-Device", session.deviceId);
  if (target === "auth/browser") headers.set("X-Yiwo-Renewal", "1");
  if (key) headers.set("Idempotency-Key", key);
  const write = body !== undefined;
  const path =
    typeof target === "string"
      ? target
      : "sessions/" + id(target.liveSnapshot) + "/snapshot";
  const eventRead =
    !write && path.startsWith("sessions/") && path.includes("/events?");
  if (eventRead && session?.state === "authenticated")
    headers.set("Yiwo-Display-Kinds", "metric");
  if (typeof target !== "string") {
    if (write || session?.state !== "authenticated") throw new Failure(0);
    headers.set(
      "Yiwo-Display-Kinds",
      "metric,status,badge,widget,panel,progress,notification,thinking",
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
  // A native session open includes model discovery and two bounded host
  // setup phases. Allow their combined deadline before reporting uncertainty.
  const deadline = AbortSignal.timeout(
    body && "type" in body && body.type === "handoff.confirm"
      ? 130000
      : (path === "sessions" && body && "effort" in body) ||
          (path.endsWith("/state") &&
            body &&
            "action" in body &&
            body.action === "reopen")
        ? 45000
        : path.endsWith("/commands") ||
            path.endsWith("/capabilities") ||
            path.endsWith("/capabilities?inspect=host") ||
            path.endsWith("provider=agy")
          ? 23000
          : 8000,
  );
  const reply = await fetch(apiRoot() + path, {
    credentials: "same-origin",
    mode: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal: signal ? AbortSignal.any([signal, deadline]) : deadline,
    headers,
    method: mutation ? (mutation.method ?? "PUT") : write ? "POST" : "GET",
    body: body ? JSON.stringify(body) : null,
  });
  if (!reply.ok) {
    if (
      !write &&
      !retried &&
      reply.status === 401 &&
      session?.state === "authenticated"
    ) {
      // Only replay a read after confirming the original identity and new context.
      const next = await current(session).catch((error: unknown) => {
        if (error instanceof IdentityChanged) throw new Failure(401);
        throw error;
      });
      if (next.csrfToken !== session.csrfToken)
        return request(target, next, undefined, key, mutation, signal, true);
    }
    const command =
      path.endsWith("/commands") &&
      body &&
      "id" in body &&
      typeof body.id === "string"
        ? body.id
        : null;
    const hint = write
      ? path.startsWith("auth/") ||
        command !== null ||
        /^sessions\/[a-f0-9]{32}\/handoffs(?:\/|$)/.test(path)
      : reply.status === 404 &&
        /^sessions\/[a-f0-9]{32}\/commands\/[a-f0-9-]{36}$/.test(path);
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
  if ((eventRead || path.endsWith("/export")) && reply.body) {
    // Count decoded bytes before buffering JSON, including compressed or
    // chunked responses. Replay can retry a smaller contiguous event range.
    let remaining = 4 * 1024 * 1024;
    const limit = new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, stream) {
        remaining -= chunk.byteLength;
        if (remaining < 0) throw new Failure(413);
        stream.enqueue(chunk);
      },
    });
    return record(await new Response(reply.body.pipeThrough(limit)).json());
  }
  return reply.status === 204 ? {} : record(await reply.json());
}
async function bootstrap(): Promise<Login> {
  let data;
  try {
    data = await request("auth/browser");
  } catch (error) {
    if (!(error instanceof Failure && error.status === 401)) throw error;
    data = await request("auth/browser");
  }
  if (data.state !== "renewal") return login(data);
  const device = id(data.deviceId);
  const csrfToken = text(data.csrfToken);
  if (!/^[0-9a-f]{64}$/.test(csrfToken)) throw new Failure(0);
  const reply = await fetch(apiRoot() + "auth/refresh", {
    credentials: "same-origin",
    mode: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.timeout(8000),
    keepalive: true,
    headers: { "Content-Type": "application/json", "X-CSRF-Token": csrfToken },
    method: "POST",
    body: JSON.stringify({ clientKind: "web" }),
  });
  if (!reply.ok) throw new Failure(reply.status);
  const active = login(await request("auth/browser"));
  if (active.state !== "authenticated" || active.deviceId !== device)
    throw new IdentityChanged(403);
  return active;
}

export async function restore(): Promise<Login> {
  // Serialize the initial cookie snapshot too. An old bootstrap response can
  // otherwise clear the cookies just issued to another tab.
  return navigator.locks.request("yiwo-browser", bootstrap);
}

export function signOutLocally(session: Identity) {
  const scope = localScope();
  const name = scope ? "yiwo_signed_out_" + scope : "yiwo_signed_out";
  const marker = name + "=" + id(session.deviceId);
  try {
    document.cookie =
      marker +
      "; Path=/; SameSite=Strict; Max-Age=34560000" +
      (location.protocol === "https:" ? "; Secure" : "");
    return document.cookie.split(";").some((part) => part.trim() === marker);
  } catch {
    return false;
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

// The embedded page selects the service's cookie path, even after a port change.
function localScope() {
  const label = globalThis.document?.documentElement?.dataset.yiwoLocal;
  return label &&
    /^[A-Za-z0-9_-]{22}$/.test(label) &&
    location.protocol === "http:"
    ? label
    : null;
}

function apiRoot() {
  const scope = localScope();
  return scope ? "/local/" + scope + "/api/v1/" : "/api/v1/";
}

export function destination(raw: string, current: string) {
  const from = new URL(current);
  if (/^https:\/\/[a-z0-9.-]+(?::[1-9]\d{0,4})?$/i.test(raw)) {
    try {
      const url = new URL(raw);
      if (url.hostname !== from.hostname && url.origin === raw.toLowerCase())
        return url.origin;
    } catch {
      return null;
    }
  }
  if (!/^http:\/\/(127\.0\.0\.1|localhost|\[::1\]):[1-9]\d{0,4}$/.test(raw))
    return null;
  try {
    const url = new URL(raw);
    return url.port &&
      url.origin !== from.origin &&
      (url.hostname !== from.hostname || from.protocol === "http:")
      ? url.origin
      : null;
  } catch {
    return null;
  }
}
