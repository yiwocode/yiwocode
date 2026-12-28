import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { Failure } from "./api";
import { apply, lookup, preview, paths, type Plan, type Preview } from "./git";
import { GitReview } from "./GitPlans";
import {
  changesSince,
  inspect,
  matchingTurn,
  sameCheckout,
  sameRow,
  verify,
  type Destination,
  type Inspection,
  type Report,
  type Row,
} from "./reviewedIndex";
import { IndexChoices } from "./IndexChoices";
import "./sessionGit.css";

type Pending = {
  key: string;
  expected: Pick<Plan, "action" | "revision">;
  review?: Preview;
};
export type Draft = {
  message: string;
  own: Row[];
  pending?: Pending;
  last?: Inspection;
};
type Props = {
  target: Destination;
  report: Report | null;
  t: Copy;
  draft: Draft;
  close: () => void;
};
type State = {
  data?: Inspection;
  ready?: Preview;
  changed?: Row[];
  notice?: string;
  lost?: boolean;
  waiting?: boolean;
};

export function SessionGit({ target: input, report, t, draft, close }: Props) {
  const [target] = useState(input);
  const [view, set] = useState<State>({ waiting: true });
  const [message, edit] = useState(draft.message);
  const [picked, choose] = useState<Row[]>([]);
  const [overlap, warn] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const controller = useRef<AbortController | null>(null);
  const active = useRef(false);
  const writing = useRef(false);
  const { ready, data, changed } = view;
  const unknown = t(
    "Outcome unknown. Check this receipt before another write.",
    "结果未知。继续写入前请核对这次回执。",
  );
  const conflict = t(
    "Preview expired or worktree changed. Review the new differences.",
    "预览过期或工作树已变化，请重新核对差异。",
  );
  const unavailable = t(
    "Git access could not be verified. Return to review and check your permissions.",
    "无法核实 Git 写权限。请返回审阅并检查权限。",
  );
  const ambiguous = t(
    "The report and current changes do not match exactly. Review the full index and select files individually.",
    "本轮报告与实际变更不完全一致。请核对完整索引并逐文件选择。",
  );

  function lose() {
    controller.current?.abort();
    delete draft.last;
    draft.own = [];
    draft.message = "";
    choose([]);
    edit("");
    if (draft.pending) delete draft.pending.review;
    set({
      lost: true,
      notice: draft.pending
        ? t(
            "The write may have taken effect. Restore access and reopen Git to check this receipt.",
            "写入可能已生效。恢复权限后重新打开 Git，核对这次回执。",
          )
        : unavailable,
    });
  }
  function accept(
    next: Inspection,
    notice?: string,
    completed?: Preview,
  ): State {
    const old = draft.last;
    const moved = old && !sameCheckout(old, next);
    const changes = old ? changesSince(old.staged, next.staged) : [];
    const different = moved || changes.length > 0;
    if (moved) draft.own = [];
    draft.own = next.staged.filter((row) =>
      draft.own.some((o) => sameRow(o, row)),
    );
    if (
      completed?.plan.action === "stage" &&
      !moved &&
      sameCheckout(completed, next)
    ) {
      for (const row of next.staged) {
        if (row.original || draft.own.some((o) => sameRow(o, row))) continue;
        const reviewed = completed.patches.find(
          (p) => p.path === row.path,
        )?.patch;
        if (reviewed && reviewed === next.patches.get("staged:" + row.path))
          draft.own.push(row);
      }
    }
    draft.last = next;
    choose((before) =>
      [...next.staged, ...next.files].filter(
        (row) =>
          (!moved &&
            before.some((o) => sameRow(o, row)) &&
            (row.scope !== "staged" ||
              draft.own.some((o) => sameRow(o, row)))) ||
          (completed?.plan.action === "stage" &&
            draft.own.some((o) => sameRow(o, row))),
      ),
    );
    return {
      data: next,
      ...(notice ? { notice } : {}),
      ...(different && !completed ? { changed: changes } : {}),
    };
  }
  async function planFor(source: Inspection, plan: Plan, signal: AbortSignal) {
    const result = await preview(target, source, plan, signal);
    if (
      plan.action === "stage" &&
      result.patches.some(
        (p) => !p.patch || source.patches.get("worktree:" + p.path) !== p.patch,
      )
    )
      throw new Failure(409);
    return result;
  }
  async function load(
    signal: AbortSignal,
    stage?: Report | null,
  ): Promise<State> {
    const next = await inspect(target, signal);
    const state = accept(next);
    if (!stage || state.changed) return state;
    if (!(await matchingTurn(target, stage, next, signal)))
      return { ...state, notice: ambiguous };
    const plan: Plan = {
      action: "stage",
      revision: next.revision,
      paths: stage.files.map((f) => f.path),
    };
    return { ...state, ready: await planFor(next, plan, signal) };
  }
  async function outcome(
    pending: Pending,
    result: Awaited<ReturnType<typeof apply>>,
    signal: AbortSignal,
  ): Promise<State> {
    if (result.state === "unknown") return { notice: unknown };
    const current = await inspect(target, signal);
    if (result.state === "failed")
      return accept(
        current,
        t(
          "Git refused the write. Review again.",
          "Git 拒绝了写入，请重新核对。",
        ),
      );
    const detail = result.commit
      ? t("Local commit created", "已创建本地提交") + " · " + result.commit
      : t("Git change completed", "Git 操作已完成");
    if (result.commit) {
      edit("");
      draft.message = "";
      draft.own = [];
    }
    if (result.commit && current.head !== result.commit)
      return {
        ...accept(current),
        notice:
          detail +
          t(
            " · HEAD has moved. Check the branch.",
            " · HEAD 已移动，请核对分支。",
          ),
      };
    return accept(current, detail, pending.review);
  }
  async function run(
    job: (signal: AbortSignal) => Promise<State>,
    write = false,
  ) {
    const signal = controller.current?.signal;
    if (!signal || signal.aborted || active.current) return;
    active.current = true;
    writing.current = write;
    set({ waiting: true });
    try {
      const risk = await verify(target, signal);
      if (write && risk && !overlap) throw new Failure(409);
      const state = await job(signal);
      const checked = await verify(target, signal);
      if (!signal.aborted) {
        if (state.data) delete draft.pending;
        warn(checked);
        set(state);
      }
    } catch (error) {
      if (signal.aborted) return;
      if (error instanceof Failure && [401, 403, 404].includes(error.status)) {
        lose();
        return;
      }
      if (draft.pending) {
        set({ notice: unknown });
        return;
      }
      if (error instanceof Failure && [409, 410].includes(error.status)) {
        try {
          const next = await inspect(target, signal);
          if (!signal.aborted)
            set({
              ...accept(next),
              changed: changesSince(data?.staged ?? [], next.staged),
              notice: conflict,
            });
          return;
        } catch {
          if (!signal.aborted) lose();
          return;
        }
      }
      set({
        notice: t(
          "Cannot verify the Git plan. Check the repository and refresh.",
          "无法核验 Git 计划。请检查仓库并刷新。",
        ),
      });
    } finally {
      if (!signal.aborted) {
        active.current = false;
        writing.current = false;
      }
    }
  }
  const refresh = () =>
    void run(async (signal) => {
      const pending = draft.pending;
      if (!pending) return load(signal);
      return outcome(
        pending,
        await lookup(target, pending.key, pending.expected, signal),
        signal,
      );
    });
  // One dialog owns its immutable workspace, the initial report and all requests.
  const first = useRef({ load, lose, run, refresh, report });
  useEffect(() => {
    const owner = new AbortController();
    controller.current = owner;
    active.current = false;
    const start = first.current;
    const { signal } = owner;
    if (draft.pending) start.refresh();
    else void start.run((s) => start.load(s, start.report));
    let timer: number;
    const poll = async () => {
      try {
        const risk = await verify(target, signal);
        if (!signal.aborted) {
          warn(risk);
          timer = window.setTimeout(poll, 2000);
        }
      } catch {
        if (!signal.aborted) start.lose();
      }
    };
    timer = window.setTimeout(poll, 2000);
    window.addEventListener("offline", start.lose);
    return () => {
      owner.abort();
      clearTimeout(timer);
      window.removeEventListener("offline", start.lose);
    };
  }, [target, draft]);
  useLayoutEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);
  useLayoutEffect(() => {
    if (!view.waiting) {
      heading.current?.focus();
      dialog.current?.scrollTo(0, 0);
    }
  }, [view]);
  const title = changed
    ? t("Preview invalidated", "提交预览失效")
    : ready
      ? t("Review Git change", "核对 Git 操作")
      : t("Review worktree commit", "核对工作树提交");
  const confirm = () => {
    if (!ready) return;
    void run(async (signal) => {
      if (Date.parse(ready.expiresAt) <= Date.now()) throw new Failure(410);
      const { action, revision } = ready.plan;
      const pending: Pending = {
        key: crypto.randomUUID(),
        expected: { action, revision },
        review: ready,
      };
      draft.pending = pending;
      let result;
      try {
        result = await apply(target, ready, signal, pending.key);
      } catch (e) {
        if (
          e instanceof Failure &&
          [400, 409, 410, 413, 422].includes(e.status)
        )
          delete draft.pending;
        throw e;
      }
      return outcome(pending, result, signal);
    }, true);
  };
  return (
    <dialog
      className="session-git"
      aria-label={title}
      ref={dialog}
      onKeyDown={(e) => e.stopPropagation()}
      onCancel={(e) => {
        e.preventDefault();
        if (writing.current) return;
        if (ready) refresh();
        else close();
      }}
    >
      <article>
        <svg
          width="44"
          height="44"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.7"
          aria-hidden="true"
        >
          <path d="M6 3v12m0 0c0-6 12-2 12-9" />
          <circle cx="6" cy="18" r="3" />
          <circle cx="18" cy="4" r="3" />
        </svg>
        <h2 tabIndex={-1} ref={heading}>
          {title}
        </h2>
        {!view.lost && (
          <p className="git-target">
            {location.host} · <bdi>{target.name}</bdi> /{" "}
            <bdi>{target.root}</bdi> / <bdi>{data?.branch ?? "—"}</bdi> ·{" "}
            {t("Parent", "父提交")}{" "}
            <code title={data?.head ?? ""}>
              {data?.head?.slice(0, 12) ?? "—"}
            </code>
          </p>
        )}
        {overlap && !view.lost && (
          <p role="alert">
            {t("Writable projects may overlap.", "可写项目可能重叠。")}
          </p>
        )}
        {view.waiting && (
          <p role="status">{t("Checking Git…", "正在核对 Git…")}</p>
        )}
        {view.notice && (
          <p role={view.lost || changed || !data ? "alert" : "status"}>
            {view.notice}
          </p>
        )}
        {!view.waiting && draft.pending && (
          <p>
            {t("Receipt", "回执")} · <code>{draft.pending.key}</code>
          </p>
        )}
        {data && ready ? (
          <>
            <GitReview t={t} preview={ready} />
            {ready.plan.action === "commit" && (
              <p>
                {t(
                  "Unstaged changes stay in the worktree. No push.",
                  "未暂存内容保留在工作树中。不会推送。",
                )}{" "}
                {paths(data.files).join(", ")}
              </p>
            )}
            <div className="git-buttons">
              <button onClick={refresh}>
                {t("Discard preview", "放弃预览")}
              </button>
              <button className="primary" onClick={confirm}>
                {ready.commit
                  ? t("Confirm local commit", "确认本地提交")
                  : t("Confirm Git change", "确认 Git 操作")}
              </button>
            </div>
          </>
        ) : data ? (
          <IndexChoices
            {...{ data, t, message, picked, choose, close, refresh }}
            managed={target.managed}
            own={draft.own}
            changed={changed}
            edit={(value) => {
              draft.message = value;
              edit(value);
            }}
            review={(plan) =>
              void run(async (signal) => ({
                data,
                ready: await planFor(data, plan, signal),
              }))
            }
          />
        ) : (
          <div className="git-buttons">
            {!view.waiting && !view.lost && (
              <button onClick={refresh}>
                {draft.pending
                  ? t("Check receipt", "核对回执")
                  : t("Refresh", "刷新")}
              </button>
            )}
            <button
              disabled={!!view.waiting && writing.current}
              onClick={close}
            >
              {t("Return to review", "返回审阅")}
            </button>
          </div>
        )}
      </article>
    </dialog>
  );
}
