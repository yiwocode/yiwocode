import {
  memo,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import { highlight } from "./highlight";
import {
  lines,
  lineAt,
  patchLines,
  patchStats,
  reports,
  reviewSource,
  type Source,
  type Line,
} from "./lineReview";
import { contextFiles, type Reference } from "./turnInputs";
import { printable } from "./Markdown";
import type { Timeline } from "./replay";
import { reviewHref } from "./reviewRoute";

export type Anchor = {
  reading?: Readonly<{
    hash: string;
    path: string;
    version: string;
    top: number;
    y: number;
    x: number;
  }>;
  selectedAt?: string;
  path?: string;
  version?: string;
  start?: number;
  end?: number;
  latest?: string;
  turn?: string;
  file?: string;
};
function refused(error: unknown): error is Failure {
  return error instanceof Failure && [401, 403, 404].includes(error.status);
}

export type ReviewActions = {
  hash: string;
  restore: (same?: boolean, key?: string) => void;
  clear: (status: number) => void;
  user: Identity;
  sid: string;
  t: Copy;
  hasReference: (path: string) => boolean;
  quote: ((ref: Reference) => void) | undefined;
  anchor: Anchor;
};
type Props = ReviewActions & {
  path: string;
  patch?: string;
  offset?: number;
  match?: string;
  fallback?: ReactNode;
};

export function LineReview(props: Props) {
  const { user, sid, t, path, patch, fallback, clear } = props;
  const [source, set] = useState<Source>();
  const [status, fail] = useState<number>();
  useEffect(() => {
    const controller = new AbortController();
    void reviewSource(user, sid, path, controller.signal)
      .then(set)
      .catch((err: unknown) => {
        if (controller.signal.aborted) return;
        if (refused(err)) clear(err.status);
        else fail(err instanceof Failure ? err.status : 0);
      });
    return () => controller.abort();
  }, [user, sid, path, clear]);
  const { restore } = props;
  useLayoutEffect(() => {
    if (status !== undefined) restore(false);
  }, [status, restore]);
  if (status !== undefined)
    return (
      <>
        <p role="status">
          {t(
            "Cannot quote this version. Refresh or select another file.",
            "此版本不可引用，请刷新或选择其他文件。",
          )}
        </p>
        {status !== 403 &&
          status !== 404 &&
          status !== 401 &&
          (fallback ?? <pre>{patch}</pre>)}
      </>
    );
  return source ? (
    <Rows {...props} source={source} />
  ) : (
    <p role="status">{t("Checking version…", "核对版本中…")}</p>
  );
}

function Rows({
  path,
  patch,
  offset = 0,
  match,
  t,
  hasReference,
  quote,
  source,
  sid,
  user,
  anchor,
  hash,
  restore,
  clear,
}: Props & { source: Source }) {
  const { content, ref } = source;
  const list = useMemo<Line[]>(
    () =>
      patch === undefined
        ? lines(content).map((raw, i) => ({ raw, number: i + 1 }))
        : patchLines(patch, source),
    [content, patch, source],
  );
  const from = useMemo(() => {
    try {
      return lineAt(content, offset);
    } catch {
      return 0;
    }
  }, [content, offset]);
  const previous =
    anchor.selectedAt === hash &&
    anchor.path === path &&
    anchor.version === ref.version &&
    anchor.start !== undefined &&
    anchor.end !== undefined &&
    list.filter(
      (r) =>
        r.number !== undefined &&
        r.number >= (anchor.start ?? 0) &&
        r.number <= (anchor.end ?? 0),
    ).length ===
      anchor.end - anchor.start + 1;
  const [start, begin] = useState(previous ? anchor.start : undefined);
  const [end, finish] = useState(previous ? anchor.end : undefined);
  const [extend, range] = useState(false);
  const [notice, warn] = useState("");
  const [busy, wait] = useState(false);
  const pending = useRef<AbortController | null>(null);
  useEffect(() => () => pending.current?.abort(), []);
  const canQuote = list.some((row) => row.number !== undefined);
  const first = Math.max(
    0,
    list.findIndex((row) => row.number === (start ?? from)),
  );
  const [reading] = useState(() => {
    const saved = anchor.reading;
    return saved?.hash === hash &&
      saved.path === path &&
      saved.version === ref.version &&
      saved.top < list.length
      ? saved
      : undefined;
  });
  const [top, move] = useState(reading?.top ?? Math.max(0, first - 5));
  const view = useRef<HTMLPreElement>(null);
  const limit = 160;
  const hunks = list.flatMap((row, i) => (row.hunk ? [i] : []));
  const next = hunks.find((i) => i > top);
  const prev = hunks.filter((i) => i < top).at(-1);
  useLayoutEffect(() => {
    restore(!!reading, hash);
  }, [reading, restore, hash]);
  useLayoutEffect(() => {
    const el = view.current;
    if (!el) return;
    const saved = anchor.reading;
    // Page changes start at zero. On remount restore the page independently
    // of the selected line, which can be outside this 160-row window.
    const resume = reading && saved?.top === top ? saved : undefined;
    el.scrollTop = resume?.y ?? 0;
    el.scrollLeft = resume?.x ?? 0;
    const save = () => {
      anchor.reading = {
        hash,
        path,
        version: ref.version,
        top,
        y: el.scrollTop,
        x: el.scrollLeft,
      };
    };
    save();
    el.addEventListener("scroll", save);
    return () => el.removeEventListener("scroll", save);
  }, [top, anchor, hash, path, ref.version, reading]);
  function select(n: number, shift: boolean) {
    const extending = (shift || extend) && start !== undefined;
    const a = extending ? Math.min(start, n) : n;
    const b = extending ? Math.max(start, n) : n;
    if (
      patch !== undefined &&
      list.filter(
        (r) => r.number !== undefined && r.number >= a && r.number <= b,
      ).length !==
        b - a + 1
    ) {
      warn(
        t(
          "Select consecutive lines within one hunk.",
          "请在同一变更块中选择连续行。",
        ),
      );
      return;
    }
    begin(a);
    finish(b);
    range(false);
    warn("");
    Object.assign(anchor, {
      selectedAt: hash,
      path,
      version: ref.version,
      start: a,
      end: b,
    });
  }
  async function submit() {
    if (!quote || !start || !end || busy) return;
    wait(true);
    const controller = new AbortController();
    pending.current = controller;
    try {
      const [current] = await contextFiles(
        user,
        sid,
        [path],
        controller.signal,
      );
      controller.signal.throwIfAborted();
      if (current?.version !== ref.version) throw new Failure(409);
      quote({ ...ref, startLine: start, endLine: end });
    } catch (e) {
      if (controller.signal.aborted) return;
      if (refused(e)) clear(e.status);
      else
        warn(
          e instanceof Failure && e.status === 413
            ? t("Remove another selection to make room.", "请先移除其他选择。")
            : t(
                "Could not verify this version. Refresh and reselect.",
                "无法核对此版本，请刷新重选。",
              ),
        );
    } finally {
      if (!controller.signal.aborted) wait(false);
    }
  }
  const mismatch = !canQuote && !!patch;
  return (
    <div className="line-review">
      <div className="line-tools">
        <bdi>
          {path} · {ref.version.slice(0, 8)}
        </bdi>
        {quote && canQuote && (
          <>
            <button
              disabled={!start}
              aria-pressed={extend}
              onClick={() => range(!extend)}
            >
              {t("Range", "多行")}
            </button>
            <button
              className="quote-action"
              disabled={!start || busy}
              onClick={() => void submit()}
            >
              {hasReference(path)
                ? t("Replace reference", "替换引用")
                : t("Quote", "引用")}
              {start ? " " + start + (end !== start ? "–" + end : "") : ""}
            </button>
          </>
        )}
      </div>
      {mismatch && (
        <p role="status">
          {t("No matching current lines. ", "当前文件与此差异不匹配。")}
          <a href={reviewHref(sid, { kind: "file", path, offset: 0 })}>
            {t("Open current file", "查看当前文件")}
          </a>
        </p>
      )}
      {notice && <p role="alert">{notice}</p>}
      {hunks.length > 1 && (
        <div className="line-tools">
          <button disabled={prev === undefined} onClick={() => move(prev ?? 0)}>
            {t("Previous hunk", "上一块")}
          </button>
          <button disabled={next === undefined} onClick={() => move(next ?? 0)}>
            {t("Next hunk", "下一块")}
          </button>
        </div>
      )}
      <pre tabIndex={0} ref={view}>
        {list.slice(top, top + limit).map(({ number: n, raw, kind }, i) => {
          const selected =
            n !== undefined &&
            start !== undefined &&
            end !== undefined &&
            n >= start &&
            n <= end;
          const mark = match && n === from ? raw.indexOf(match) : -1;
          return (
            <span
              key={i + top}
              className={"code-row " + (kind ?? "")}
              data-selected={selected}
            >
              {n !== undefined && quote ? (
                <button
                  aria-label={t("Line ", "第 ") + n + t("", " 行")}
                  aria-pressed={selected}
                  onClick={(e) => select(n, e.shiftKey)}
                >
                  {n}
                </button>
              ) : (
                <i>{n}</i>
              )}
              <code>
                {patch !== undefined ? (
                  raw
                ) : mark >= 0 ? (
                  <>
                    {highlight(raw.slice(0, mark))}
                    {highlight(raw.slice(mark), match)}
                  </>
                ) : (
                  highlight(raw)
                )}
              </code>
              {"\n"}
            </span>
          );
        })}
      </pre>
      {list.length > limit && (
        <div className="line-tools">
          <button
            disabled={top === 0}
            onClick={() => move(Math.max(0, top - limit))}
          >
            {t("Earlier lines", "前几行")}
          </button>
          <button
            disabled={top + limit >= list.length}
            onClick={() => move(top + limit)}
          >
            {t("More lines", "更多行")}
          </button>
        </div>
      )}
    </div>
  );
}

function Totals({ patch }: { patch: string }) {
  const { added, removed } = patchStats(patch);
  return (
    <span className="change-totals">
      <span>+{added}</span> <span>−{removed}</span>
    </span>
  );
}

function Excerpt({ patch }: { patch: string }) {
  return (
    <span className="change-excerpt">
      {patchStats(patch).excerpt.map((row, i) => (
        <code key={i} className={row.startsWith("+") ? "added" : "deleted"}>
          {printable(row)}
        </code>
      ))}
    </span>
  );
}

export function ReplyChanges({
  activity,
  latest,
  href,
  t,
}: {
  activity: Timeline["activity"];
  latest: string | undefined;
  href: string;
  t: Copy;
}) {
  if (!latest || !/^[0-9a-f]{32}$/.test(latest)) return null;
  // A newer empty or incomplete report supersedes the previous edit.
  const index = activity.findLastIndex(
    (e) => e.turnId === latest && e.itemId.startsWith(latest + "-diff-"),
  );
  const done = activity[index];
  const report = activity[index - 1];
  if (
    done?.type !== "tool.completed" ||
    report?.type !== "tool.delta" ||
    report.itemId !== done.itemId ||
    report.turnId !== latest ||
    report.seq + 1 !== done.seq ||
    report.omitted
  )
    return null;
  const patch = report.detail;
  const files = patch.split(/^diff --git /m).slice(1);
  const paths: string[] = [];
  for (const file of files) {
    const headers = /^--- (.+)\n\+\+\+ (.+)$/m.exec(file.split("\n@@ ", 1)[0]!);
    const next = headers?.[2];
    const path =
      next === "/dev/null"
        ? headers?.[1]?.match(/^a\/(.+)$/)?.[1]
        : next?.match(/^b\/(.+)$/)?.[1];
    if (!path) return null;
    paths.push(path.replace(/\t+$/, ""));
  }
  if (!files[0]) return null;
  return (
    <a className="reply-changes" href={href + report.turnId}>
      {patch.includes("\nGrok edit excerpt.") && (
        <small>
          {t(
            "Grok edit excerpts · Check full lines in the worktree",
            "Grok 编辑片段 · 请在工作树中核对完整行",
          )}
        </small>
      )}
      {patch.includes("\nAGY reported path.") && (
        <small>
          {t(
            "AGY paths · Workspace diff may include other edits",
            "AGY 报告的路径 · 工作区差异可能包含其他编辑",
          )}
        </small>
      )}
      <bdi>{printable(paths[0]!)}</bdi>
      <Excerpt patch={files[0]} />
      {paths[1] && (
        <bdi>
          {printable(paths[1])}
          {paths.length > 2 ? " …" : ""}
        </bdi>
      )}
      <span>
        {t("Review changes", "查看变更")} · {paths.length}{" "}
        <Totals patch={patch} />
      </span>
    </a>
  );
}

// Bound the number of nodes for large patches. Preserve the exact diff text
// even when it exceeds the highlighting budget.
export const PatchLines = memo(function PatchLines({
  patch,
}: {
  patch: string;
}) {
  const nodes: ReactNode[] = [];
  let start = 0;
  while (start < patch.length && nodes.length < 2000) {
    const newline = patch.indexOf("\n", start);
    const end = newline < 0 ? patch.length : newline + 1;
    const line = patch.slice(start, end);
    nodes.push(
      <span
        key={start}
        className={
          line.startsWith("+")
            ? "added"
            : line.startsWith("-")
              ? "deleted"
              : undefined
        }
      >
        {line}
      </span>,
    );
    start = end;
  }
  nodes.push(patch.slice(start));
  return nodes;
});

export function TurnReports({
  stage,
  requested,
  worktree,
  actions,
  children,
}: {
  stage: ((report: import("./reviewedIndex").Report) => void) | undefined;
  requested: string | undefined;
  worktree: string[];
  actions: ReviewActions;
  children: ReactNode;
}) {
  const { user, sid, anchor, t, clear } = actions;
  const [result, set] = useState<Awaited<ReturnType<typeof reports>>>();
  const [failed, fail] = useState(false);
  const [turn, setTurn] = useState(anchor.turn);
  const [file, setFile] = useState(anchor.file);
  useEffect(() => {
    const controller = new AbortController();
    void reports(user, sid, controller.signal)
      .then((page) => {
        if (controller.signal.aborted) return;
        const latest = page.items[0]?.turn;
        if (requested !== undefined) {
          if (anchor.turn !== requested) {
            delete anchor.file;
            setFile(undefined);
          }
          setTurn(requested);
          anchor.turn = requested;
        } else if (latest && anchor.latest && anchor.latest !== latest) {
          delete anchor.turn;
          delete anchor.file;
          setTurn(undefined);
          setFile(undefined);
        }
        if (latest) anchor.latest = latest;
        set(page);
      })
      .catch((e: unknown) => {
        if (controller.signal.aborted) return;
        if (refused(e)) clear(e.status);
        else fail(true);
      });
    return () => controller.abort();
  }, [user, sid, anchor, requested, clear]);
  const selected =
    result?.items.find((r) => r.turn === turn) ??
    (requested && requested === turn ? undefined : result?.items[0]);
  const section =
    selected?.files.find((f) => f.path === file) ?? selected?.files[0];
  const others = Array.from(new Set(worktree)).filter(
    (path) => !selected?.files.some((file) => file.path === path),
  );
  const show = turn !== "" && !!selected;
  // Reply cards and the Changes tab may resolve the same report from
  // different URLs. Tie its position to the actual authorized report.
  const reportKey = selected && "turn/" + selected.turn + "/" + selected.seq;
  const { restore } = actions;
  useLayoutEffect(() => {
    if ((result || failed) && (!show || !section || !actions.quote)) restore();
  }, [result, failed, show, section, restore, actions.quote]);
  function navigate(next: string) {
    location.hash =
      "#session/" + sid + "/review/" + (next ? "turn/" + next : "all");
  }
  if (!result && !failed)
    return (
      <p role="status">{t("Checking turn reports…", "正在核对轮次报告…")}</p>
    );
  return (
    <>
      {failed && (
        <p role="status">
          {t("Turn reports unavailable.", "本轮报告不可用。")}
        </p>
      )}
      {requested && result && !selected && (
        <p role="status">
          {t(
            "This report is no longer available. Showing worktree changes.",
            "此轮报告已不可用，当前显示工作树变更。",
          )}
        </p>
      )}
      {result?.partial && (
        <p>
          {t(
            "Some changes are only visible in the timeline.",
            "部分变更仅在时间线显示。",
          )}
        </p>
      )}
      {selected && (
        <>
          <div className="line-tools">
            <select
              aria-label={t("Turn report", "轮次报告")}
              value={show ? selected.turn : ""}
              onChange={(e) => navigate(e.target.value)}
            >
              {result?.items.map((row, i) => (
                <option key={row.turn} value={row.turn}>
                  {i === 0 ? t("Latest report", "最新报告") : t("Turn", "轮次")}{" "}
                  · {row.turn.slice(0, 6)}
                </option>
              ))}
              <option value="">
                {t("All worktree changes", "工作树全部变更")}
              </option>
            </select>
            <button onClick={() => navigate(show ? "" : selected.turn)}>
              {show
                ? t("All changes", "全部变更")
                : t("Turn report", "轮次报告")}
            </button>
          </div>
          {show && (
            <>
              {selected.files.some((f) =>
                f.patch.includes("\nGrok edit excerpt."),
              ) ? (
                <p>
                  {t(
                    "Grok reported edit fragments. Check the full lines in the worktree.",
                    "Grok 报告了编辑片段，请在工作树中核对完整行。",
                  )}
                </p>
              ) : selected.files.some((f) =>
                  f.patch.includes("\nAGY reported path."),
                ) ? (
                <p>
                  {t(
                    "AGY reported these paths. Workspace comparisons may include other edits. Review the current files before staging.",
                    "AGY 报告了这些路径。工作区差异可能包含其他编辑，暂存前请核对当前文件。",
                  )}
                </p>
              ) : (
                stage &&
                section && (
                  <button onClick={() => stage(selected)}>
                    {t("Stage this turn", "暂存本轮")}
                  </button>
                )
              )}
              <div className="pane-title">
                {t("Agent report", "智能体报告")} · {selected.files.length}
                {others.length > 0 ? (
                  <small>
                    {t("Other worktree paths", "工作树另有")} · {others.length}
                  </small>
                ) : (
                  <small>{t("Read only", "只读")}</small>
                )}
              </div>
              <div className="review-list">
                {selected.files.map((f, i) => (
                  <button
                    key={i}
                    aria-current={section === f ? "page" : undefined}
                    onClick={() => {
                      anchor.turn = selected.turn;
                      anchor.file = f.path;
                      setFile(f.path);
                      setTurn(selected.turn);
                    }}
                  >
                    <Totals patch={f.patch} />
                    <bdi>{f.path}</bdi>
                  </button>
                ))}
              </div>
              {section ? (
                <div className="pane-diff">
                  {!actions.quote ? (
                    <pre tabIndex={0}>
                      <PatchLines patch={section.patch} />
                    </pre>
                  ) : (
                    <LineReview
                      key={selected.seq + ":" + section.path}
                      {...actions}
                      hash={reportKey ?? actions.hash}
                      {...section}
                    />
                  )}
                </div>
              ) : (
                <p>
                  {t("No text patch in this report.", "本轮报告没有文本差异。")}
                </p>
              )}
              {selected.files
                .filter((f) => f !== section)
                .slice(0, 2)
                .map((f) => (
                  <button
                    className="other-patch"
                    key={f.path}
                    onClick={() => {
                      anchor.turn = selected.turn;
                      anchor.file = f.path;
                      setFile(f.path);
                      setTurn(selected.turn);
                    }}
                  >
                    <bdi>{f.path}</bdi>
                    <Excerpt patch={f.patch} />
                  </button>
                ))}
              {others.length > 0 && (
                <p className="other-changes">
                  {t("Outside this report", "报告以外的路径")} ·{" "}
                  {others.slice(0, 3).join(", ")}
                  {others.length > 3 ? " …" : ""}
                </p>
              )}
            </>
          )}
        </>
      )}
      {!show && children}
    </>
  );
}
