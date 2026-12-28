import { useCallback, useLayoutEffect, useReducer, useRef } from "react";
import { reviewPosition, type ReviewPosition } from "./drafts";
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
  latest?: boolean;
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
  if (mode === "review" && kind === "latest" && !parts.length)
    return { sid, mode, latest: true };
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
  position: ReviewPosition,
  connected: boolean,
) {
  const owner = JSON.stringify([
    user.serverId,
    user.deviceId,
    user.username,
    sid,
    binding,
  ]);
  const [, refresh] = useReducer((revision: number) => revision + 1, 0);
  const saved = position.tabs;
  const active = connected && saved?.owner === owner ? saved : undefined;
  // A remounted room starts pending. Only an actual disconnect withdraws
  // its verified destinations and selections.
  const wasConnected = useRef(false);
  useLayoutEffect(() => {
    if (wasConnected.current && !connected)
      Object.assign(position, reviewPosition());
    wasConnected.current = connected;
  }, [connected, position]);
  const remember = useCallback(
    (allowed: boolean, destination = hash) => {
      const route = reviewRoute(destination);
      if (!allowed) Object.assign(position, reviewPosition());
      else if (route?.sid === sid) {
        position.tabs = {
          ...(position.tabs?.owner === owner && position.tabs),
          owner,
          [route.mode]:
            route.turn !== undefined
              ? "#session/" + sid + "/review"
              : destination,
        };
      }
      refresh();
    },
    [hash, owner, sid, position],
  );
  return {
    owner,
    files: active?.files ?? "#session/" + sid + "/files",
    review: active?.review ?? "#session/" + sid + "/review",
    remember,
  };
}
