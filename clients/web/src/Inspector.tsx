import * as reviewed from "./reviewedIndex";
import { RunDetails } from "./MenuCommands";
import type { Availability } from "./Capabilities";
import type { Anchor } from "./LineReview";
import { reviewPosition } from "./drafts";
import { useReviewTabs, reviewRoute, reviewHref } from "./reviewRoute";
import { useLayoutEffect, useEffect, useState, useRef } from "react";
import { createPortal } from "react-dom";
import { useStudio } from "./Studio";
import { Tool, Option, Popup, Section, toast, useText, tick, rule } from "./UI";
import { Icon, more, down, spacer } from "./Symbols";
import {
  reviewPage,
  resolveWorkspace,
  type Query,
  type Review,
} from "./workspace";
import { type Target } from "./native";
import { type Conversation } from "./useConversation";
import { ProfileHandoff } from "./Actions";
import { composition } from "./display";
import { Usage } from "./DisplayPanel";
import { transcript } from "./messages";
import {
  lines,
  patchStats,
  reviewSource,
  patchLines,
  type Source,
  type Line,
  reports,
} from "./lineReview";
import { type Reference } from "./turnInputs";
import {
  histories,
  associate,
  viewers,
  changeSession,
  validMember,
  type Histories,
} from "./history";
import * as git from "./git";
import { Failure } from "./api";

type Props = {
  restricted?: boolean;
  live?: Availability | undefined;
  project: Target | undefined;
  c?: Conversation | undefined;
  cite: (ref: Reference | string) => void;
};
type Picked = { path: string; start: number; end: number; ref: Reference };
type CodeProps = {
  anchor?: Anchor | undefined;
  path: string;
  patch?: string;
  text?: string;
  selected: Picked | undefined;
  pick: (p?: Picked) => void;
  sid: string;
};
function highlight(line: string) {
  if (line.length > 1200) return line;
  return line
    .split(
      /('[^']*'|\b(?:return|number|export|function|false|true|def|const|let|import|from)\b|\b\w+(?=\())/g,
    )
    .map((s, i) =>
      i % 2 ? (
        <span
          key={i}
          className={
            s.startsWith("'")
              ? "str"
              : /^(it|expect|toBe)$/.test(s)
                ? "fn"
                : "kw"
          }
        >
          {s}
        </span>
      ) : (
        s
      ),
    );
}
function Code({ anchor, path, patch, text, selected, pick, sid }: CodeProps) {
  const { user, t } = useStudio();
  const container = useRef<HTMLDivElement>(null);
  const [file, load] = useState<Source>(),
    [cap, limit] = useState(400);
  useEffect(() => {
    if (!sid) return;
    const ctl = new AbortController();
    reviewSource(user, sid, path, ctl.signal)
      .then((f) => {
        if (!ctl.signal.aborted) {
          if (
            anchor &&
            f.content === text &&
            anchor.version === f.ref.version &&
            anchor.path === path
          ) {
            if (anchor.start && anchor.end)
              pick({ path, start: anchor.start, end: anchor.end, ref: f.ref });
            limit(anchor.limit ?? 400);
          }
          load(f);
        }
      })
      .catch(() => {
        if (!ctl.signal.aborted && anchor) {
          delete anchor.version;
          delete anchor.reading;
        }
      });
    return () => ctl.abort();
  }, [sid, user, path, patch, text, anchor]);
  const source = file?.ref.path === path ? file : undefined;
  useLayoutEffect(() => {
    const code = container.current,
      pane = code?.closest<HTMLElement>(".inside");
    if (!anchor || !source || !pane || !code) return;
    const version = source.ref.version;
    const saved = anchor.reading;
    if (text !== source.content) {
      delete anchor.version;
      delete anchor.reading;
      return;
    }
    if (saved?.path === path && saved.version === version) {
      pane.scrollTop = saved.top;
      code.scrollLeft = saved.x;
    }
    const save = () => {
      anchor.reading = {
        path,
        version,
        hash: location.hash,
        top: pane.scrollTop,
        x: code.scrollLeft,
        y: 0,
      };
    };
    save();
    pane.addEventListener("scroll", save);
    code.addEventListener("scroll", save);
    return () => {
      pane.removeEventListener("scroll", save);
      code.removeEventListener("scroll", save);
    };
  }, [anchor, source, text, path]);
  useLayoutEffect(() => {
    if (!anchor || !source || source.content !== text) return;
    anchor.path = path;
    anchor.version = source.ref.version;
    anchor.limit = cap;
    if (
      selected &&
      selected.ref.version === anchor.version &&
      selected.path === path
    ) {
      anchor.start = selected.start;
      anchor.end = selected.end;
    } else {
      delete anchor.start;
      delete anchor.end;
    }
  }, [anchor, source, text, path, selected, cap]);
  const rows: Line[] =
    patch !== undefined
      ? patchLines(patch, source)
      : lines(text ?? "").map((raw, i) => ({
          raw: " " + raw,
          number: i + 1,
          kind: "context",
        }));
  let n = 1;
  return (
    <div className="code" ref={container}>
      <div className="source">
        {rows.slice(0, cap).map((row, i) => {
          if (row.hunk) {
            n = Number(/\+(\d+)/.exec(row.raw)?.[1] ?? 1);
            return (
              <div className="hunk" key={i}>
                {row.raw}
              </div>
            );
          }
          if (
            row.kind === "meta" ||
            (/^--- /.test(row.raw) && rows[i + 1]?.raw.startsWith("+++ "))
          )
            return null;
          const op = row.raw[0],
            pos = n;
          if (op !== "-") n++;
          const chosen =
            selected?.path === path &&
            source?.ref.version === selected.ref.version &&
            pos >= selected.start &&
            pos <= selected.end &&
            op !== "-";
          return (
            <button
              key={i}
              className={
                "loc " +
                (op === "+" ? "plus" : op === "-" ? "minus" : "") +
                (chosen ? " chosen" : "")
              }
              aria-label={
                t("Select line ", "选择第 ") +
                pos +
                t("", " 行") +
                " · " +
                row.raw.slice(1)
              }
              onClick={(e) => {
                if (
                  !source ||
                  !row.number ||
                  (!patch && text !== source.content)
                ) {
                  toast(
                    t(
                      "Open the matching current file in a writable session to cite lines.",
                      "请在可写会话中打开对应的当前文件再引用行。",
                    ),
                  );
                  return;
                }
                const from =
                  e.shiftKey &&
                  selected?.path === path &&
                  selected.ref.version === source.ref.version
                    ? selected.start
                    : row.number;
                pick(
                  chosen && !e.shiftKey
                    ? undefined
                    : {
                        path,
                        start: Math.min(from, row.number),
                        end: Math.max(from, row.number),
                        ref: source.ref,
                      },
                );
              }}
            >
              <span className="ln">{pos}</span>
              <span className={op === "+" ? "green" : "red"}>{op}</span>
              <span>{highlight(row.raw.slice(1))}</span>
            </button>
          );
        })}
        {rows.length > cap && (
          <button onClick={() => limit(cap + 400)}>
            {t("More lines", "更多行")}
          </button>
        )}
      </div>
    </div>
  );
}
export function useLoad<T>(
  get: (signal: AbortSignal) => Promise<T>,
  key: string,
) {
  const [state, set] = useState<{ key: string; value?: T; error?: unknown }>();
  useEffect(() => {
    const ctl = new AbortController();
    void get(ctl.signal).then(
      (value) => {
        if (!ctl.signal.aborted) set({ key, value });
      },
      (error) => {
        if (!ctl.signal.aborted) set({ key, error });
      },
    );
    return () => ctl.abort();
  }, [key]);
  return state?.key === key ? state : undefined;
}
export function Inspector(props: Props) {
  const d = useStudio();
  const [local] = useState(() => reviewPosition());
  const c = props.c;
  const tabs = useReviewTabs(
    d.sid,
    location.hash,
    d.user,
    JSON.stringify([c?.state.bindingId, props.project?.workspaceId]),
    c?.saved.review ?? local,
    !!c?.connected,
  );
  const target = document.getElementById("right");
  if (!d.panel || !target || (props.c && props.c.state.sid !== d.sid))
    return null;
  return createPortal(
    <ReviewPanel
      {...props}
      tabs={tabs}
      key={
        d.panel === "files"
          ? tabs.owner + d.panel + c?.connected
          : d.sid + props.project?.workspaceId + d.panel
      }
    />,
    target,
  );
}
function ReviewPanel({
  project,
  c,
  cite,
  live,
  restricted,
  tabs: destinations,
}: Props & { tabs: ReturnType<typeof useReviewTabs> }) {
  const d = useStudio(),
    { t, panel, inspect, sid, user } = d;
  // Keep a reader available for a concurrent client. Opening a large diff
  // must not start a workspace request for every expanded patch at once.
  const reads = useRef(Promise.resolve());
  function readPatch(signal: AbortSignal, work: () => Promise<Review>) {
    const next = reads.current.then(() => {
      signal.throwIfAborted();
      return work();
    });
    reads.current = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  }
  const [revision, reload] = useState(0),
    [selected, pick] = useState<Picked>(),
    [expanded, expand] = useState(false);
  const direct = reviewRoute(location.hash);
  const route =
      direct ??
      (panel === "files" ? reviewRoute(destinations.files) : undefined),
    link = route?.sid === sid ? route.query : undefined;
  const [query, go] = useState<Query>(
      link && link.kind !== "diff" ? link : { kind: "tree", path: "" },
    ),
    [search, find] = useState<string>();
  const current = project
    ? { project: project.id, workspace: project.workspaceId, user }
    : undefined;
  const scope = sid ? { sid } : current;
  const label = t("Close panel", "关闭面板");
  const key = JSON.stringify([panel, revision, query, c?.state.active?.turnId]);
  const data = useLoad(async (signal) => {
    if (!current || !scope || !["diff", "files", "trees"].includes(panel ?? ""))
      return;
    if ((await resolveWorkspace(user, scope, signal)) !== current.workspace)
      throw new Failure(409);
    const [status, page] = await Promise.all([
      git.treeStatus(current, signal).catch(() => undefined),
      panel === "files"
        ? reviewPage(user, current.workspace, scope, query, signal)
        : undefined,
    ]);
    if (panel !== "files" && !status) throw new Failure(403);
    return { status: status ? { ...status, list: [] } : undefined, page };
  }, key);
  const status = data?.value?.status;
  const position = c?.saved.review;
  useLayoutEffect(() => {
    if (panel !== "files" || !data || !sid || !c?.connected) return;
    if (data.error || !data.value?.page) {
      destinations.remember(false);
      pick(undefined);
    } else if (query.kind === "tree" || query.kind === "file") {
      const hash = reviewHref(sid, query);
      if (location.hash !== hash) history.replaceState(null, "", hash);
      destinations.remember(true, hash);
    }
  }, [data, panel, sid, c?.connected, query, destinations.remember]);
  useLayoutEffect(() => {
    pick(undefined);
  }, [key]);
  const page = data?.value?.page;
  useEffect(() => {
    if (current && status?.branch)
      d.named((map) => new Map(map).set(current.workspace, status.branch!));
  }, [status]);
  useEffect(() => {
    const el = document.getElementById("desk")!,
      width = el.style.getPropertyValue("--inspector");
    if (expanded) el.style.setProperty("--inspector", "53vw");
    return () => {
      el.style.setProperty("--inspector", width);
    };
  }, [expanded]);
  const refresh = () => {
    pick(undefined);
    reload((r) => r + 1);
  };
  function visit(next: Query) {
    pick(undefined);
    go(next);
    if (sid && (next.kind === "file" || next.kind === "tree"))
      history.pushState(null, "", reviewHref(sid, next));
  }
  const code = {
    sid: c?.readOnly ? "" : sid,
    pick,
    selected,
    anchor:
      panel === "files" && c?.connected
        ? position?.anchors.current.files
        : undefined,
  };
  const files = status ? [...status.staged, ...status.files] : [];
  const focusDiff = link?.kind === "diff" ? link : undefined;
  const focused = files.find(
    (row) => row.path === focusDiff?.path && row.scope === focusDiff.scope,
  );
  if (focused) files.unshift(...files.splice(files.indexOf(focused), 1));

  const detached =
    panel === "sharing" || panel === "history" || panel === "trees";
  const title =
    panel === "sharing"
      ? t("Sharing and permissions", "分享与权限")
      : panel === "history"
        ? t("Native history", "原生历史")
        : t("Branches and worktrees", "分支与工作树");
  const tabs = [
    ["diff", t("Changes", "变更")],
    ["files", t("Files", "文件")],
    ["output", t("Output", "输出")],
    ["context", t("Run", "运行")],
  ] as const;
  const tools = c
    ? transcript(c.state.messages, c.state.activity).flatMap((row) =>
        "tool" in row ? [row.tool] : [],
      )
    : [];
  const [plan, setPlan] = useState<git.Plan>(),
    [commit, write] = useState<string>();
  function preview(next?: git.Plan) {
    if (next && (restricted || c?.readOnly)) {
      toast(t("This view is read only.", "当前视图只读。"));
      return;
    }
    setPlan(next);
  }
  useEffect(() => {
    if (restricted || c?.readOnly) {
      setPlan(undefined);
      write(undefined);
    }
  }, [restricted, c?.readOnly]);
  const message = useRef("");
  const [basis, reviewIndex] = useState<git.Status>();
  const changed = !!(
    basis &&
    status &&
    (!reviewed.sameCheckout(basis, status) ||
      reviewed.changesSince(basis.staged, status.staged).length)
  );

  function stage(items: git.Status["files"]) {
    if (status && items.length)
      preview({
        revision: status.revision,
        action: items[0]!.scope === "staged" ? "unstage" : "stage",
        paths: git.paths(items),
      });
  }
  const [turn, setTurn] = useState(!!(route?.turn || route?.latest));
  const changes = useLoad(
    async (signal) =>
      turn && sid ? (await reports(user, sid, signal)).items : [],
    String(turn) + key,
  );
  const report = route?.turn
    ? changes?.value?.find((v) => v.turn === route.turn)
    : changes?.value?.at(-1);
  useEffect(() => {
    if (turn && report && route?.latest && route.sid === sid) {
      history.replaceState(
        null,
        "",
        "#session/" + sid + "/review/turn/" + report.turn,
      );
    }
  }, [sid, turn, report, route?.latest]);
  const turnStage = useLoad(
    async (signal) => {
      if (
        !turn ||
        !report ||
        !current ||
        !sid ||
        !c?.state.native ||
        c.readOnly ||
        !project ||
        !status
      )
        return;
      const target = {
        ...current,
        sid,
        binding: c.state.bindingId,
        root: c.state.native.root,
        managed: !!project.managed,
        name: project.name,
      };
      const checked = await reviewed.inspect(target, signal);
      if (
        checked.revision !== status.revision ||
        !reviewed.sameCheckout(checked, status) ||
        reviewed.changesSince(checked.files, status.files).length ||
        !(await reviewed.matchingTurn(target, report, checked, signal))
      )
        return;
      return checked.files.filter((row) =>
        report.files.some((file) => file.path === row.path),
      );
    },
    JSON.stringify([key, turn, report?.turn, report?.seq, status?.revision]),
  );
  const [counts, recordCounts] = useState(
    new Map<string, { added: number; removed: number }>(),
  );
  useEffect(() => {
    recordCounts(new Map());
  }, [status?.revision]);
  const stats = turn
    ? report?.files.map((file) => patchStats(file.patch))
    : files.map((f) => counts.get(f.scope + f.path));
  const totals =
    stats && stats.length && stats.every((v) => v !== undefined)
      ? stats.reduce(
          (a, v) => ({
            added: a.added + v.added,
            removed: a.removed + v.removed,
          }),
          { added: 0, removed: 0 },
        )
      : undefined;
  const warn = (msg: string) => (
    <div className="banner">
      {msg}
      <button onClick={refresh}>{t("Refresh", "刷新")}</button>
    </div>
  );
  return (
    <>
      <header className="topbar row tabs">
        {detached ? (
          <b className="cut">{title}</b>
        ) : (
          tabs.map(
            ([k, name]) =>
              (!c?.state.shared || k === "output" || k === "context") && (
                <button
                  key={k}
                  className={"tab " + (panel === k ? "active" : "")}
                  onClick={() => inspect(k)}
                >
                  {name}
                  {k === "diff" && status && (
                    <span className="badge">
                      {turn ? (report?.files.length ?? 0) : files.length}
                    </span>
                  )}
                </button>
              ),
          )
        )}
        {spacer}
        <Tool
          icon="expand"
          c="wide"
          label={t("Resize review", "调整审阅宽度")}
          onClick={() => expand(!expanded)}
        />
        <Tool icon="x" label={label} onClick={() => inspect(undefined)} />
      </header>
      <div className="inside">
        {panel === "output" ? (
          <>
            <div className="row">
              <Icon name="terminal" />
              <b>{t("Execution log", "执行记录")}</b>
              {spacer}
              {c?.state.active && <i className="spin" />}
            </div>
            <pre className="terminal">
              {tools
                .map(
                  (row) =>
                    (row.start.detail || row.start.label) + "\n" + row.output,
                )
                .join("\n\n") || t("No runs yet", "还没有执行记录")}
            </pre>
          </>
        ) : panel === "context" ? (
          <>
            <h3>{t("Run details", "运行详情")}</h3>
            <div className="card">
              {project?.name} · {c?.state.profile} · {c?.state.native?.model}
              <p>{c?.state.active?.state ?? t("Idle", "空闲")}</p>
            </div>
            {c && <RunReadings c={c} />}
            {live && c && <RunDetails live={live} c={c} />}
          </>
        ) : panel === "history" && project ? (
          <History project={project} />
        ) : panel === "sharing" && c ? (
          <Members c={c} />
        ) : !data ? (
          <i className="spin" />
        ) : !current || data.error ? (
          warn(
            t(
              "Workspace unavailable. Check the project and access.",
              "工作区不可用，请核对项目和权限。",
            ),
          )
        ) : panel === "trees" && status && project ? (
          <Trees
            locked={!!restricted || !!c?.readOnly}
            project={project}
            target={current}
            status={status}
            preview={preview}
            refresh={refresh}
          />
        ) : panel === "files" && page ? (
          <Files
            {...{ project, search, find, visit, page, cite, code, status }}
          />
        ) : (
          status &&
          scope && (
            <>
              <div className="between diffhead">
                <div className="row">
                  <button
                    className="strong"
                    disabled={!sid}
                    onClick={() => {
                      history.pushState(
                        null,
                        "",
                        "#session/" +
                          sid +
                          "/review/" +
                          (turn ? "all" : "latest"),
                      );
                      setTurn(!turn);
                      pick(undefined);
                    }}
                  >
                    {turn
                      ? t("Turn changes", "本轮变更")
                      : t("Workspace", "工作区")}
                    {down}
                  </button>
                  {totals && (
                    <span className="stats">
                      <span className="green">+{totals.added}</span>
                      <span className="red">−{totals.removed}</span>
                    </span>
                  )}
                </div>
                {turn && !!turnStage?.value?.length && (
                  <button
                    className="small mute"
                    onClick={() => stage(turnStage.value!)}
                  >
                    {t("Stage turn changes", "暂存本轮变更")}
                  </button>
                )}
                {!turn && files.length > 0 && (
                  <button
                    className="small mute"
                    onClick={() =>
                      stage(status.files.length ? status.files : status.staged)
                    }
                  >
                    {status.files.length
                      ? t("Stage all", "全部暂存")
                      : t("Unstage", "取消暂存")}
                  </button>
                )}
              </div>
              {focusDiff && !turn && (
                <div className="row small">
                  <span className="grow cut">
                    {focused
                      ? focusDiff.path
                      : t(
                          "Requested change is no longer present",
                          "所请求的变更已不存在",
                        )}
                  </span>
                  <button
                    onClick={() => {
                      history.replaceState(
                        null,
                        "",
                        "#session/" + sid + "/review/all",
                      );
                      refresh();
                    }}
                  >
                    {t("All changes", "全部变更")}
                  </button>
                </div>
              )}
              {turn ? (
                report ? (
                  report.files.map((f) => (
                    <section className="patch" key={f.path}>
                      <div className="row patchTop">{f.path}</div>
                      <Code {...code} path={f.path} patch={f.patch} />
                    </section>
                  ))
                ) : (
                  <div className="banner">
                    {t("No reported changes for this turn", "本轮没有报告变更")}
                  </div>
                )
              ) : files.length ? (
                (focusDiff ? (focused ? [focused] : []) : files).map(
                  (row, i) => (
                    <Patch
                      key={row.scope + row.path + revision + status.revision}
                      {...{ code, row, stage }}
                      folded={i > 7}
                      count={(stats) =>
                        recordCounts((prev) =>
                          new Map(prev).set(row.scope + row.path, stats),
                        )
                      }
                      load={(signal) =>
                        readPatch(signal, () =>
                          reviewPage(
                            user,
                            current.workspace,
                            scope,
                            {
                              kind: "diff",
                              path: row.path,
                              scope: row.scope,
                              revision: status.revision,
                            },
                            signal,
                          ),
                        )
                      }
                    />
                  ),
                )
              ) : (
                <div className="banner">
                  <Icon name="pass" c="green" />
                  {t("No pending changes", "工作区没有待提交的变更")}
                </div>
              )}
              {files.length > 0 && (
                <p className="mute small row">
                  <Icon name="quote" />
                  {t(
                    "Select lines to quote in conversation",
                    "选择代码行，引用到对话中",
                  )}
                </p>
              )}
              <button className="mute small" onClick={refresh}>
                {t("Refresh", "刷新")}
              </button>
            </>
          )
        )}
      </div>
      {selected ? (
        <div className="row commitbar">
          <span className="grow cut">
            {selected.path}:{selected.start}–{selected.end}
          </span>
          <button
            className="neutral"
            onClick={() => {
              cite({
                ...selected.ref,
                startLine: selected.start,
                endLine: selected.end,
              });
              pick(undefined);
            }}
          >
            <Icon name="quote" />
            {t("Quote in conversation", "引用到对话")}
          </button>
          <Tool
            icon="x"
            label={t("Clear selection", "取消选择")}
            onClick={() => pick(undefined)}
          />
        </div>
      ) : (
        panel === "diff" &&
        status &&
        files.length > 0 && (
          <div className="row commitbar">
            <button className="mute small" onClick={() => inspect("trees")}>
              <Icon name="branch" />
              {status.branch}
              {down}
            </button>
            {spacer}
            <button
              className="neutral"
              onClick={() => {
                if (!basis) reviewIndex(status);
                write(message.current);
              }}
            >
              <Icon name="commit" />
              {t("Commit", "提交")}
              {status.staged.length ? " (" + status.staged.length + ")" : ""}
            </button>
          </div>
        )
      )}
      {commit !== undefined && status && (
        <Popup
          title={t("Commit changes", "提交变更")}
          close={() => write(undefined)}
        >
          <p>
            {project?.name} · {status.branch}
          </p>
          {status.staged.length ? (
            <>
              <p className="small">
                {t("Includes all staged files", "包含全部暂存文件")}
              </p>
              <ul>
                {status.staged.map((row) => (
                  <li key={row.path}>{row.path}</li>
                ))}
              </ul>
              {changed && (
                <div className="banner">
                  {t(
                    "The staged files or branch changed. Review the new selection.",
                    "暂存区或分支已变化，请重新核对。",
                  )}
                  <button onClick={() => reviewIndex(status)}>
                    {t("Use current staged files", "选择当前暂存文件")}
                  </button>
                </div>
              )}
              <textarea
                className="field"
                value={commit}
                onChange={(e) => write((message.current = e.target.value))}
                placeholder={t("Commit message", "提交说明")}
              />
              <div className="actions">
                <button
                  className="primary"
                  disabled={changed || !commit.trim()}
                  onClick={() => {
                    preview({
                      action: "commit",
                      message: commit,
                      revision: status.revision,
                      paths: git.paths(status.staged),
                    });
                    write(undefined);
                  }}
                >
                  {t("Review commit", "核对提交")}
                </button>
              </div>
            </>
          ) : (
            <button
              className="border"
              onClick={() => {
                write(undefined);
                stage(status.files);
              }}
            >
              {t("Stage changes first", "先暂存变更")}
            </button>
          )}
        </Popup>
      )}
      {plan && current && status && !restricted && !c?.readOnly && (
        <ConfirmGit
          {...{ plan, status, target: current }}
          refresh={() => {
            if (plan.action === "commit") {
              message.current = "";
              reviewIndex(undefined);
            }
          }}
          close={() => {
            preview(undefined);
            refresh();
          }}
        />
      )}
    </>
  );
}
type SourceProps = Pick<CodeProps, "anchor" | "sid" | "pick" | "selected">;
function Patch({
  count,
  row,
  code,
  stage,
  load,
  folded,
}: {
  count: (stats: { added: number; removed: number }) => void;
  row: git.Status["files"][number];
  code: SourceProps;
  stage: (rows: git.Status["files"]) => void;
  load: (s: AbortSignal) => Promise<Review>;
  folded: boolean;
}) {
  const [hide, fold] = useState(folded),
    t = useText();
  const result = useLoad(
    (s) => (hide ? Promise.resolve(undefined) : load(s)),
    String(hide),
  );
  const patch = result?.value?.kind === "diff" ? result.value.patch : null,
    stats = patch && patchStats(patch);
  useEffect(() => {
    if (stats) count(stats);
  }, [patch]);
  const staged = row.scope === "staged";
  return (
    <section className="patch">
      <div className="row patchTop">
        <button className="grow strong" onClick={() => fold(!hide)}>
          {hide ? more : down}
          <Icon name="file" />
          <span className="cut">{row.path}</span>
        </button>
        {stats && (
          <>
            <span className="green">+{stats.added}</span>
            <span className="red">−{stats.removed}</span>
          </>
        )}
        <Tool
          label={
            staged ? t("Unstage", "取消暂存") : t("Stage file", "暂存文件")
          }
          icon={staged ? "pass" : "plus"}
          c={staged ? "green" : ""}
          onClick={() => stage([row])}
        />
      </div>
      {!hide &&
        (patch ? (
          <Code {...code} path={row.path} patch={patch} />
        ) : !result ? (
          <i className="spin" />
        ) : (
          <div className="banner">
            {t("Patch unavailable or binary file", "差异不可用或文件为二进制")}
          </div>
        ))}
    </section>
  );
}
function Files({
  project,
  search,
  find,
  visit,
  page,
  cite,
  code,
  status,
}: {
  project: Target | undefined;
  search: string | undefined;
  find: (s?: string) => void;
  visit: (q: Query) => void;
  page: Review;
  cite: Props["cite"];
  code: SourceProps;
  status: git.Status | undefined;
}) {
  const { t } = useStudio();
  const [mode, setMode] = useState<"path" | "content">("path");
  const path =
    page.kind === "file"
      ? page.query.path
      : page.kind === "binary" || page.kind === "tree"
        ? page.path
        : "";
  const parent = () =>
    visit({ kind: "tree", path: path.split("/").slice(0, -1).join("/") });
  if (page.kind === "file" || page.kind === "binary")
    return (
      <>
        <div className="between diffhead">
          <button className="strong cut" onClick={parent}>
            <Icon name="back" />
            {path}
          </button>
          <Tool
            icon="attach"
            label={t("Reference file", "引用文件")}
            onClick={() => cite(path)}
          />
        </div>
        {page.kind === "binary" ? (
          <p>
            {t("Binary file", "二进制文件")} · {page.size} B
          </p>
        ) : (
          <>
            {page.query.offset === 0 && page.next === null ? (
              <Code {...code} path={path} text={page.content} />
            ) : (
              <pre className="terminal">{page.content}</pre>
            )}
            {page.next !== null && (
              <button
                onClick={() => visit({ ...page.query, offset: page.next! })}
              >
                {t("Next", "下一页")}
              </button>
            )}
          </>
        )}
      </>
    );
  if (page.kind !== "tree" && page.kind !== "search") return null;
  return (
    <>
      <div className="row diffhead">
        <Icon name="folder" />
        <b className="cut">{path || project?.name}</b>
        {spacer}
        <button
          className="border small"
          onClick={() => {
            if (search !== undefined) visit({ kind: "tree", path: "" });
            find(search === undefined ? "" : undefined);
          }}
        >
          <Icon name="search" />
          {search === undefined ? t("Search", "搜索") : t("Close", "关闭")}
        </button>
      </div>
      {search !== undefined && (
        <>
          <div className="segments">
            <button
              aria-pressed={mode === "path"}
              onClick={() => setMode("path")}
            >
              {t("File name", "文件名")}
            </button>
            <button
              aria-pressed={mode === "content"}
              onClick={() => setMode("content")}
            >
              {t("Contents", "文件内容")}
            </button>
          </div>
          <input
            className="field"
            autoFocus
            placeholder={
              mode === "path"
                ? t("Search file names", "搜索文件名")
                : t("Search contents", "搜索文件内容")
            }
            value={search}
            onChange={(e) => find(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && search)
                visit({ kind: "search", path: "", q: search, mode });
            }}
          />
        </>
      )}
      <p className="row small mute">
        <Icon name="branch" />
        {status?.branch} ·{" "}
        {project?.managed
          ? t("Separate worktree", "独立工作树")
          : t("Project directory", "项目目录")}
      </p>
      {path && <Option icon="back" label=".." onClick={parent} />}
      {page.items.map((item) => (
        <Option
          key={item.path + ("offset" in item ? ":" + item.offset : "")}
          icon={"directory" in item && item.directory ? "folder" : "file"}
          label={"name" in item ? item.name : item.path}
          tail={more}
          onClick={() =>
            visit(
              "directory" in item && item.directory
                ? { kind: "tree", path: item.path }
                : {
                    kind: "file",
                    path: item.path,
                    offset: "offset" in item ? item.offset : 0,
                  },
            )
          }
        />
      ))}
      {page.next && (
        <button
          onClick={() =>
            visit(
              page.kind === "tree"
                ? { kind: "tree", path, cursor: page.next! }
                : { ...page.query, cursor: page.next! },
            )
          }
        >
          {t("More", "更多")}
        </button>
      )}
    </>
  );
}
export function BranchMenu({
  project,
  sid,
  anchor,
  close,
  manage,
  restricted,
}: {
  project: Target;
  sid: string | undefined;
  anchor: HTMLElement;
  close: () => void;
  manage: () => void;
  restricted: boolean;
}) {
  const d = useStudio(),
    { t, user } = d;
  const target = { user, project: project.id, workspace: project.workspaceId };
  const [name, edit] = useState(""),
    [creating, create] = useState(false);
  const [plan, preview] = useState<git.Plan>();
  const [attempt, retry] = useState(0);
  const data = useLoad(
    async (signal) => {
      const scope = sid ? { sid } : target;
      if ((await resolveWorkspace(user, scope, signal)) !== target.workspace)
        throw new Failure(409);
      const status = await git.status(target, signal);
      const branches = await git.branches(target, signal);
      return { status, branches };
    },
    JSON.stringify([sid, target.workspace, attempt]),
  );
  const status = data?.value?.status;
  const root = d.catalog.projects.find((row) => row.id === project.id);
  const title = t("New independent worktree", "新建独立工作树");
  function open(selected: Target) {
    close();
    d.start(selected);
  }
  // Keep focus on the menu while loading. Otherwise the next Enter can
  // activate the second action before the first one has been checked.
  if (!data)
    return (
      <Popup
        key="loading"
        title={t("Branches and worktrees", "分支与工作树")}
        anchor={anchor}
        restore={anchor}
        kind="menu"
        close={close}
      >
        <i className="spin" />
      </Popup>
    );
  if (plan && status && !restricted)
    return (
      <ConfirmGit
        target={target}
        status={status}
        plan={plan}
        close={() => preview(undefined)}
        refresh={() => {
          close();
          if (plan.action === "branchSwitch")
            d.named((old) => new Map(old).set(target.workspace, plan.branch));
          void d.refresh();
        }}
        createTree={
          plan.action === "branchCreate"
            ? (workspaceId) => open({ ...project, workspaceId, managed: true })
            : undefined
        }
      />
    );
  if (creating && status && !restricted)
    return (
      <Popup title={title} close={close} restore={anchor}>
        <p>
          {t("Start from ", "从 ")}
          {status.branch}
          {t(" without uncommitted changes.", " 创建，不带入未提交的修改。")}
        </p>
        <label>
          {t("Branch name", "分支名称")}
          <input
            autoFocus
            className="field"
            value={name}
            onChange={(e) => edit(e.target.value)}
          />
        </label>
        <div className="actions">
          <button onClick={close}>{t("Cancel", "取消")}</button>
          <button
            className="primary"
            disabled={!name.trim() || !status.branch}
            onClick={() =>
              preview({
                action: "branchCreate",
                branch: name.trim(),
                startPoint: status.branch!,
                revision: status.revision,
              })
            }
          >
            {t("Review and create", "复核并创建")}
          </button>
        </div>
      </Popup>
    );
  return (
    <Popup
      title={t("Branches and worktrees", "分支与工作树")}
      anchor={anchor}
      restore={anchor}
      kind="menu"
      close={close}
    >
      <Section>
        {t("Worktree", "工作树")} ·{" "}
        {project.managed
          ? t("Independent", "独立")
          : t("Project directory", "项目目录")}
      </Section>
      <Option
        icon="branch"
        label={title}
        detail={
          status?.branch
            ? t("Create a branch from ", "从 ") +
              status.branch +
              t("", " 创建分支")
            : undefined
        }
        disabled={restricted || !status?.branch || !status.head}
        onClick={() => create(true)}
      />
      <Option
        icon="edit"
        label={t("New session in this worktree", "在此工作树新建会话")}
        onClick={() => open(project)}
      />
      {rule}
      <Section>{t("Available worktrees", "可用工作树")}</Section>
      {root && (
        <Option
          icon="folder"
          label={root.name}
          detail={t("Project directory", "项目目录")}
          tail={tick(target.workspace === root.workspaceId)}
          onClick={() => open(root)}
        />
      )}
      {status?.list.map((w) => (
        <Option
          key={w.workspaceId}
          icon="branch"
          label={w.branch}
          detail={t("Independent worktree", "独立工作树")}
          tail={tick(target.workspace === w.workspaceId)}
          onClick={() =>
            open({ ...project, workspaceId: w.workspaceId, managed: true })
          }
        />
      ))}
      {!data.value ? (
        <Option
          icon="retry"
          label={t("Git unavailable · Retry", "Git 不可用 · 重试")}
          onClick={() => retry((n) => n + 1)}
        />
      ) : (
        !project.managed &&
        status && (
          <>
            {rule}
            <Section>{t("Switch branch", "切换分支")}</Section>
            {data.value.branches.map((b) => (
              <Option
                key={b.branch}
                icon="branch"
                label={b.branch}
                detail={
                  b.busy && status.branch !== b.branch
                    ? t("In use", "正在使用")
                    : undefined
                }
                tail={tick(b.branch === status.branch)}
                disabled={restricted || b.busy || b.branch === status.branch}
                onClick={() =>
                  preview({
                    action: "branchSwitch",
                    branch: b.branch,
                    revision: status.revision,
                  })
                }
              />
            ))}
          </>
        )
      )}
      {rule}
      <Option
        icon="settings"
        label={t("Manage branches and worktrees", "管理分支与工作树")}
        onClick={() => {
          close();
          manage();
        }}
      />
    </Popup>
  );
}

function ConfirmGit({
  createTree,
  plan,
  status,
  target,
  refresh,
  close,
}: {
  createTree?: ((workspaceId: string) => void) | undefined;
  plan: git.Plan;
  status: git.Status;
  target: git.Target;
  refresh: () => void;
  close: () => void;
}) {
  const t = useText(),
    [pending, wait] = useState(false),
    [unknown, receipt] = useState(false),
    [error, fail] = useState("");
  const [key] = useState(() => crypto.randomUUID()),
    [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  const loaded = useLoad(async (signal) => {
    if (await git.access(target, signal)) throw new Failure(409);
    return git.preview(target, status, plan, signal);
  }, key);
  const view = loaded?.value;
  const title = {
    stage: t("Stage", "暂存"),
    unstage: t("Unstage", "取消暂存"),
    commit: t("Commit", "提交"),
    branchSwitch: t("Switch branch", "切换分支"),
    branchCreate: createTree
      ? t("Create worktree and start session", "新建工作树并开始会话")
      : t("Create branch", "新建分支"),
  }[plan.action];
  async function confirm() {
    if (!view || pending) return;
    wait(true);
    try {
      const result = unknown
        ? await git.lookup(target, key, plan, ctl.signal)
        : await git.apply(target, view, ctl.signal, key);
      if (ctl.signal.aborted) return;
      if (result.state === "unknown") {
        receipt(true);
        return;
      }
      if (result.state === "failed") {
        fail(t("Action failed. Refresh changes.", "操作失败，请刷新变更。"));
        return;
      }
      if (createTree && plan.action === "branchCreate" && status.head) {
        try {
          const workspaceId = await git.manage(
            target,
            { action: "create", branch: plan.branch, expectedOid: status.head },
            ctl.signal,
          );
          if (!ctl.signal.aborted) createTree(workspaceId);
        } catch {
          fail(
            t(
              "Branch created. Verify worktrees before continuing.",
              "分支已创建，请核对工作树后继续。",
            ),
          );
        }
        return;
      }
      toast(
        title +
          t(" completed", "完成") +
          (result.commit ? " · " + result.commit.slice(0, 10) : ""),
      );
      close();
      refresh();
    } catch {
      fail(
        t(
          "Could not verify the action. Review current changes before retrying.",
          "无法核实操作结果。请先核对当前变更。",
        ),
      );
    } finally {
      wait(false);
    }
  }
  return (
    <Popup title={title} busy={pending} close={close} width={560}>
      {!loaded ? (
        <i className="spin" />
      ) : !view ? (
        <p role="alert">
          {t(
            "Check write access, overlapping workspaces and current Git state.",
            "请核对写入权限、重叠工作区和当前 Git 状态。",
          )}
        </p>
      ) : (
        <>
          <p>
            {status.branch} · {status.head?.slice(0, 10)}{" "}
            {"startPoint" in plan ? " · " + plan.startPoint : ""}
            {"branch" in plan ? " → " + plan.branch : ""}
          </p>
          {view.commit && "message" in plan && (
            <p>
              {view.commit.name} · {view.commit.email} <br />
              {t("Tree", "提交树")} · {view.commit.tree}
              <br />
              {plan.message}
            </p>
          )}
          {view.patches.map((p) => (
            <details key={p.path} open>
              <summary>{p.path}</summary>
              <pre className="terminal">
                {p.patch ?? t("Binary file", "二进制文件")}
              </pre>
            </details>
          ))}
          <p className="info">
            {t(
              "Git hooks are disabled. Other processes may change files.",
              "Git 钩子已禁用，其他进程仍可能修改文件。",
            )}
          </p>
          {unknown && (
            <div className="banner">
              {t(
                "Outcome unknown. Check receipt before retrying.",
                "结果未知，请先核对回执。",
              )}
            </div>
          )}
        </>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="actions">
        <button disabled={pending} onClick={close}>
          {t("Cancel", "取消")}
        </button>
        <button
          className="primary"
          disabled={!view || pending || !!error}
          onClick={confirm}
        >
          {unknown ? t("Check receipt", "核对回执") : title}
        </button>
      </div>
    </Popup>
  );
}
function Trees({
  locked,
  project,
  target,
  status,
  preview,
  refresh,
}: {
  project: Target;
  target: git.Target;
  status: git.Status;
  locked: boolean;
  preview: (p: git.Plan) => void;
  refresh: () => void;
}) {
  const { t, start } = useStudio(),
    [name, edit] = useState(""),
    [base, fromBranch] = useState(""),
    [tree, choose] = useState<git.Tree>(),
    [pending, wait] = useState(false);
  const result = useLoad(
    async (signal) => ({
      rows: await git.branches(target, signal),
      list: (await git.status(target, signal)).list,
    }),
    target.workspace,
  );
  useEffect(() => {
    if (locked) choose(undefined);
  }, [locked]);
  const rev = status.revision;
  async function confirm() {
    if (!tree || pending || locked) return;
    wait(true);
    try {
      const workspaceId = await git.manage(
        target,
        tree,
        new AbortController().signal,
      );
      if (tree.action === "create")
        start({ ...project, workspaceId, managed: true });
      else refresh();
    } catch {
      toast(
        t(
          "Review worktree status before trying again.",
          "请先核对工作树状态再重试。",
        ),
      );
      refresh();
    } finally {
      choose(undefined);
      wait(false);
    }
  }
  return (
    <>
      <Section>
        {project.name} · {status.branch}
      </Section>
      <label className="row small">
        {t("Start from", "起始分支")}
        <select
          className="field"
          aria-label={t("Start from", "起始分支")}
          value={base || status.branch || ""}
          onChange={(e) => fromBranch(e.target.value)}
        >
          {result?.value?.rows.map((b) => (
            <option key={b.branch} value={b.branch}>
              {b.branch}
            </option>
          ))}
        </select>
      </label>
      <input
        className="field"
        value={name}
        placeholder={t("Branch name", "分支名称")}
        onChange={(e) => edit(e.target.value)}
      />
      <button
        className="border"
        disabled={locked || !name || !status.branch}
        onClick={() =>
          preview({
            action: "branchCreate",
            revision: rev,
            branch: name,
            startPoint: base || status.branch!,
          })
        }
      >
        <Icon name="plus" />
        {t("Create branch", "新建分支")}
      </button>
      <Section>{t("Branches", "分支")}</Section>
      {result?.error !== undefined && (
        <div className="banner">
          {t("Branch management unavailable", "分支管理不可用")}
        </div>
      )}
      {result?.value?.rows.map((b) => (
        <div className="row" key={b.branch}>
          <Option
            icon="branch"
            label={b.branch}
            active={b.branch === status.branch}
            disabled={locked || b.busy || b.branch === status.branch}
            onClick={() =>
              preview({
                action: "branchSwitch",
                revision: rev,
                branch: b.branch,
              })
            }
          />
          {!b.busy && (
            <Tool
              icon="plus"
              disabled={locked}
              label={t("Create worktree", "创建工作树")}
              onClick={() =>
                choose({
                  action: "create",
                  branch: b.branch,
                  expectedOid: b.expectedOid,
                })
              }
            />
          )}
        </div>
      ))}
      <Section>{t("Separate worktrees", "独立工作树")}</Section>
      {result?.value?.list.map((w) => (
        <div className="row" key={w.workspaceId}>
          <Option
            icon="folder"
            label={w.branch}
            onClick={() =>
              start({ ...project, workspaceId: w.workspaceId, managed: true })
            }
          />
          <Tool
            icon="edit"
            disabled={locked || !name.trim()}
            label={t("Rename branch", "重命名分支")}
            onClick={() => choose({ ...w, action: "rename", newBranch: name })}
          />
          <Tool
            icon="x"
            disabled={locked}
            label={t("Remove worktree", "移除工作树")}
            onClick={() => choose({ ...w, action: "remove" })}
          />
        </div>
      ))}
      {tree && (
        <Popup
          close={() => choose(undefined)}
          busy={pending}
          title={
            tree.action === "create"
              ? t("Create worktree", "创建工作树")
              : tree.action === "remove"
                ? t("Remove worktree", "移除工作树")
                : t("Rename branch", "重命名分支")
          }
        >
          <p>
            {tree.branch} · {tree.expectedOid.slice(0, 10)}{" "}
            {"newBranch" in tree && " → " + tree.newBranch}
          </p>
          <div className="actions">
            <button
              className="primary"
              disabled={locked || pending}
              onClick={confirm}
            >
              {t("Confirm", "确认")}
            </button>
          </div>
        </Popup>
      )}
    </>
  );
}
function History({ project }: { project: Target }) {
  const { user, t, jump, refresh } = useStudio();
  const [query, filter] = useState("");
  const [attempt, retry] = useState(0);
  const status = {
    available: t("Available", "可用"),
    external: t("In use elsewhere · View only", "其他程序正在使用 · 仅查看"),
    unverified: t("Occupancy unknown · View only", "无法核实占用情况 · 仅查看"),
    unsupported: t("Unsupported format", "暂不支持此格式"),
  };
  const rows = useLoad(() => histories(user, project.id), project.id + attempt);
  const results = rows?.value?.filter((row) =>
    [
      row.source,
      row.preview?.title,
      row.preview?.model,
      row.state,
      status[row.state],
    ]
      .join(" ")
      .toLowerCase()
      .includes(query.trim().toLowerCase()),
  );
  const [entry, choose] = useState<Histories[number]>(),
    [busy, wait] = useState(false);
  async function connect() {
    if (!entry || busy) return;
    wait(true);
    try {
      const id = await associate(user, project.id, project.workspaceId, entry);
      await refresh();
      await jump(id);
    } catch {
      toast(
        t(
          "Could not verify import. Refresh the list.",
          "无法核实导入结果，请刷新列表。",
        ),
      );
    } finally {
      wait(false);
      choose(undefined);
    }
  }
  return (
    <>
      <input
        className="field"
        placeholder={t("Search native history", "搜索原生历史")}
        value={query}
        onChange={(e) => filter(e.target.value)}
      />
      {rows?.error !== undefined ? (
        <button className="border" onClick={() => retry(attempt + 1)}>
          {t("Could not load history. Retry", "无法加载历史，重试")}
        </button>
      ) : results?.length ? (
        results.map((row) => (
          <Option
            key={row.id}
            label={row.preview?.title ?? row.source}
            detail={[
              row.source,
              row.preview?.model,
              row.preview?.session
                ? t("Open session", "打开会话")
                : status[row.state],
            ]
              .filter(Boolean)
              .join(" · ")}
            disabled={row.state !== "available" && !row.preview?.session}
            onClick={() =>
              row.preview?.session ? jump(row.preview.session) : choose(row)
            }
          />
        ))
      ) : (
        <p>
          {!rows
            ? "…"
            : t("No native sessions available", "没有可用的原生会话")}
        </p>
      )}
      {entry && (
        <Popup
          title={t("Import native history", "导入原生历史")}
          close={() => choose(undefined)}
          busy={busy}
        >
          <p>
            {entry.preview?.title ?? entry.source} · {project.name}
          </p>
          {entry.preview && (
            <p>
              {entry.preview.root} · {entry.preview.model}
            </p>
          )}
          {entry.preview?.note && (
            <div className="banner">{entry.preview.note}</div>
          )}
          <div className="actions">
            <button className="primary" disabled={busy} onClick={connect}>
              {t("Import", "导入")}
            </button>
          </div>
        </Popup>
      )}
    </>
  );
}
function Members({ c }: { c: Conversation }) {
  const { t, user } = useStudio(),
    [revision, reload] = useState(0),
    [target, edit] = useState(""),
    [pending, wait] = useState(false);
  const result = useLoad(() => viewers(user, c.state.sid), String(revision));
  const list = result?.value;
  async function update(action: "grant" | "revoke", name: string) {
    if (!list || pending) return;
    wait(true);
    try {
      await changeSession(user, c.state, {
        action,
        target: name,
        revision: list.revision,
      });
      edit("");
    } catch {
      toast(
        t(
          "Could not verify access. Check the updated member list.",
          "无法核实权限，请核对最新成员列表。",
        ),
      );
    } finally {
      wait(false);
      reload((n) => n + 1);
    }
  }
  return (
    <>
      {list ? (
        <>
          <p>
            {t(
              "Readers can see this conversation, including earlier messages and attachments.",
              "只读成员可以查看会话历史和附件。",
            )}
          </p>
          <input
            className="field"
            placeholder={t("Member ID", "成员 ID")}
            value={target}
            onChange={(e) => edit(e.target.value)}
          />
          <button
            className="primary"
            disabled={
              pending || !validMember(target) || list.members.includes(target)
            }
            onClick={() => update("grant", target)}
          >
            {t("Share read-only", "分享只读权限")}
          </button>
          {list.members.map((m) => (
            <div className="row" key={m}>
              <bdi className="grow">{m}</bdi>
              {list.controls.has(m)
                ? t("Control", "控制")
                : t("Read only", "只读")}
              <button
                className="red"
                disabled={pending}
                onClick={() => update("revoke", m)}
              >
                {t("Revoke", "撤销")}
              </button>
            </div>
          ))}
        </>
      ) : result ? (
        t("No access to member list", "无法访问成员列表")
      ) : (
        "…"
      )}
    </>
  );
}

function RunReadings({ c }: { c: Conversation }) {
  const t = useText();
  const coverage =
    c.display && composition(c.display.items, c.display.coverage);
  return (
    <>
      <div data-readings="">
        {c.display?.items.length ? (
          <>
            {coverage && (
              <p className="info">
                {coverage === "complete"
                  ? t("Complete composition", "完整组成")
                  : t("Partial composition", "部分组成")}
              </p>
            )}
            <Usage items={c.display.items} t={t} />
          </>
        ) : (
          <p className="info">
            {t("Unknown · awaiting readings", "暂无上下文用量数据。")}
          </p>
        )}
      </div>
      <div className="row">
        <button className="border" onClick={c.refresh}>
          {t("Refresh readings", "刷新用量")}
        </button>
        {!c.state.native &&
          !c.state.shared &&
          !c.state.archived &&
          c.permission === "ask" && <ProfileHandoff c={c} />}
      </div>
      {c.state.events
        .filter((e) => e.type === "turn.completed")
        .map((e) => (
          <details key={e.seq} data-seq={e.seq} className="card">
            <summary>
              {t("Completed", "已完成")} · #{e.seq}
            </summary>
            <p className="info">{e.source}</p>
            <p>{e.detail}</p>
          </details>
        ))}
    </>
  );
}
