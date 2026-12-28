import { id, request, type Identity } from "./api";
import { safeText, type Library } from "./sessions";

type Session = Library["sessions"][number];
export type Filter = "all" | "running" | "requests" | "unread";

function name(value: string) {
  return value.replace(/[\p{Cc}\p{Bidi_Control}]/gu, "�");
}

export function sessionTitle(session: Session, project: string) {
  const { title, profileId } = session;
  const agent =
    profileId === "acp"
      ? "ACP"
      : profileId === "pi"
        ? "Pi"
        : profileId === "grok"
          ? "Grok"
          : profileId === "agy"
            ? "AGY"
            : profileId === "claude"
              ? "Claude Code"
              : profileId === "rpi"
                ? "RPi"
                : profileId?.startsWith("codex")
                  ? "Codex"
                  : profileId;
  // Older clients generated project and timestamp titles. Never strip a
  // timestamp from an arbitrary title chosen by the user.
  const prefix = Array.from(project).slice(0, 100).join("") + " · ";
  const stamp = title.slice(prefix.length);
  if (
    title.startsWith(prefix) &&
    agent &&
    /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC$/.test(stamp)
  )
    return name(agent) + " · " + stamp;
  return name(title);
}

// These tab-local cursors describe activity since the first authorized
// listing. They are independent of the inbox and never issue a read receipt.
export function visit(
  library: Library,
  seen: Map<string, number>,
  sid: string,
  through: number,
) {
  const visible = new Set<string>();
  for (const session of library.sessions) {
    visible.add(session.id);
    if (session.id === sid) seen.set(sid, through);
    else if (!seen.has(session.id)) seen.set(session.id, session.lastSeq);
  }
  for (const id of seen.keys()) if (!visible.has(id)) seen.delete(id);
}

export function navigation(
  library: Library,
  seen: ReadonlyMap<string, number>,
) {
  const projects = new Map(library.projects.map((p) => [p.workspaceId, p]));
  const byId = new Map(library.projects.map((p) => [p.id, p]));
  const duplicates = new Map<string, number>();
  const entries = library.sessions.map((session) => {
    const project = session.projectId
      ? byId.get(session.projectId)
      : projects.get(session.workspaceId);
    const title = sessionTitle(session, project?.name ?? "");
    duplicates.set(title, (duplicates.get(title) ?? 0) + 1);
    return {
      session,
      project,
      title,
      projectName: name(project?.name ?? ""),
      unread: session.lastSeq > (seen.get(session.id) ?? session.lastSeq),
    };
  });
  // Use a stable, short identifier only on otherwise ambiguous rows.
  const prefixes = new Set<string>();
  const repeated = new Set<string>();
  for (const { session } of entries) {
    const prefix = session.id.slice(0, 6);
    if (prefixes.has(prefix)) repeated.add(prefix);
    prefixes.add(prefix);
  }
  for (const entry of entries) {
    if (duplicates.get(entry.title) === 1) continue;
    const prefix = entry.session.id.slice(0, 6);
    entry.title += " · " + (repeated.has(prefix) ? entry.session.id : prefix);
  }
  return entries;
}

export type Entry = ReturnType<typeof navigation>[number];

export function phase(activity: string | undefined) {
  switch (activity) {
    case "accepted":
    case "dispatched":
    case "running":
    case "cancelling":
      return "running";
    case "waiting_approval":
    case "waiting_input":
      return "requests";
  }
}

export function matches(
  entry: Entry,
  query: string,
  filter: Filter,
  branches: ReadonlyMap<string, string>,
) {
  if (
    filter === "unread"
      ? !entry.unread
      : filter !== "all" && phase(entry.session.activity) !== filter
  )
    return false;
  const match = query.trim().toLowerCase();
  return [
    entry.title,
    entry.projectName,
    entry.session.profileId,
    entry.session.model,
    entry.project && branches.get(entry.session.workspaceId),
  ].some((value) => value?.toLowerCase().includes(match));
}

export async function readBranches(
  user: Identity,
  workspaces: string[],
  signal: AbortSignal,
) {
  const queue = new Set(workspaces).values();
  const names = new Map<string, string>();
  let partial = false;
  async function worker() {
    for (const workspace of queue) {
      signal.throwIfAborted();
      try {
        const status = await request(
          "workspaces/" + id(workspace) + "/git/status",
          user,
          undefined,
          undefined,
          undefined,
          signal,
        );
        if (status.branch !== null)
          names.set(workspace, safeText(status.branch));
      } catch {
        // A non-Git directory or one denied workspace cannot block other results.
        partial = true;
      }
    }
  }
  await Promise.all([worker(), worker(), worker()]);
  signal.throwIfAborted();
  return { names, partial };
}
