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
      | { state: "guest" }
      | { state: "restricted"; next: "password" | "mfaEnroll" }
      | { state: "challenge"; challengeId: string }
    ));
export class Failure extends Error {
  constructor(readonly status: number) {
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
      return { state: data.state, csrfToken };
    case "restricted":
      if (data.next === "password" || data.next === "mfaEnroll")
        return { state: data.state, csrfToken, next: data.next };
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

export async function request(
  target: string | { liveSnapshot: string },
  session?: Login,
  body?: object | null,
  key?: string,
  mutation?: {
    editRevision: number | null;
    method?: "PUT" | "DELETE" | "POST";
    returnsBody?: boolean;
  },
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
  if (!reply.ok) throw new Failure(reply.status);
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
