import { useCallback, useState } from "react";
import { id, type Identity } from "./api";
import { sequence } from "./sessions";
import { pathOf, type Query, type Scope } from "./workspace";

type Location =
  | Extract<Query, { kind: "file" | "tree" }>
  | { kind: "diff"; path: string; scope: Scope };
type Route = {
  sid: string;
  mode: "files" | "review";
  turn?: string;
  query?: Location;
};

// Only publish a relative location. Searches, pagination cursors, and
// authorization or revision data stay out of shareable browser links.
export function reviewHref(sid: string, query: Location) {
  const base = "#session/" + id(sid);
  if (query.kind === "tree" && !query.path) return base + "/files";
  const path = encodeURIComponent(pathOf(query.path));
  switch (query.kind) {
    case "tree":
      return base + "/files/tree/" + path;
    case "file":
      return base + "/files/file/" + sequence(query.offset) + "/" + path;
    case "diff":
      return base + "/review/" + query.scope + "/" + path;
  }
}

export function reviewRoute(hash: string): Route | undefined {
  const [prefix, sid, mode, kind, ...parts] = hash.split("/");
  if (
    prefix !== "#session" ||
    !sid ||
    !/^[0-9a-f]{32}$/.test(sid) ||
    (mode !== "files" && mode !== "review")
  )
    return;
  if (kind === undefined) return { sid, mode };
  if (mode === "review" && kind === "all" && !parts.length)
    return { sid, mode, turn: "" };
  if (
    mode === "review" &&
    kind === "turn" &&
    parts.length === 1 &&
    parts[0] &&
    /^[0-9a-f]{32}$/.test(parts[0])
  )
    return { sid, mode, turn: parts[0] };
  try {
    const path = pathOf(decodeURIComponent(parts.at(-1) ?? ""));
    let query: Location;
    if (mode === "files" && kind === "file")
      query = { kind, path, offset: sequence(Number(parts[0])) };
    else if (mode === "files" && kind === "tree") query = { kind, path };
    else if (mode === "review" && (kind === "staged" || kind === "worktree"))
      query = { kind: "diff", path, scope: kind };
    else return;
    if (reviewHref(sid, query) === hash) return { sid, mode, query };
  } catch {
    // Reject malformed escapes, unsafe paths and out-of-range offsets.
  }
}

export function useReviewTabs(
  sid: string,
  hash: string,
  user: Identity,
  binding: string,
) {
  const owner = JSON.stringify([
    user.serverId,
    user.deviceId,
    user.username,
    sid,
    binding,
  ]);
  const [saved, save] = useState<{
    owner: string;
    files?: string;
    review?: string;
  }>();
  const active = saved?.owner === owner ? saved : undefined;
  const remember = useCallback(
    (allowed: boolean) => {
      const route = reviewRoute(hash);
      if (!allowed) save(undefined);
      else if (route?.sid === sid)
        save((previous) => ({
          ...(previous?.owner === owner && previous),
          owner,
          [route.mode]:
            route.turn !== undefined ? "#session/" + sid + "/review" : hash,
        }));
    },
    [hash, owner, sid],
  );
  return {
    owner,
    files: active?.files ?? "#session/" + sid + "/files",
    review: active?.review ?? "#session/" + sid + "/review",
    remember,
  };
}
