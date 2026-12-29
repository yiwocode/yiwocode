import { Failure } from "./api";
import { access, treeStatus, type Status, type Target } from "./git";
import { reports } from "./lineReview";
import { resolveWorkspace, reviewPage } from "./workspace";

export type Destination = Target & {
  sid: string;
  name: string;
  managed: boolean;
  binding: string;
  root: string;
};
export type Report = Awaited<ReturnType<typeof reports>>["items"][number];
export type Row = Status["files"][number];
export type Inspection = Status & { patches: Map<string, string> };

type Checkout = Pick<Status, "head" | "branch">;
export function sameCheckout(a: Checkout, b: Checkout) {
  return a.head === b.head && a.branch === b.branch;
}

export function sameRow(a: Row, b: Row) {
  return (
    a.path === b.path &&
    a.original === b.original &&
    a.scope === b.scope &&
    a.change === b.change &&
    a.digest === b.digest
  );
}

export function changesSince(previous: Row[], next: Row[]) {
  return [
    ...next.filter((row) => !previous.some((old) => sameRow(old, row))),
    ...previous.filter(
      (row) => !next.some((current) => current.path === row.path),
    ),
  ];
}

// The provider reports full object IDs. Git can abbreviate the same pair.
// RPi omits unchanged context. Compare all changed lines at their original
// and resulting coordinates, rejecting incomplete or unsupported hunks.
function edits(patch: string) {
  const rows = patch.split("\n");
  if (rows.pop() !== "") return;
  const result = rows.slice(0, 2);
  let before = 0,
    after = 0,
    left = 0,
    right = 0;
  for (const row of rows.slice(2)) {
    const header = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(row);
    if (header) {
      if (left || right) return;
      before = Number(header[1]);
      after = Number(header[3]);
      left = Number(header[2] ?? 1);
      right = Number(header[4] ?? 1);
    } else {
      if (!/^[ +-]/.test(row)) return;
      if (row[0] !== " ") result.push((row[0] === "+" ? after : before) + row);
      if (row[0] !== "+") {
        before++;
        left--;
      }
      if (row[0] !== "-") {
        after++;
        right--;
      }
      if (left < 0 || right < 0) return;
    }
  }
  if (!left && !right && result.length > 2) return result.join("\n");
}

function sameChanges(a: string, b: string) {
  const changes = edits(a);
  return changes !== undefined && changes === edits(b);
}
export function matchesReport(reported: string, current: string) {
  const report =
    /^(diff --git [^\n]+\n)index ([0-9a-f]{40})\.\.([0-9a-f]{40})(?: 100644)?\n(--- a\/[^\n]+\n\+\+\+ b\/[^\n]+\n@@ [\s\S]+)$/.exec(
      reported,
    );
  const git =
    /^(diff --git [^\n]+\n)index ([0-9a-f]{7,40})\.\.([0-9a-f]{7,40}) 100644\n([\s\S]+)$/.exec(
      current,
    );
  return (
    !!report &&
    !!git &&
    report[1] === git[1] &&
    report[2]!.startsWith(git[2]!) &&
    report[3]!.startsWith(git[3]!) &&
    sameChanges(report[4]!, git[4]!) &&
    !current.includes("\ndiff --git ")
  );
}

export async function verify(target: Destination, signal: AbortSignal) {
  const current = await resolveWorkspace(
    target.user,
    { sid: target.sid },
    signal,
  );
  if (current !== target.workspace) throw new Failure(403);
  return access(target, signal);
}

export async function inspect(
  target: Destination,
  signal: AbortSignal,
): Promise<Inspection> {
  await verify(target, signal);
  const data = await treeStatus(target, signal);
  const patches = new Map<string, string>();
  let remaining = 2 * 1024 * 1024;
  for (const { path, scope } of [...data.staged, ...data.files].slice(0, 128)) {
    if (remaining <= 0) break;
    const page = await reviewPage(
      target.user,
      target.workspace,
      { sid: target.sid },
      { kind: "diff", revision: data.revision, path, scope },
      signal,
    ).catch((e: unknown) => {
      if (!(e instanceof Failure && [400, 413, 422].includes(e.status)))
        throw e;
    });
    if (page?.kind === "diff" && page.patch) {
      remaining -= new TextEncoder().encode(page.patch).length;
      if (remaining >= 0) patches.set(scope + ":" + path, page.patch);
    }
  }
  return { ...data, list: [], patches };
}

export async function matchingTurn(
  target: Destination,
  report: Report,
  data: Inspection,
  signal: AbortSignal,
) {
  const current = await reports(target.user, target.sid, signal);
  if (
    current.partial ||
    report.binding !== target.binding ||
    !report.files.length ||
    !current.items.some(
      (item) =>
        item.turn === report.turn &&
        item.seq === report.seq &&
        item.binding === report.binding,
    ) ||
    new Set(report.files.map((item) => item.path)).size !== report.files.length
  )
    return false;
  return report.files.every(
    ({ path, patch }) =>
      !data.staged.some((i) => i.path === path || i.original === path) &&
      data.files.some(
        (i) => i.path === path && !i.original && i.change === "M",
      ) &&
      matchesReport(patch, data.patches.get("worktree:" + path) ?? ""),
  );
}

// A whole-file write also affects the old name of a rename. Never flatten
// a partial selection or remove an index entry without a matching receipt.
export function editable(
  status: Pick<Status, "files" | "staged">,
  row: Row,
  owned: Row[],
) {
  const overlaps = (other: Row) =>
    [other.path, other.original].some(
      (path) => path && (path === row.path || path === row.original),
    );
  return row.scope === "staged"
    ? !status.files.some(overlaps) && owned.some((item) => sameRow(item, row))
    : !status.staged.some(overlaps);
}
