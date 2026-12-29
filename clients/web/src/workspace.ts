import { Failure, id, request, text, type Identity } from "./api";
import { check, rows, sequence, workspaces } from "./sessions";

export type Target = { project: string; workspace: string } | { sid: string };
export type Scope = "staged" | "worktree";
export type Query =
  | { kind: "tree"; path: string; cursor?: string }
  | {
      kind: "search";
      mode?: "content" | "path" | "name";
      path: string;
      q: string;
      cursor?: string;
    }
  | { kind: "file"; path: string; offset: number; match?: string }
  | { kind: "history"; cursor?: string }
  | { kind: "git" }
  | { kind: "diff"; scope: Scope; revision: number; path: string };

type Data = Record<string, unknown>;
const bytes = (s: string) => new TextEncoder().encode(s).length;
export function pathOf(value: unknown) {
  const path = text(value);
  const parts = path.split("/");
  check(
    bytes(path) <= 4096 &&
      parts.length <= 64 &&
      !/[\\:*?"<>|\p{Cc}\p{Cs}\u202a-\u202e\u2066-\u2069]/u.test(path),
  );
  for (const part of parts) {
    check(
      part &&
        !/[. ]$/.test(part) &&
        !/^(nul|con|prn|aux|conin\$|conout\$|(?:com|lpt)[1-9¹²³])$/i.test(
          part.split(".")[0]?.trimEnd() ?? "",
        ),
    );
  }
  return path;
}

function cursor(data: Data, before?: string) {
  if (data.nextCursor === null) return null;
  const next = text(data.nextCursor);
  check(
    next !== before && next.length <= 5500 && /^[a-zA-Z0-9_-]+$/.test(next),
  );
  return next;
}

export function entries(raw: unknown, scope: Scope) {
  return rows(raw).map((item) => {
    const path = pathOf(item.path);
    const original =
      item.originalPath === undefined ? null : pathOf(item.originalPath);
    const change = text(item.change);
    check(
      /^[MADTRC?]$/.test(change) && /^[a-f0-9]{64}$/.test(text(item.digest)),
    );
    return { scope, path, original, change, digest: item.digest };
  });
}

export function parseReview(query: Query, data: Data) {
  switch (query.kind) {
    case "tree": {
      const items = rows(data.items).map((row) => {
        const name = pathOf(row.name);
        check(
          !name.includes("/") &&
            (row.kind === "directory" || row.kind === "file"),
        );
        const path = pathOf(query.path ? query.path + "/" + name : name);
        return { path, name, directory: row.kind === "directory" };
      });
      check(items.length <= 50);
      return {
        kind: query.kind,
        path: query.path,
        items,
        next: cursor(data, query.cursor),
      } as const;
    }
    case "search": {
      const items = rows(data.items).map((row) => {
        const path = pathOf(row.path);
        const offset = sequence(row.offset);
        check(
          offset < 262144 && (!query.path || path.startsWith(query.path + "/")),
        );
        return { path, offset };
      });
      check(items.length <= 50);
      return {
        kind: query.kind,
        items,
        next: cursor(data, query.cursor),
        query,
      } as const;
    }
    case "file": {
      const size = sequence(data.size);
      if (data.kind === "binary")
        return { kind: "binary", size, path: query.path } as const;
      check(
        data.kind === "text" &&
          typeof data.text === "string" &&
          !data.text.includes("\u0000") &&
          sequence(data.offset) === query.offset,
      );
      const firstLine =
        data.firstLine === undefined
          ? query.offset
            ? undefined
            : 1
          : sequence(data.firstLine);
      const previous =
        data.previousOffset == null ? undefined : sequence(data.previousOffset);
      check(
        (firstLine === undefined ||
          (firstLine >= 1 && firstLine <= query.offset + 1)) &&
          (previous === undefined || previous < query.offset),
      );
      const length = bytes(data.text);
      const end = query.offset + length;
      check(
        length <= 16384 &&
          end <= size &&
          (end === size
            ? data.nextOffset === null
            : length > 0 && data.nextOffset === end),
      );
      return {
        kind: query.kind,
        query,
        size,
        content: data.text,
        firstLine,
        previous,
        next: end === size ? null : end,
      } as const;
    }
    case "history": {
      const items = rows(data.items).map((row) => {
        const source = row.source;
        check(
          source === "toolReported" ||
            source === "external" ||
            source === "unknown",
        );
        check(
          Array.isArray(row.evidence) &&
            row.evidence.length > 0 &&
            row.evidence.length <= 3,
        );
        const evidence = row.evidence.map(text);
        check(
          evidence.every((k) =>
            ["toolReport", "external", "workspace"].includes(k),
          ),
        );
        const tool = evidence.includes("toolReport"),
          external = evidence.includes("external");
        check(
          source ===
            (tool === external
              ? "unknown"
              : tool
                ? "toolReported"
                : "external"),
        );
        check(
          typeof row.fixture === "boolean" &&
            (source === "toolReported"
              ? !!text(row.bindingId)
              : row.bindingId === undefined),
        );
        const seq = sequence(row.seq);
        check(seq > Number(query.cursor ?? 0));
        return {
          seq,
          path: pathOf(row.path),
          source,
          evidence,
          binding: source === "toolReported" ? text(row.bindingId) : null,
          fixture: row.fixture,
        };
      });
      check(items.length <= 512);
      const next = cursor(data, query.cursor);
      check(
        next === null ||
          (/^\d+$/.test(next) &&
            sequence(Number(next)) > Number(query.cursor ?? 0)),
      );
      return { kind: query.kind, items, next } as const;
    }
    case "git": {
      const items = [
        ...entries(data.staged, "staged"),
        ...entries(data.changes, "worktree"),
      ];
      check(items.length <= 2048);
      return {
        kind: query.kind,
        items,
        revision: sequence(data.revision),
      } as const;
    }
    case "diff": {
      check(
        data.path === query.path &&
          data.scope === query.scope &&
          typeof data.binary === "boolean",
      );
      if (sequence(data.revision) !== query.revision) throw new Failure(409);
      if (data.binary)
        return {
          kind: query.kind,
          scope: query.scope,
          path: query.path,
          patch: null,
        } as const;
      check(typeof data.patch === "string" && bytes(data.patch) <= 1048576);
      return {
        kind: query.kind,
        scope: query.scope,
        path: query.path,
        patch: data.patch,
      } as const;
    }
  }
}
export type Review = ReturnType<typeof parseReview>;
function read(user: Identity, route: string, signal: AbortSignal) {
  return request(route, user, undefined, undefined, undefined, signal);
}

// Revalidate the target after each response, including a delayed successful
// read. Session evidence is only available in the original owner's context.
export async function resolveWorkspace(
  user: Identity,
  target: Target,
  signal: AbortSignal,
) {
  if ("sid" in target) {
    const value = await read(user, "sessions/" + id(target.sid), signal);
    check(
      value.id === target.sid &&
        (value.shared === false || value.shared === undefined) &&
        text(value.profileId),
    );
    return id(value.workspaceId);
  }
  const spaces = await workspaces(user, target.project, signal);
  const space = id(target.workspace);
  check(spaces.some((w) => w.id === space));
  return space;
}
export async function reviewPage(
  user: Identity,
  workspace: string,
  target: Target,
  query: Query,
  signal: AbortSignal,
) {
  let route = "workspaces/" + id(workspace) + "/";
  const params = new URLSearchParams();
  if ("path" in query && query.path) params.set("path", pathOf(query.path));
  if ("cursor" in query && query.cursor) params.set("cursor", query.cursor);
  switch (query.kind) {
    case "tree":
      route += "tree";
      break;
    case "search":
      if (!query.q.length || bytes(query.q) > 256 || query.q.includes("\u0000"))
        throw new Failure(400);
      params.set("q", query.q);
      if (query.mode && query.mode !== "content")
        params.set("mode", query.mode);
      route += "search";
      break;
    case "file":
      route += "file";
      params.set("offset", String(sequence(query.offset)));
      break;
    case "git":
      route += "git/status";
      break;
    case "diff":
      route += "git/diff";
      params.set("scope", query.scope);
      break;
    case "history":
      check("sid" in target);
      route = "sessions/" + id(target.sid) + "/changes";
      break;
  }
  const data = await read(
    user,
    route + (params.size ? "?" + params : ""),
    signal,
  );
  const page = parseReview(query, data);
  check((await resolveWorkspace(user, target, signal)) === workspace);
  signal.throwIfAborted();
  return page;
}

export type ReviewRequest =
  Query | { kind: "diff"; scope: Scope; path: string };

export async function sessionReview(
  user: Identity,
  sid: string,
  query: ReviewRequest,
  signal: AbortSignal,
) {
  const target = { sid };
  const workspace = await resolveWorkspace(user, target, signal);
  const load = (request: Query) =>
    reviewPage(user, workspace, target, request, signal);
  if (query.kind !== "git" && query.kind !== "diff")
    return { page: await load(query) };

  // A deep link names a path and side, never an authoritative revision.
  // Resolve both against the current authorized status before reading a patch.
  const status = await load({ kind: "git" });
  check(status.kind === "git");
  const selected =
    query.kind === "git"
      ? status.items[0]
      : status.items.find(
          (item) => item.scope === query.scope && item.path === query.path,
        );
  if (!selected) {
    if (query.kind === "diff") throw new Failure(409);
    return { page: status };
  }
  try {
    const page = await load({
      kind: "diff",
      scope: selected.scope,
      path: selected.path,
      revision: status.revision,
    });
    return { status, page };
  } catch (error) {
    // A single unsupported or oversized patch must not block the file list.
    if (!(error instanceof Failure && [400, 413, 422].includes(error.status)))
      throw error;
    check((await resolveWorkspace(user, target, signal)) === workspace);
    signal.throwIfAborted();
    return { page: status, unavailable: true };
  }
}
