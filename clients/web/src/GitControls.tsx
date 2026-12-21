import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { Failure } from "./api";
import {
  access,
  apply,
  manage,
  preview,
  status,
  treePlan,
  type Status,
  type Target,
  type Preview,
  type Tree,
} from "./git";
import { Plans, TreeReview, GitReview } from "./GitPlans";

type Props = Target & { t: Copy };
type View =
  | { kind: "plans"; data: Status }
  | { kind: "preview"; review: Preview }
  | { kind: "tree"; tree: Tree }
  | { kind: "result"; label: string; detail: string | null }
  | { kind: "error"; label: string }
  | { kind: "lost" }
  | { kind: "waiting" };

export function GitControls(props: Props) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        {props.t("Manage Git", "管理 Git")}
      </button>
      {open && <Panel {...props} close={() => setOpen(false)} />}
    </>
  );
}
function Panel({ t, close, ...input }: Props & { close: () => void }) {
  const [target] = useState<Target>(input);
  const [view, set] = useState<View>({ kind: "waiting" });
  const [overlap, warn] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const active = useRef<AbortController | null>(null);
  const busy = useRef(false);
  const writing = useRef(false);
  useLayoutEffect(() => {
    const el = dialog.current;
    el?.showModal();
    return () => el?.close();
  }, []);
  useLayoutEffect(() => {
    if (view.kind !== "waiting") heading.current?.focus();
  }, [view]);
  const unavailable = t(
    "Git unavailable. Check repository support and refresh.",
    "Git 不可用。请检查仓库支持情况后刷新。",
  );
  useEffect(() => {
    const controller = new AbortController();
    active.current = controller;
    const { signal } = controller;
    let timer: number;
    const lost = () => {
      controller.abort();
      clearTimeout(timer);
      writing.current = false;
      set({ kind: "lost" });
    };
    const poll = async () => {
      try {
        const changed = await access(target, signal);
        if (signal.aborted) return;
        warn(changed);
        timer = window.setTimeout(poll, 2000);
      } catch {
        if (!signal.aborted) lost();
      }
    };
    window.addEventListener("offline", lost);
    if (navigator.onLine) {
      void poll();
      void runLoad();
    } else lost();
    async function runLoad() {
      try {
        const data = await status(target, signal);
        const changed = await access(target, signal);
        if (signal.aborted) return;
        warn(changed);
        set({ kind: "plans", data });
      } catch (e) {
        if (!signal.aborted) {
          if (e instanceof Failure && [409, 422].includes(e.status))
            set({
              kind: "error",
              label: unavailable,
            });
          else lost();
        }
      }
    }
    return () => {
      controller.abort();
      clearTimeout(timer);
      window.removeEventListener("offline", lost);
    };
  }, [target, unavailable]);

  async function run(
    write: boolean,
    task: (signal: AbortSignal) => Promise<View>,
  ) {
    const signal = active.current?.signal;
    if (!signal || signal.aborted || busy.current) return;
    busy.current = true;
    writing.current = write;
    set({ kind: "waiting" });
    try {
      if (write && (await access(target, signal)) && !overlap) {
        warn(true);
        throw new Failure(409);
      }
      const next = await task(signal);
      const changed = await access(target, signal);
      if (!signal.aborted) {
        warn(changed);
        set(next);
      }
    } catch (e) {
      if (signal.aborted) return;
      if (e instanceof Failure && [401, 403, 404].includes(e.status)) {
        active.current?.abort();
        set({ kind: "lost" });
      } else if (e instanceof Failure && [409, 410].includes(e.status)) {
        set({
          kind: "error",
          label: t(
            "Check for changes, dirty or occupied worktrees and expired previews. Refresh and review again.",
            "请核对外部变更、工作树修改或占用以及预览时效。刷新后重新核对。",
          ),
        });
      } else {
        set({
          kind: "error",
          label: write
            ? t(
                "Outcome unknown. Inspect the repository and registrations before another write.",
                "结果未知。再次写入前请核对仓库和登记记录。",
              )
            : t(
                "Cannot verify this plan. Check the inputs, repository and review limits.",
                "无法核验计划。请检查输入、仓库和预览限制。",
              ),
        });
      }
    } finally {
      busy.current = false;
      writing.current = false;
    }
  }
  const refresh = () =>
    void run(false, async (signal) => ({
      kind: "plans",
      data: await status(target, signal),
    }));
  const confirming = view.kind === "preview" || view.kind === "tree";
  return (
    <dialog
      className="file-review git-controls"
      ref={dialog}
      aria-label={t("Manage Git", "管理 Git")}
      onCancel={(e) => {
        if (writing.current) e.preventDefault();
      }}
      onClose={() => close()}
    >
      <div className="review-bar">
        <h3 ref={heading} tabIndex={-1}>
          {t("Manage Git", "管理 Git")}
        </h3>
        <button
          type="button"
          disabled={writing.current}
          onClick={() => dialog.current?.close()}
        >
          {t("Close Git", "关闭 Git")}
        </button>
      </div>
      {view.kind === "lost" ? (
        <p role="alert">
          {t(
            "Access could not be verified. Check the repository before another write.",
            "无法确认权限。再次写入前请核对仓库。",
          )}
        </p>
      ) : (
        <>
          <p>
            {t("Project", "项目")} · <code>{target.project}</code>
          </p>
          <p>
            {t("Default workspace", "默认工作区")} ·{" "}
            <code>{target.workspace}</code>
          </p>
          {overlap && (
            <p role="alert">
              {t("Writable projects may overlap.", "可写项目可能重叠。")}
            </p>
          )}
          {view.kind === "waiting" && (
            <p role="status">{t("Checking Git…", "正在核对 Git…")}</p>
          )}
          {view.kind === "plans" && (
            <Plans
              t={t}
              data={view.data}
              review={(plan) =>
                void run(false, async (signal) => ({
                  kind: "preview",
                  review: await preview(target, view.data, plan, signal),
                }))
              }
              manage={(tree) =>
                void run(false, async () => ({
                  kind: "tree",
                  tree: treePlan(tree),
                }))
              }
            />
          )}
          {view.kind === "preview" && (
            <>
              <GitReview preview={view.review} t={t} />
              <button
                className="primary"
                onClick={() =>
                  void run(true, async (signal) => {
                    if (Date.parse(view.review.expiresAt) <= Date.now())
                      throw new Failure(410);
                    const result = await apply(target, view.review, signal);
                    if (result.state === "completed")
                      return {
                        kind: "result",
                        label: t("Git change completed", "Git 操作已完成"),
                        detail: result.commit,
                      };
                    return {
                      kind: "error",
                      label:
                        result.state === "failed"
                          ? t(
                              "Git change failed. Check the repository.",
                              "Git 操作失败。请核对仓库。",
                            )
                          : t(
                              "Outcome unknown. Check the repository.",
                              "结果未知。请核对仓库。",
                            ),
                    };
                  })
                }
              >
                {t("Confirm Git change", "确认 Git 操作")}
              </button>
            </>
          )}
          {view.kind === "tree" && (
            <>
              <TreeReview tree={view.tree} t={t} />
              <button
                className="primary"
                onClick={() =>
                  void run(true, async (signal) => ({
                    kind: "result",
                    label:
                      view.tree.action === "create"
                        ? t("Worktree created", "工作树已创建")
                        : t("Worktree removed", "工作树已移除"),
                    detail: await manage(target, view.tree, signal),
                  }))
                }
              >
                {view.tree.action === "create"
                  ? t("Confirm creation", "确认创建")
                  : t("Confirm removal", "确认移除")}
              </button>
            </>
          )}
          {view.kind === "result" && (
            <>
              <p role="status">{view.label}</p>
              <code>{view.detail}</code>
            </>
          )}
          {view.kind === "error" && <p role="alert">{view.label}</p>}
          {view.kind !== "waiting" && (
            <button onClick={refresh}>
              {confirming
                ? t("Discard preview", "放弃预览")
                : t("Refresh Git", "刷新 Git")}
            </button>
          )}
        </>
      )}
    </dialog>
  );
}
