import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { displayName } from "./administration";
import { Failure, type Identity } from "./api";
import { GitReview, TreeReview } from "./GitPlans";
import {
  access,
  apply,
  branches,
  manage,
  preview,
  status,
  treePlan,
  treeStatus,
  type Preview,
  type Target,
  type Tree,
} from "./git";
import { phase, sessionTitle } from "./navigation";
import { check, type Library, type Workspace } from "./sessions";

export function WriterWarning({ t }: { t: Copy }) {
  return (
    <p role="status">
      {t(
        "Other sessions or projects may write here. Concurrent edits can conflict.",
        "其他会话或项目可能写入此目录。并发修改可能冲突。",
      )}
    </p>
  );
}

type Props = {
  user: Identity;
  project: Library["projects"][number];
  spaces: Workspace[];
  sessions: Library["sessions"];
  initial: string;
  t: Copy;
  cancel: () => void;
  refresh: () => void;
};
type Panel =
  | { kind: "list" | "sessions" }
  | { kind: "rename"; tree: Extract<Tree, { action: "rename" }> }
  | { kind: "create"; choices: Awaited<ReturnType<typeof branches>> }
  | { kind: "branch"; plan: Preview }
  | { kind: "confirm"; tree: Tree }
  | { kind: "error"; message: string; uncertain?: boolean };

type Observation = Awaited<ReturnType<typeof treeStatus>>;

// Keep Git subprocesses bounded. An unavailable repository cannot hide
// unrelated workspaces or prevent returning to an ordinary directory.
function useStatus(target: Target, spaces: Workspace[], revision: number) {
  const [results, set] = useState({
    revision,
    data: new Map<string, Observation | null>(),
  });
  const ids = spaces.map((s) => s.id).join(",");
  useEffect(() => {
    set({ revision, data: new Map() });
    const controller = new AbortController();
    const queue = ids.split(",").values();
    async function load() {
      for (const workspace of queue) {
        const value = await treeStatus(
          { ...target, workspace },
          controller.signal,
        ).catch(() => null);
        if (controller.signal.aborted) return;
        set((previous) => ({
          revision,
          data: new Map(previous.data).set(workspace, value),
        }));
      }
    }
    void load();
    void load();
    return () => controller.abort();
  }, [ids, target, revision]);
  return results.revision === revision
    ? results.data
    : new Map<string, Observation | null>();
}

export function Worktrees({
  user,
  project,
  sessions,
  spaces,
  initial,
  t,
  cancel,
  refresh,
}: Props) {
  const [target] = useState<Target>({
    user,
    project: project.id,
    workspace: project.workspaceId,
  });
  const [selection, select] = useState(initial);
  const [panel, show] = useState<Panel>({ kind: "list" });
  const [revision, renew] = useState(0);
  const [notice, notify] = useState("");
  const [name, edit] = useState("");
  const [existing, choose] = useState("");
  const [pending, wait] = useState(false);
  const active = useRef<AbortController | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const primary = spaces.find((s) => s.id === project.workspaceId && !s.branch);
  const selected = spaces.find((s) => s.id === selection);
  const observations = useStatus(target, spaces, revision);
  const entries = (id: string) =>
    sessions.filter(
      (s) =>
        s.workspaceId === id &&
        (s.projectId ? s.projectId === project.id : id === project.workspaceId),
    );
  const linked = entries(selection);
  const branch =
    panel.kind === "create" &&
    panel.choices.find((row) => row.branch === existing && !row.busy);
  const writable = !!primary?.gitWrite;
  const review = panel.kind === "confirm" && panel.tree;
  const existingTree =
    panel.kind === "rename"
      ? panel.tree
      : review && review.action !== "create" && review;
  const git = observations.get(project.workspaceId);
  const current = observations.get(selection);
  const dirty = (data: Observation) =>
    !!(data.files.length || data.staged.length);
  // A commit on the registered branch changes the removal proof but
  // preserves the execution target for existing and new sessions.
  const mismatch = !!(
    selected?.branch &&
    current &&
    current.branch !== selected.branch
  );
  const unavailable = mismatch || !!(selected?.branch && !current);
  const blocked = !!(
    selected?.busy ||
    linked.length ||
    (current && (dirty(current) || current.head !== selected?.expectedOid))
  );
  const unsafe =
    existingTree &&
    (!selected ||
      blocked ||
      mismatch ||
      !current ||
      existingTree.workspaceId !== selection ||
      existingTree.branch !== selected.branch ||
      existingTree.expectedOid !== selected.expectedOid);
  const changed =
    !writable && ["branch", "create", "rename", "confirm"].includes(panel.kind);
  const conflict = t(
    "Check the branch tip, local changes and sessions using this worktree. Refresh before trying again.",
    "请检查分支提交、工作树改动和占用会话。刷新后再试。",
  );
  const unknown = t(
    "Result unconfirmed. Check local branches and registered worktrees before another change.",
    "结果未知。请先核对本地分支与已登记工作树。",
  );

  useEffect(() => () => active.current?.abort(), []);
  useEffect(() => {
    if (!pending) heading.current?.focus();
  }, [panel.kind, pending]);
  useEffect(() => {
    if (changed) {
      active.current?.abort();
      active.current = null;
      wait(false);
      show({
        kind: "error",
        message: t(
          "Git access changed. Refresh to check access and results.",
          "Git 权限已变化。请刷新并核对权限与结果。",
        ),
      });
    }
  }, [changed, t]);

  function list() {
    notify("");
    show({ kind: "list" });
  }
  function back() {
    if (pending) return;
    if (panel.kind === "list") cancel();
    else if (panel.kind === "error" && panel.uncertain) reload();
    else list();
  }
  function reload() {
    list();
    if (panel.kind === "error" && panel.uncertain) notify(panel.message);
    renew((n) => n + 1);
    refresh();
  }
  async function run(
    write: boolean,
    task: (signal: AbortSignal) => Promise<Panel>,
  ) {
    if (active.current || !writable || changed) return;
    const controller = new AbortController();
    active.current = controller;
    const { signal } = controller;
    wait(true);
    notify("");
    try {
      if (write && (await access(target, signal)) && !primary?.overlap)
        throw new Failure(409);
      const next = await task(signal);
      if (!signal.aborted) show(next);
    } catch (error) {
      if (signal.aborted) return;
      const code = error instanceof Failure ? error.status : 0;
      show({
        kind: "error",
        message: [401, 403, 404].includes(code)
          ? t(
              "No access to this worktree. Refresh and choose an available one.",
              "此工作树不可访问。请刷新并重新选择。",
            )
          : [409, 410].includes(code)
            ? conflict
            : write && (!code || code >= 500)
              ? unknown
              : t(
                  "Check the local branch name and repository, then refresh.",
                  "请核对本地分支名和仓库，然后刷新。",
                ),
      });
    } finally {
      if (!signal.aborted) {
        active.current = null;
        wait(false);
      }
    }
  }
  function start() {
    if (selected?.execute && !unavailable)
      location.hash = "#project/" + project.id + "/new/" + selected.id;
  }
  function create() {
    edit("");
    choose("");
    void run(false, async (signal) => ({
      kind: "create",
      choices: await branches(target, signal),
    }));
  }
  function prepare() {
    void run(false, async (signal) => {
      if (branch)
        return {
          kind: "confirm",
          tree: treePlan({
            action: "create",
            branch: branch.branch,
            expectedOid: branch.expectedOid,
          }),
        };
      const source = await status(target, signal);
      const plan = await preview(
        target,
        source,
        {
          action: "branchCreate",
          branch: name.trim(),
          startPoint: "HEAD",
          revision: source.revision,
        },
        signal,
      );
      check(plan.target && plan.target === source.head);
      return { kind: "branch", plan };
    });
  }
  function confirmBranch(plan: Preview) {
    void run(true, async (signal) => {
      if (Date.parse(plan.expiresAt) <= Date.now()) throw new Failure(410);
      check(plan.plan.action === "branchCreate" && plan.target);
      const result = await apply(target, plan, signal);
      if (result.state !== "completed")
        return {
          kind: "error",
          message: result.state === "failed" ? conflict : unknown,
        };
      signal.throwIfAborted();
      notify(
        t(
          "Branch created. Confirm the separate worktree below.",
          "分支已创建。请核对并确认创建独立工作树。",
        ),
      );
      return {
        kind: "confirm",
        tree: treePlan({
          action: "create",
          branch: plan.plan.branch,
          expectedOid: plan.target,
        }),
      };
    });
  }
  function confirm(tree: Tree) {
    if (unsafe) return;
    void run(true, async (signal) => {
      const key = crypto.randomUUID();
      let id: string;
      try {
        id = await manage(target, tree, signal, key);
      } catch (error) {
        signal.throwIfAborted();
        if (tree.action !== "rename") throw error;
        // A conflict can follow partial publication. Keep a local reference,
        // drop the confirmation and reload status on every exit from recovery.
        return {
          kind: "error",
          uncertain: true,
          message:
            t(
              "Rename unconfirmed. Changes may be partial. Check files, branches and worktree registration before another change. Request ID ",
              "分支改名结果未确认，操作可能只完成了一部分。再次操作前请核对文件、分支和工作树登记。请求 ID ",
            ) + key,
        };
      }
      signal.throwIfAborted();
      select(tree.action === "remove" ? "" : id);
      renew((n) => n + 1);
      notify(
        tree.action === "create"
          ? t("Worktree created", "工作树已创建")
          : tree.action === "rename"
            ? t("Branch renamed", "分支已改名")
            : t("Worktree removed", "工作树已移除"),
      );
      refresh();
      return { kind: "list" };
    });
  }
  const title = {
    list: t("Choose worktree", "选择工作树"),
    rename: t("Rename branch", "重命名分支"),
    create: t("New worktree", "新建工作树"),
    sessions: t("Open a session", "打开会话"),
    branch: t("Review new branch", "核对新分支"),
    confirm: t("Review worktree change", "核对工作树操作"),
    error: t("Check worktrees", "核对工作树"),
  };
  return (
    <section
      className="setup tree-picker"
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing) back();
      }}
    >
      <h2 ref={heading} tabIndex={-1}>
        {title[panel.kind]}
      </h2>
      <p>
        <bdi>{displayName(project.name)}</bdi> ·{" "}
        {t(
          "Running sessions stay in their worktrees.",
          "已有会话保持原工作树。",
        )}
      </p>
      {notice && <p role="status">{notice}</p>}
      {pending && <p role="status">{t("Checking Git…", "正在核对 Git…")}</p>}
      {panel.kind === "error" && <p role="alert">{panel.message}</p>}
      {panel.kind !== "list" &&
        panel.kind !== "sessions" &&
        primary?.overlap && (
          <p role="status">
            {t("Writable projects may overlap.", "可写项目可能重叠。")}
          </p>
        )}
      <fieldset disabled={pending || changed}>
        {panel.kind === "list" && (
          <>
            <div className="rows">
              {spaces.map((space) => {
                const data = observations.get(space.id);
                const linked = entries(space.id);
                const running = linked.some((s) => phase(s.activity));
                const active = selection === space.id;
                return (
                  <button
                    key={space.id}
                    aria-pressed={active}
                    onClick={() => {
                      select(space.id);
                      notify("");
                    }}
                  >
                    <svg
                      width="18"
                      height="18"
                      viewBox="0 0 20 20"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.5"
                      aria-hidden="true"
                    >
                      <circle cx="5" cy="15" r="2" />
                      <circle cx="15" cy="5" r="2" />
                      <path d="M5 13V3m0 10c0-4 10 0 10-6" />
                    </svg>
                    <span>
                      <bdi>
                        {data?.branch ??
                          space.branch ??
                          t("Default workspace", "默认工作区")}
                      </bdi>
                      <small>
                        {space.branch
                          ? "yiwo-" + space.id
                          : t("Project directory", "项目目录")}
                      </small>
                    </span>
                    <span>
                      {active && <b>{t("Selected", "已选")}</b>}
                      {!space.execute && <b>{t("Read only", "只读")}</b>}
                      {(running || space.busy || linked.length > 0) && (
                        <b>
                          {running
                            ? t("Running", "运行中")
                            : t("In use", "使用中")}
                        </b>
                      )}
                      <b>
                        {data
                          ? dirty(data)
                            ? t("Modified", "有改动")
                            : t("Clean", "干净")
                          : data === null
                            ? t("Git unavailable", "Git 不可用")
                            : "…"}
                      </b>
                    </span>
                  </button>
                );
              })}
            </div>
            {selection && !selected && (
              <p role="alert">
                {t(
                  "The selected worktree is unavailable. Choose again.",
                  "所选工作树不可用，请重新选择。",
                )}
              </p>
            )}
            {selected &&
              (selected.busy || selected.overlap || linked.length > 0) && (
                <WriterWarning t={t} />
              )}
            {selected?.branch && blocked && (
              <p>
                {t(
                  "Removal requires a clean worktree at its original commit with no linked sessions.",
                  "仅可移除仍在初始提交、干净且未关联会话的工作树。",
                )}
              </p>
            )}
            {mismatch && <p role="alert">{conflict}</p>}
            {selected?.branch && current === null && (
              <p role="alert">
                {t(
                  "Git status unavailable. Verify this worktree and refresh.",
                  "无法核对 Git 状态。请检查此工作树并刷新。",
                )}
              </p>
            )}
            {git === null && !selected?.branch && (
              <p>
                {t(
                  "New worktrees require an accessible Git repository. You can continue in the project directory.",
                  "创建工作树需要可访问的 Git 仓库。可继续使用项目目录。",
                )}
              </p>
            )}
          </>
        )}
        {panel.kind === "sessions" && (
          <>
            <p>
              {current?.branch ?? selected?.branch} ·{" "}
              {selected?.branch
                ? "yiwo-" + selection
                : t("Project directory", "项目目录")}
            </p>
            <div className="rows">
              {selected &&
                linked.map((s) => (
                  <a key={s.id} href={"#session/" + s.id}>
                    <bdi>{sessionTitle(s, project.name)}</bdi>
                    <small>
                      {s.profileId} · {s.id.slice(0, 8)}{" "}
                      {s.shared && t("View only", "只读")}
                    </small>
                  </a>
                ))}
            </div>
            {!selected || !linked.length ? (
              <p role="alert">{conflict}</p>
            ) : (
              <p>
                {t(
                  "A new session here shares files with existing sessions. Concurrent edits can conflict.",
                  "在此新建会话会共享已有会话的文件，并发修改可能冲突。",
                )}
              </p>
            )}
          </>
        )}
        {panel.kind === "create" && (
          <>
            <label>
              {t("Local branch", "本地分支")}
              <select value={existing} onChange={(e) => choose(e.target.value)}>
                <option value="">
                  {t(
                    "New branch from project HEAD",
                    "从项目默认工作区 HEAD 新建分支",
                  )}
                </option>
                {panel.choices.map((row) => (
                  <option
                    key={row.branch}
                    value={row.branch}
                    disabled={row.busy}
                  >
                    {row.branch}
                    {row.busy && t(" · Checked out", " · 已检出")}
                  </option>
                ))}
              </select>
            </label>
            {!existing && (
              <label>
                {t("New branch name", "新分支名")}
                <input
                  autoComplete="off"
                  maxLength={128}
                  value={name}
                  onChange={(e) => edit(e.target.value)}
                />
              </label>
            )}
            <p>
              {t("Starting commit", "起始提交")} ·{" "}
              {branch ? branch.branch : (git?.branch ?? "HEAD")} ·{" "}
              <code>{branch ? branch.expectedOid : (git?.head ?? "—")}</code>
            </p>
            <p>
              {t(
                "The worktree starts from committed files. Uncommitted edits stay where they are.",
                "工作树基于已提交文件创建。未提交的修改保留在原目录。",
              )}
            </p>
          </>
        )}
        {panel.kind === "rename" && (
          <>
            <p>
              <code>yiwo-{panel.tree.workspaceId}</code> ·{" "}
              <bdi>{panel.tree.branch}</bdi>
            </p>
            <label>
              {t("New branch name", "新分支名")}
              <input
                autoComplete="off"
                maxLength={128}
                value={name}
                onChange={(e) => {
                  notify("");
                  edit(e.target.value);
                }}
              />
            </label>
          </>
        )}
        {panel.kind === "branch" && <GitReview preview={panel.plan} t={t} />}
        {review && <TreeReview tree={review} t={t} />}
        {unsafe && <p role="alert">{conflict}</p>}
        <div className="foot">
          <button onClick={back}>{t("Cancel", "取消")}</button>
          {(panel.kind === "error" || panel.kind === "list") && (
            <button onClick={reload}>{t("Refresh", "刷新")}</button>
          )}
          {panel.kind === "list" && (
            <>
              {writable && selected?.branch && selected.expectedOid && (
                <>
                  <button
                    disabled={blocked || !current || mismatch}
                    onClick={() => {
                      if (!selected.branch || !selected.expectedOid) return;
                      edit("");
                      show({
                        kind: "rename",
                        tree: {
                          action: "rename",
                          workspaceId: selected.id,
                          branch: selected.branch,
                          expectedOid: selected.expectedOid,
                          newBranch: "",
                        },
                      });
                    }}
                  >
                    {t("Rename branch", "重命名分支")}
                  </button>
                  <button
                    disabled={blocked || !current || mismatch}
                    onClick={() => {
                      if (selected.branch && selected.expectedOid)
                        show({
                          kind: "confirm",
                          tree: {
                            action: "remove",
                            workspaceId: selected.id,
                            branch: selected.branch,
                            expectedOid: selected.expectedOid,
                          },
                        });
                    }}
                  >
                    {t("Remove worktree", "移除工作树")}
                  </button>
                </>
              )}
              {writable && git !== null && (
                <button disabled={!git} onClick={create}>
                  <span aria-hidden="true">＋ </span>
                  {t("New worktree", "新建工作树")}
                </button>
              )}
              <button
                className="primary"
                disabled={
                  !selected ||
                  (!linked.length && (!selected.execute || unavailable))
                }
                onClick={() =>
                  linked.length ? show({ kind: "sessions" }) : start()
                }
              >
                {t("Use this worktree", "使用此工作树")}
              </button>
            </>
          )}
          {panel.kind === "sessions" && (
            <button
              disabled={!selected?.execute || unavailable}
              onClick={start}
            >
              {t("New session", "新建会话")}
            </button>
          )}
          {panel.kind === "create" && (
            <button
              className="primary"
              disabled={!branch && !name.trim()}
              onClick={prepare}
            >
              {branch
                ? t("Review creation", "核对创建")
                : t("Preview branch", "预览分支")}
            </button>
          )}
          {panel.kind === "rename" && (
            <button
              className="primary"
              disabled={
                unsafe ||
                !name.trim() ||
                name.trim().toLowerCase() === panel.tree.branch.toLowerCase()
              }
              onClick={() =>
                void run(false, async (signal) => {
                  const proposed = name.trim().toLowerCase() + "/";
                  const rows = await branches(target, signal);
                  signal.throwIfAborted();
                  if (
                    rows.some(({ branch }) => {
                      const existing = branch.toLowerCase() + "/";
                      return (
                        existing.startsWith(proposed) ||
                        proposed.startsWith(existing)
                      );
                    })
                  ) {
                    notify(
                      t(
                        "Branch already exists or conflicts. Enter another name.",
                        "分支已存在或名称冲突，请换一个名称。",
                      ),
                    );
                    return panel;
                  }
                  return {
                    kind: "confirm",
                    tree: treePlan({ ...panel.tree, newBranch: name.trim() }),
                  };
                })
              }
            >
              {t("Review rename", "核对改名")}
            </button>
          )}
          {panel.kind === "branch" && (
            <button
              className="primary"
              onClick={() => confirmBranch(panel.plan)}
            >
              {t("Confirm branch creation", "确认创建分支")}
            </button>
          )}
          {review && (
            <button
              className="primary"
              disabled={unsafe}
              onClick={() => confirm(review)}
            >
              {review.action === "rename"
                ? t("Confirm rename", "确认改名")
                : review.action === "remove"
                  ? t("Confirm removal", "确认移除")
                  : t("Confirm creation", "确认创建")}
            </button>
          )}
        </div>
      </fieldset>
    </section>
  );
}
