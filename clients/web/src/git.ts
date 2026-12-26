import { Failure, id, record, request, text, type Identity } from "./api";
import { check, rows, sequence } from "./sessions";
import { entries, parseReview, pathOf } from "./workspace";

export type Target = { project: string; workspace: string; user: Identity };
export type Plan = { revision: number } & (
  | { action: "branchCreate"; branch: string; startPoint: string }
  | { action: "branchSwitch"; branch: string }
  | { action: "stage" | "unstage"; paths: string[] }
  | { action: "commit"; paths: string[]; message: string }
);
export type Tree = { branch: string; expectedOid: string } & (
  | { action: "create" }
  | { action: "remove"; workspaceId: string }
  | { action: "rename"; workspaceId: string; newBranch: string }
);
type Data = Record<string, unknown>;
type Changes = ReturnType<typeof entries>;
function hash(value: unknown, length = 64) {
  const s = text(value);
  check(s.length === length && /^[a-f0-9]+$/.test(s));
  return s;
}
function oid(value: unknown) {
  return hash(value, 40);
}
function branch(value: unknown) {
  const b = pathOf(value);
  check(
    b.length <= 128 &&
      /^[a-zA-Z0-9_][a-zA-Z0-9_./-]*$/.test(b) &&
      b !== "HEAD" &&
      !b.includes("..") &&
      !b.split("/").some((p) => p.startsWith(".") || p.endsWith(".lock")),
  );
  return b;
}
function changes(data: Data) {
  const staged = entries(data.staged, "staged");
  const files = entries(data.changes, "worktree");
  for (const items of [staged, files]) {
    check(
      items.length <= 2048 &&
        new Set(items.map((i) => i.path)).size === items.length,
    );
  }
  return {
    head: data.head === null ? null : oid(data.head),
    branch: data.branch === null ? null : pathOf(data.branch),
    staged,
    files,
  };
}
export function paths(items: Changes) {
  return [
    ...new Set(
      items.flatMap((i) => (i.original ? [i.original, i.path] : [i.path])),
    ),
  ];
}
const base = (t: Target) => "workspaces/" + id(t.workspace) + "/git/";
const trees = (t: Target) => "projects/" + id(t.project) + "/worktrees";
function get(t: Target, path: string, signal: AbortSignal) {
  return request(path, t.user, undefined, undefined, undefined, signal);
}
export async function access(t: Target, signal: AbortSignal) {
  const reply = await get(
    t,
    "projects/" +
      id(t.project) +
      "/workspaces/" +
      id(t.workspace) +
      "/git-write-check",
    signal,
  );
  check(typeof reply.writableOverlap === "boolean");
  return reply.writableOverlap;
}
export async function branches(t: Target, signal: AbortSignal) {
  const reply = await get(t, base(t) + "branches", signal);
  const result = rows(reply.items).map((item) => {
    check(typeof item.busy === "boolean");
    return {
      branch: branch(item.branch),
      expectedOid: oid(item.expectedOid),
      busy: item.busy,
    };
  });
  check(
    result.length <= 256 &&
      new Set(result.map((row) => row.branch)).size === result.length,
  );
  return result;
}
export async function treeStatus(t: Target, signal: AbortSignal) {
  const data = await get(t, base(t) + "status", signal);
  return { ...changes(data), revision: sequence(data.revision) };
}
export async function status(t: Target, signal: AbortSignal) {
  const data = await treeStatus(t, signal);
  const list = rows((await get(t, trees(t), signal)).items).map((row) => ({
    branch: branch(row.branch),
    expectedOid: oid(row.expectedOid),
    workspaceId: id(row.workspaceId),
  }));
  check(
    list.length <= 32 &&
      new Set(list.map((r) => r.workspaceId)).size === list.length,
  );
  return { ...data, list };
}
export type Status = Awaited<ReturnType<typeof status>>;
function sameFiles(a: Changes, b: Changes) {
  return (
    a.length === b.length &&
    a.every((x, n) => {
      const y = b[n];
      return (
        y &&
        x.path === y.path &&
        x.original === y.original &&
        x.change === y.change &&
        x.digest === y.digest
      );
    })
  );
}
export function parsePreview(
  data: Data,
  workspace: string,
  plan: Plan,
  source: Status,
) {
  const echo = record(data.plan);
  check(
    id(data.workspaceId) === workspace && source.revision === plan.revision,
  );
  check(Object.keys(echo).length === Object.keys(plan).length);
  for (const [k, v] of Object.entries(plan))
    check(JSON.stringify(echo[k]) === JSON.stringify(v));
  const observed = changes(data);
  check(
    observed.head === source.head &&
      observed.branch === source.branch &&
      sameFiles(observed.staged, source.staged),
  );
  const expiresAt = text(data.expiresAt);
  check(Number.isFinite(Date.parse(expiresAt)));
  const risks = data.risks;
  check(
    Array.isArray(risks) &&
      risks.length === 2 &&
      risks.includes("hooksDisabled") &&
      risks.includes("externalWriters"),
  );
  const target = "branch" in plan ? oid(data.targetOid) : null;
  if ("paths" in plan) {
    check(data.targetOid === source.head);
    const selected = new Set(plan.paths);
    const available = plan.action === "stage" ? source.files : source.staged;
    const files = available.filter((i) => selected.has(i.path));
    const covered = paths(files);
    check(
      selected.size > 0 &&
        selected.size === plan.paths.length &&
        selected.size === covered.length &&
        covered.every((p) => selected.has(p)),
    );
    check(sameFiles(observed.files, files));
    if (plan.action === "commit") check(files.length === available.length);
  }
  const commit =
    plan.action === "commit"
      ? {
          tree: oid(data.treeId),
          name: text(record(data.author).name),
          email: text(record(data.author).email),
        }
      : null;
  return {
    ...observed,
    plan,
    target,
    commit,
    expiresAt,
    previewId: id(data.previewId),
    repository: hash(data.repositoryId),
    index: hash(data.indexDigest),
    worktree: hash(data.worktreeDigest),
  };
}
export async function preview(
  t: Target,
  source: Status,
  plan: Plan,
  signal: AbortSignal,
) {
  const data = await request(
    base(t) + "preview",
    t.user,
    plan,
    crypto.randomUUID(),
    undefined,
    signal,
  );
  const review = parsePreview(data, t.workspace, plan, source);
  const patches = [];
  if ("paths" in plan) {
    const scope = plan.action === "stage" ? "worktree" : "staged";
    let remaining = 2 * 1024 * 1024;
    for (const { path } of review.files) {
      const diff = parseReview(
        { kind: "diff", path, scope, revision: plan.revision },
        await get(
          t,
          base(t) + "diff?" + new URLSearchParams({ scope, path }),
          signal,
        ),
      );
      check(diff.kind === "diff");
      remaining -= new TextEncoder().encode(diff.patch ?? "").length;
      if (remaining < 0) throw new Failure(413);
      patches.push(diff);
    }
  }
  return { ...review, patches };
}
export type Preview = Awaited<ReturnType<typeof preview>>;
type ReceiptPlan = Pick<Plan, "action" | "revision">;
export function receipt(reply: Data, key: string, plan: ReceiptPlan) {
  check(reply.requestId === key && sequence(reply.revision) === plan.revision);
  const state = reply.state;
  check(state === "completed" || state === "failed" || state === "unknown");
  const commit =
    state === "completed" && plan.action === "commit"
      ? oid(reply.commitId)
      : null;
  check(commit !== null || reply.commitId === undefined);
  return { state, commit } as const;
}
export async function apply(
  t: Target,
  { previewId, plan }: Preview,
  signal: AbortSignal,
  requestKey?: string,
) {
  const key = requestKey ?? crypto.randomUUID();
  const path = base(t) + "actions";
  try {
    const result = receipt(
      await request(path, t.user, { previewId, plan }, key, undefined, signal),
      key,
      plan,
    );
    if (result.state !== "unknown") return result;
  } catch (e) {
    if (
      signal.aborted ||
      (e instanceof Failure && e.status >= 400 && e.status < 500)
    )
      throw e;
  }
  // Resolve an uncertain result once, without issuing another write.
  const receiptRequest = lookup(t, key, plan, signal);
  if (!requestKey) return receiptRequest;
  // Lookup failure cannot establish that the preceding write was refused.
  return receiptRequest.catch(() => ({
    state: "unknown" as const,
    commit: null,
  }));
}
export async function lookup(
  t: Target,
  key: string,
  plan: ReceiptPlan,
  signal: AbortSignal,
) {
  return receipt(await get(t, base(t) + "actions/" + key, signal), key, plan);
}
export function treePlan(tree: Tree) {
  branch(tree.branch);
  oid(tree.expectedOid);
  if (tree.action !== "create") id(tree.workspaceId);
  if (tree.action === "rename")
    check(branch(tree.newBranch).toLowerCase() !== tree.branch.toLowerCase());
  return tree;
}
export async function manage(
  t: Target,
  tree: Tree,
  signal: AbortSignal,
  requestKey = crypto.randomUUID(),
) {
  const reply = await request(
    trees(t),
    t.user,
    { ...treePlan(tree), confirm: true },
    requestKey,
    undefined,
    signal,
  );
  const workspace = id(reply.workspaceId);
  check(
    tree.action === "create"
      ? workspace !== t.workspace
      : workspace === tree.workspaceId,
  );
  return workspace;
}
