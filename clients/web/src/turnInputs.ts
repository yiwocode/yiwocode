import { Failure, id, record, request, type Identity } from "./api";
import { fitsCommand, type Action, type TurnPart } from "./commands";
import { viewers } from "./history";
import { hash, matches, metadata, prepare } from "./inputs";
import { discover, type Target } from "./native";
import {
  check,
  nativeModel,
  draftScope,
  rows,
  safeText,
  sequence,
  snapshot,
  type Snapshot,
} from "./sessions";
import { pathOf, reviewPage } from "./workspace";

type Meta = ReturnType<typeof metadata>;
// A symbol cannot enter JSON storage. Reloaded device selections need a fresh
// file or an authenticated receipt for the already stored object.
export const deviceBytes = Symbol();
export type Device = Meta & {
  key: string;
  // In memory only. An unresolved upload always needs a lookup, never a replay.
  [deviceBytes]?: string;
  upload: null | "unknown" | string;
};
export type Reference = Meta & { path: string; version: string } & (
    | { startLine?: never; endLine?: never }
    | { startLine: number; endLine: number }
  );
export const referenceLabel = (r: Reference) =>
  r.path +
  (r.startLine
    ? ":" + r.startLine + (r.endLine !== r.startLine ? "–" + r.endLine : "")
    : "");
export type Pick = Device | Reference;
export type TurnInputs = {
  items: Pick[];
  modelForTurn?: string | undefined;
  effort: string;
  invalid: boolean;
};
export const emptyInputs: TurnInputs = {
  items: [],
  effort: "",
  invalid: false,
};
export type Audience = Awaited<ReturnType<typeof viewers>>;

export function limits(items: { size: number }[]) {
  if (items.length > 8 || items.reduce((n, p) => n + p.size, 0) > 524288)
    throw new Failure(413);
}

export function restoreInputs(value: unknown) {
  const raw = record(value);
  const items = rows(raw.items).map((item): Pick => {
    const meta = metadata(item);
    safeText(meta.name);
    if ("path" in item) {
      const path = pathOf(item.path);
      check(
        meta.mediaType === "text/plain" && path.split("/").at(-1) === meta.name,
      );
      if ("startLine" in item || "endLine" in item) {
        const startLine = sequence(item.startLine),
          endLine = sequence(item.endLine);
        check(startLine > 0 && startLine <= endLine && endLine <= meta.size);
        return {
          ...meta,
          path,
          version: hash(item.version),
          startLine,
          endLine,
        };
      }
      return { ...meta, path, version: hash(item.version) };
    }
    const key = safeText(item.key);
    check(
      /^[0-9a-f-]{36}$/.test(key) &&
        meta.mediaType !== "application/octet-stream",
    );
    const upload =
      item.upload === null || item.upload === "unknown"
        ? item.upload
        : id(item.upload);
    return { ...meta, key, upload };
  });
  limits(items);
  check(typeof raw.invalid === "boolean");
  if (raw.modelForTurn !== undefined)
    check(
      nativeModel(safeText(raw.modelForTurn)) &&
        /^[A-Za-z0-9][A-Za-z0-9-]{0,31}$/.test(safeText(raw.effort)),
    );
  return {
    items,
    ...(raw.modelForTurn !== undefined && {
      modelForTurn: safeText(raw.modelForTurn),
    }),
    effort: raw.effort === "" ? "" : safeText(raw.effort),
    invalid: raw.invalid,
  };
}

export async function addDevice(items: Pick[], files: File[]) {
  if (items.length + files.length > 8 || files.some((f) => f.size > 262144))
    throw new Failure(413);
  check(files.length > 0);
  const next = items.slice();
  for (const file of files) {
    const { data, ...meta } = await prepare(file);
    safeText(meta.name);
    if (meta.mediaType === "image/png") {
      // Bound the native preview decoder to the same dimensions as the server.
      const header = Uint8Array.from(atob(data.slice(0, 32)), (c) =>
        c.charCodeAt(0),
      );
      if (header.length < 24) throw new Failure(422);
      const dimensions = new DataView(header.buffer);
      if (
        dimensions.getUint32(12) !== 0x49484452 ||
        [16, 20].some((offset) => {
          const size = dimensions.getUint32(offset);
          return size === 0 || size > 8192;
        })
      )
        throw new Failure(422);
    }

    if (meta.mediaType === "application/octet-stream" || !meta.size)
      throw new Failure(422);
    next.push({
      ...meta,
      [deviceBytes]: data,
      key: crypto.randomUUID(),
      upload: null,
    });
    limits(next);
  }
  return next;
}

export async function claudeSuggestions(
  user: Identity,
  sid: string,
  query: string,
  signal: AbortSignal,
) {
  const data = await request(
    "sessions/" + id(sid) + "/inputs/context",
    user,
    { claude: "suggest", query },
    undefined,
    undefined,
    signal,
  );
  check(
    Object.keys(data).length === 2 &&
      data.sessionId === sid &&
      Array.isArray(data.paths) &&
      data.paths.length <= 8 &&
      new Set(data.paths).size === data.paths.length,
  );
  return data.paths.map((value: unknown) => {
    const path = pathOf(value);
    check(
      path
        .split("/")
        .every((part) => !part.startsWith(".") && part.trim() === part),
    );
    return { path, directory: false };
  });
}

export async function contextFiles(
  user: Identity,
  sid: string,
  paths: string[],
  signal: AbortSignal,
  native = false,
): Promise<Reference[]> {
  check(!native || paths.length === 1);
  const data = await request(
    "sessions/" + id(sid) + "/inputs/context",
    user,
    native ? { claude: "read", path: paths[0] } : { paths },
    undefined,
    undefined,
    signal,
  );
  const items = rows(data.items);
  check(data.sessionId === sid && items.length === paths.length);
  return items.map((item, i) => {
    const path = pathOf(item.path);
    const meta = metadata(item);
    check(
      path === paths[i] &&
        path.split("/").at(-1) === meta.name &&
        meta.mediaType === "text/plain",
    );
    return { ...meta, path, version: hash(item.version) };
  });
}

function stored(sid: string, file: Device, reply: Record<string, unknown>) {
  check(reply.sessionId === sid && reply.state === "ready");
  matches(file, metadata(reply));
  return { ...file, upload: id(reply.attachmentId) };
}

export async function lookup(
  user: Identity,
  sid: string,
  file: Device,
  signal: AbortSignal,
) {
  const reply = await request(
    "sessions/" + id(sid) + "/attachments/lookup",
    user,
    { key: file.key },
    undefined,
    undefined,
    signal,
  );
  const result = stored(sid, file, reply);
  if (file.upload !== "unknown") check(result.upload === file.upload);
  return result;
}

export async function cleanup(
  user: Identity,
  sid: string,
  file: Device,
  signal: AbortSignal,
) {
  const checked = await lookup(user, sid, file, signal);
  await request(
    "sessions/" + sid + "/attachments/" + checked.upload,
    user,
    null,
    crypto.randomUUID(),
    { method: "DELETE", editRevision: null },
    signal,
  );
}

export async function capabilities(
  user: Identity,
  project: Target | undefined,
  room: Snapshot,
  signal: AbortSignal,
  modelForTurn?: string,
) {
  if (
    !project ||
    (room.native?.provider !== "codex" &&
      room.native?.provider !== "claude" &&
      room.native?.provider !== "pi" &&
      room.native?.provider !== "rpi")
  )
    throw new Failure(422);
  const probe = await discover(user, project, signal, room.native.provider);
  if (modelForTurn)
    check(
      room.native.provider === "codex" ||
        ((room.native.provider === "pi" || room.native.provider === "rpi") &&
          modelForTurn.split("/")[0] === room.native.model.split("/")[0]),
    );
  if (room.native.provider === "codex" && probe.models[0]) {
    const { model, effort } = room.native;
    const selected = probe.models.find((m) => m.id === model);
    if (selected) {
      if (!selected.efforts.includes(effort)) selected.efforts.push(effort);
    } else
      probe.models.unshift({
        id: model,
        efforts: [effort],
        defaultEffort: effort,
        inputs: ["text"],
        serviceRevision: probe.models[0].serviceRevision,
      });
  }
  const model = probe.models.find(
    (m) => m.id === (modelForTurn ?? room.native?.model),
  );
  if (
    probe.status !== "ready" ||
    !model ||
    (room.profile === "codex" &&
      (model.serviceRevision ?? 1) !== room.profileRevision) ||
    ((room.native.provider === "pi" || room.native.provider === "rpi") &&
      (model.serviceRevision ?? 1) !== room.profileRevision) ||
    probe.host !== room.native.host ||
    probe.root !== room.native.root
  )
    throw new Failure(422);
  return { ...model, models: probe.models };
}

export async function prepareTurn(
  user: Identity,
  project: Target | undefined,
  room: Snapshot,
  draft: string,
  inputs: TurnInputs,
  audience: Audience | undefined,
  signal: AbortSignal,
  update: (items: Pick[]) => void,
): Promise<Action> {
  check(
    !inputs.invalid &&
      draft.trim() &&
      (room.native?.provider === "codex" ||
        room.native?.provider === "pi" ||
        room.native?.provider === "rpi" ||
        (room.native?.provider === "claude" &&
          inputs.items.every((p) => "path" in p))),
  );
  const items = inputs.items.slice();
  limits(items);
  const model = await capabilities(
    user,
    project,
    room,
    signal,
    inputs.modelForTurn,
  );
  if (
    !model.efforts.includes(inputs.effort || room.native.effort) ||
    (items.some((p) => p.mediaType === "image/png") &&
      !model.inputs.includes("image"))
  )
    throw new Failure(422);
  const refs = items.filter((p) => "path" in p);
  if (refs.length) {
    const current = await contextFiles(
      user,
      room.sid,
      refs.map((r) => r.path),
      signal,
    );
    for (const [i, ref] of current.entries()) {
      if (ref.version !== refs[i]!.version || ref.sha256 !== refs[i]!.sha256)
        throw new Failure(409, "STALE");
    }
  }
  const latest = await snapshot(user, room.sid);
  if (
    latest.revision !== room.revision ||
    draftScope(latest) !== draftScope(room) ||
    latest.active
  )
    throw new Failure(409);
  if (items.length) {
    const readers = await viewers(user, room.sid);
    if (
      !audience ||
      readers.revision !== audience.revision ||
      readers.members.length !== audience.members.length ||
      readers.members.some((member) => !audience.members.includes(member))
    )
      throw new Failure(409, "READERS");
  }
  for (const [index, file] of items.entries()) {
    signal.throwIfAborted();
    if ("path" in file) continue;
    if (file.upload) {
      check(file.upload !== "unknown");
      await lookup(user, room.sid, file, signal);
    } else {
      const data = file[deviceBytes];
      check(data && audience);
      // Record uncertainty before the first write, even if navigation or reload
      // races the reply. Never infer that losing the receipt removed the file.
      items[index] = { ...file, upload: "unknown" };
      update(items.slice());
      const { key, name, mediaType, size, sha256 } = file;
      try {
        const reply = await request(
          "sessions/" + room.sid + "/attachments",
          user,
          {
            name,
            mediaType,
            size,
            sha256,
            data,
            aclRevision: audience.revision,
          },
          key,
          undefined,
          signal,
        );
        const saved = stored(room.sid, file, reply);
        items[index] = saved;
        update(items.slice());
      } catch (error) {
        if (
          error instanceof Failure &&
          [400, 403, 409, 413, 422, 429].includes(error.status)
        ) {
          items[index] = file;
          update(items.slice());
        }
        throw error;
      }
    }
  }
  return turnAction(draft, { ...inputs, items }, (file) => id(file.upload));
}

export function fitsTurn(room: Snapshot, draft: string, inputs: TurnInputs) {
  // A stored attachment ID is exactly 32 ASCII bytes. Measure the full
  // command before uploading any device data.
  return fitsCommand(
    room,
    turnAction(draft, inputs, () => "0".repeat(32)),
  );
}

function turnAction(
  draft: string,
  inputs: TurnInputs,
  attachment: (file: Device) => string,
): Action {
  const content: TurnPart[] = [{ type: "text", text: draft }];
  for (const file of inputs.items) {
    if ("path" in file)
      content.push(
        file.startLine !== undefined
          ? {
              type: "line_reference",
              path: file.path,
              version: file.version,
              startLine: file.startLine,
              endLine: file.endLine,
            }
          : {
              type: "file_reference",
              path: file.path,
              version: file.version,
            },
      );
    else
      content.push({
        type: file.mediaType === "image/png" ? "image" : "file",
        attachmentId: attachment(file),
      });
  }
  return {
    type: "turn.start",
    payload: {
      content,
      ...(inputs.effort && {
        overrides: {
          reasoning: inputs.effort,
          ...(inputs.modelForTurn && { modelForTurn: inputs.modelForTurn }),
        },
      }),
    },
  };
}

// Before a session exists the workspace read API supplies file bytes, but
// only a session may issue a reference version. Bind the later receipt to
// exactly the bytes selected in the new-session composer.
export type Selection =
  Pick | { pendingPath: string; size: number; sha256: string };
export async function selectReference(
  user: Identity,
  target: Target,
  pendingPath: string,
  signal: AbortSignal,
) {
  let offset = 0,
    content = "";
  for (;;) {
    const page = await reviewPage(
      user,
      target.workspaceId,
      { project: target.id, workspace: target.workspaceId },
      { kind: "file", path: pendingPath, offset },
      signal,
    );
    if (page.kind !== "file" || page.size > 262144) throw new Failure(413);
    content += page.content;
    if (page.next === null) break;
    offset = page.next;
  }
  const bytes = new TextEncoder().encode(content);
  const sha256 = Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
    (b) => b.toString(16).padStart(2, "0"),
  ).join("");
  return { pendingPath, size: bytes.length, sha256 };
}
