import { Failure, id, record, request, text, type Identity } from "./api";
import { check, rows, sequence, snapshot, type Snapshot } from "./sessions";
import { preview, type TurnOptions } from "./profiles";

export type Picked = { key: string } & ({ file: File } | { path: string });
export type Context = {
  user: Identity;
  room: Snapshot;
  options: TurnOptions;
  signal: AbortSignal;
};
type Source =
  | { type: "file_reference"; path: string }
  | { type: "file" | "image"; attachmentId: string };
type Settings = Awaited<ReturnType<typeof preview>>;
type Metadata = {
  name: string;
  mediaType: string;
  size: number;
  sha256: string;
};
type Prepared = Metadata & { data: string };
type Data = Record<string, unknown>;

function call(c: Context, resource: string, body?: object, key?: string) {
  return request(
    "sessions/" + id(c.room.sid) + "/" + resource,
    c.user,
    body,
    key,
    undefined,
    c.signal,
  );
}

function target(room: Snapshot, data: Data) {
  check(
    data.sessionId === room.sid &&
      data.bindingId === room.bindingId &&
      data.profileId === room.profile &&
      data.profileRevision === room.profileRevision &&
      data.revision === room.revision,
  );
}

export function hash(value: unknown) {
  check(typeof value === "string" && /^[a-f0-9]{64}$/.test(value));
  return value;
}

export function metadata(row: Data) {
  const name = text(row.name),
    mediaType = text(row.mediaType),
    size = sequence(row.size);
  check(
    size <= 262144 &&
      ["image/png", "text/plain", "application/octet-stream"].includes(
        mediaType,
      ),
  );
  return { name, mediaType, size, sha256: hash(row.sha256) };
}

export function matches(a: Metadata, b: Metadata) {
  check(
    a.name === b.name &&
      a.mediaType === b.mediaType &&
      a.size === b.size &&
      a.sha256 === b.sha256,
  );
}

function compatible(settings: Settings, media: string) {
  if (settings.model === "compact" && media !== "text/plain")
    throw new Failure(422);
}

export async function prepare(
  file: File,
  settings?: Settings,
): Promise<Prepared> {
  const { name, size } = file;
  check(
    size <= 262144 &&
      name.trim() === name &&
      name.length > 0 &&
      !name.endsWith(".") &&
      new TextEncoder().encode(name).length <= 200 &&
      !/[\\/:\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(name),
  );
  if (file.type.startsWith("image/") && file.type !== "image/png")
    throw new Failure(422);
  const bytes = new Uint8Array(await file.arrayBuffer());
  check(bytes.length === size);
  const png = [137, 80, 78, 71, 13, 10, 26, 10].every((v, i) => bytes[i] === v);
  check(
    png || (file.type !== "image/png" && !name.toLowerCase().endsWith(".png")),
  );
  let mediaType = png ? "image/png" : "application/octet-stream";
  if (!png && !bytes.includes(0)) {
    try {
      new TextDecoder("utf-8", { fatal: true }).decode(bytes);
      mediaType = "text/plain";
    } catch {
      /* Opaque bytes. */
    }
  }
  if (settings) compatible(settings, mediaType);
  const sha256 = Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
    (b) => b.toString(16).padStart(2, "0"),
  ).join("");
  let raw = "";
  for (let i = 0; i < size; i += 8192)
    raw += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return { name, mediaType, size, sha256, data: btoa(raw) };
}

async function inspect(
  c: Context,
  settings: Settings,
  parts: Source[],
  expectedDigest?: string,
) {
  const data = await call(c, "inputs/preflight", {
    parts,
    overrides: c.options,
    expectedDigest,
  });
  target(c.room, data);
  const digest = hash(data.digest);
  check(
    data.model === settings.model &&
      data.reasoning === settings.reasoning &&
      (expectedDigest
        ? data.state === "verified" && digest === expectedDigest
        : data.state === "preview"),
  );
  const items = rows(data.parts);
  check(items.length === parts.length);
  const files = items.map((row, i) => {
    const source = parts[i]!;
    check(row.type === source.type);
    const file = metadata(row);
    if ("path" in source)
      check(
        row.path === source.path && file.name === source.path.split("/").at(-1),
      );
    else
      check(
        row.attachmentId === source.attachmentId &&
          (source.type === "image") === (file.mediaType === "image/png"),
      );
    compatible(settings, file.mediaType);
    return file;
  });
  check(files.reduce((n, f) => n + f.size, 0) === data.totalBytes);
  return { digest, files };
}

export async function review(c: Context, picks: Picked[]) {
  check(picks.length > 0 && picks.length <= 8);
  const settings = await preview(c.user, c.room.sid, c.options);
  const refs: Source[] = picks.flatMap((p) =>
    "path" in p ? [{ type: "file_reference" as const, path: p.path }] : [],
  );
  const remote = refs.length ? await inspect(c, settings, refs) : undefined;
  let index = 0;
  const items = await Promise.all(
    picks.map(async (p) =>
      "path" in p
        ? { key: p.key, meta: remote!.files[index++]!, path: p.path }
        : { key: p.key, meta: await prepare(p.file, settings) },
    ),
  );
  const total = items.reduce((n, item) => n + item.meta.size, 0);
  if (total > 524288) throw new Failure(413);
  return { settings, items, total, remote, refs };
}

export type Review = Awaited<ReturnType<typeof review>>;

export async function verify(c: Context, reviewed: Review) {
  const { settings, items, remote, refs } = reviewed;
  const latest = await snapshot(c.user, c.room.sid);
  check(
    !latest.shared &&
      !latest.archived &&
      latest.bindingId === c.room.bindingId &&
      latest.revision === c.room.revision &&
      latest.epoch === c.room.epoch &&
      latest.profile === c.room.profile &&
      latest.profileRevision === c.room.profileRevision,
  );
  const now = await preview(c.user, c.room.sid, c.options);
  check(now.model === settings.model && now.reasoning === settings.reasoning);
  if (remote) await inspect(c, settings, refs, remote.digest);
  const parts: Source[] = [];
  for (const item of items) {
    if (item.path !== undefined) {
      parts.push({ type: "file_reference", path: item.path });
      continue;
    }
    const data = await call(c, "attachments", item.meta, item.key);
    check(data.sessionId === c.room.sid && data.state === "ready");
    matches(item.meta, metadata(data));
    parts.push({
      type: item.meta.mediaType === "image/png" ? "image" : "file",
      attachmentId: id(data.attachmentId),
    });
  }
  const all = await inspect(c, settings, parts);
  all.files.forEach((file, i) => matches(file, items[i]!.meta));
  if (remote) await inspect(c, settings, refs, remote.digest);
  const checked = await inspect(c, settings, parts, all.digest);
  checked.files.forEach((file, i) => matches(file, items[i]!.meta));
  return all.digest;
}

export async function catalog(c: Context) {
  const data = await call(c, "native");
  target(c.room, data);
  check(data.owner === "adapter");
  const entries = rows(data.entries);
  if (data.state === "unavailable") {
    check(data.reason === "unsupported" && !entries.length);
    return [];
  }
  check(data.state === "available" && entries.length <= 64);
  return entries.map((e) => {
    const kind = text(e.kind),
      name = text(e.name),
      status = text(e.status);
    check(
      ["mcp", "skill", "hook", "plugin", "extension", "command"].includes(
        kind,
      ) &&
        name.length <= 128 &&
        !/[\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(name) &&
        ["available", "connected", "enabled"].includes(status),
    );
    return { kind, name, status };
  });
}

export async function status(c: Context) {
  const requestId = crypto.randomUUID(),
    command = "/status";
  const data = await call(c, "native", {
    requestId,
    command,
    bindingId: c.room.bindingId,
    expectedRevision: c.room.revision,
  });
  target(c.room, data);
  check(
    data.owner === "adapter" &&
      data.requestId === requestId &&
      data.command === command,
  );
  const { model, reasoning } = record(data.result);
  check(
    model === "deterministic" && (reasoning === "low" || reasoning === "high"),
  );
  return { requestId, command, model, reasoning };
}
