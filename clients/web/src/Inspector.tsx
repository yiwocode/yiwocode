import { ThinkingChoices } from "./Models";
import { msg, type Copy } from "./i18n";
import { errorHint } from "./locale";
import { executionLog, copyText, printable } from "./Reading";
import * as reviewed from "./reviewedIndex";
import { RunDetails } from "./MenuCommands";
import type { Availability } from "./Capabilities";
import type { Anchor } from "./LineReview";
import { reviewPosition } from "./drafts";
import { useReviewTabs, reviewRoute, reviewHref } from "./reviewRoute";
import { useLayoutEffect, useEffect, useState, useRef, useMemo } from "react";
import { createPortal } from "react-dom";
import { useStudio, activityLabel } from "./Studio";
import { Tool, Option, Popup, Section, toast, useText, tick, rule } from "./UI";
import { Icon, more, down, spacer } from "./Symbols";
import {
  reviewPage,
  resolveWorkspace,
  type Query,
  type Review,
} from "./workspace";
import { agentNames, type Target } from "./native";
import { type Conversation } from "./useConversation";
import { ProfileHandoff } from "./Actions";
import { composition } from "./display";
import { Usage, Metrics } from "./DisplayPanel";
import { transcript } from "./messages";
import {
  lines,
  lineAt,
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
import { workspaces } from "./sessions";
import {
  WorktreeRows,
  canManage,
  directory,
  workspaceStatus,
} from "./Worktrees";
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
  firstLine?: number | undefined;
  offset?: number;
  match?: string | undefined;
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
function Code({
  anchor,
  path,
  patch,
  text: pageText,
  firstLine,
  offset = 0,
  match,
  selected,
  pick,
  sid,
}: CodeProps) {
  const { user, t } = useStudio();
  const container = useRef<HTMLDivElement>(null);
  const [file, load] = useState<Source>(),
    [cap, limit] = useState(400);
  const [failed, fail] = useState(false);
  useEffect(() => {
    if (!sid) return;
    const ctl = new AbortController();
    reviewSource(user, sid, path, ctl.signal)
      .then((f) => {
        if (!ctl.signal.aborted) {
          if (pageText !== undefined) {
            const bytes = new TextEncoder().encode(f.content);
            if (
              new TextDecoder().decode(
                bytes.slice(
                  offset,
                  offset + new TextEncoder().encode(pageText).length,
                ),
              ) !== pageText
            )
              throw new Failure(409);
          }
          if (
            anchor &&
            anchor.version === f.ref.version &&
            anchor.path === path
          ) {
            if (anchor.start && anchor.end)
              pick({ path, start: anchor.start, end: anchor.end, ref: f.ref });
            limit((old) => Math.max(old, anchor.limit ?? 400));
          }
          load(f);
        }
      })
      .catch(() => {
        if (!ctl.signal.aborted) fail(true);
        if (!ctl.signal.aborted && anchor?.path === path) {
          delete anchor.version;
          delete anchor.reading;
        }
      });
    return () => ctl.abort();
  }, [sid, user, path, patch, pageText, anchor, offset]);
  const source = file?.ref.path === path ? file : undefined;
  const text = patch === undefined ? (source?.content ?? pageText) : undefined;
  const target = useMemo(
    () =>
      source && offset <= source.ref.size && (offset || match)
        ? lineAt(source.content, offset)
        : match && firstLine
          ? firstLine
          : 0,
    [source, offset, match, firstLine],
  );
  useLayoutEffect(() => {
    if (target)
      container.current
        ?.querySelector(".match")
        ?.scrollIntoView({ block: "center" });
  }, [target, source, match]);
  useLayoutEffect(() => {
    const code = container.current,
      pane = code?.closest<HTMLElement>(".inside");
    if (!anchor || !source || !pane || !code || (patch && anchor.path !== path))
      return;
    const version = source.ref.version;
    const saved = anchor.reading;
    if (!patch && text !== source.content) {
      delete anchor.version;
      delete anchor.reading;
      return;
    }
    if (
      saved?.hash === location.hash &&
      saved?.path === path &&
      saved.version === version
    ) {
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
    // Selection can change before the browser dispatches its scroll event.
    // Restore only when the verified document is opened.
  }, [anchor, source, text, path, patch]);
  useLayoutEffect(() => {
    if (
      !anchor ||
      !source ||
      (!patch && source.content !== text) ||
      (patch && selected?.path !== path)
    )
      return;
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
  const skip = !patch && source ? Math.max(0, target - 20) : 0;
  const rows: Line[] = useMemo(
    () =>
      patch !== undefined
        ? patchLines(patch, source)
        : lines(text ?? "")
            .slice(skip, skip + cap + 1)
            .map((raw, i) => ({
              raw: " " + raw,
              number: skip + i + 1,
              kind: "context",
            })),
    [patch, source, text, skip, cap],
  );
  if (offset && !source && !firstLine)
    return failed || !sid ? (
      <pre className="terminal">{pageText}</pre>
    ) : (
      <i className="spin" />
    );
  let n = source ? skip + 1 : (firstLine ?? 1);
  return (
    <div className="code" ref={container}>
      {failed && !patch && (
        <p className="info">{msg(t, "pane.checkAtSource")}</p>
      )}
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
                (chosen ? " chosen" : "") +
                (pos === target ? " match" : "")
              }
              aria-label={
                msg(t, "inspector.selectLine") +
                pos +
                msg(t, "inspector.label") +
                " · " +
                row.raw.slice(1)
              }
              onClick={(e) => {
                if (
                  !source ||
                  !row.number ||
                  (!patch && text !== source.content)
                ) {
                  toast(msg(t, "inspector.openTheMatchingCurrentFileInA"));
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
              <span>
                {pos === target && match && row.raw.includes(match)
                  ? row.raw
                      .slice(1)
                      .split(match)
                      .map((part, i) => (
                        <span key={i}>
                          {i > 0 && <mark>{match}</mark>}
                          {highlight(part)}
                        </span>
                      ))
                  : highlight(row.raw.slice(1))}
              </span>
            </button>
          );
        })}
        {rows.length > cap && (
          <button onClick={() => limit(cap + 400)}>
            {msg(t, "inspector.moreLines")}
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
      position={c?.saved.review ?? local}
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
  position,
}: Props & {
  tabs: ReturnType<typeof useReviewTabs>;
  position: ReturnType<typeof reviewPosition>;
}) {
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
      (panel === "files"
        ? reviewRoute(destinations.files)
        : panel === "diff"
          ? reviewRoute(destinations.review)
          : undefined),
    link = route?.sid === sid ? route.query : undefined;
  const [query, go] = useState<Query>(
      link && link.kind !== "diff" ? link : { kind: "tree", path: "" },
    ),
    [search, find] = useState<string>();
  const current = project
    ? { project: project.id, workspace: project.workspaceId, user }
    : undefined;
  const scope = sid ? { sid } : current;
  const label = msg(t, "inspector.closePanel");
  const key = JSON.stringify([panel, revision, query, c?.state.active?.turnId]);
  const data = useLoad(async (signal) => {
    if (!current || !scope || !["diff", "files", "trees"].includes(panel ?? ""))
      return;
    if ((await resolveWorkspace(user, scope, signal)) !== current.workspace)
      throw new Failure(409);
    const [status, page] = await Promise.all([
      git.treeStatus(current, signal).catch((error: unknown) => {
        if (panel !== "files") throw error;
        return undefined;
      }),
      panel === "files"
        ? reviewPage(user, current.workspace, scope, query, signal)
        : undefined,
    ]);
    return { status: status ? { ...status, list: [] } : undefined, page };
  }, key);
  const status = data?.value?.status;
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
    anchor: c?.connected
      ? position?.anchors.current[panel === "files" ? "files" : "review"]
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
      ? msg(t, "inspector.sharingAndPermissions")
      : panel === "history"
        ? msg(t, "inspector.nativeHistory")
        : msg(t, "inspector.branchesAndWorktrees");
  const tabs = [
    ["diff", msg(t, "inspector.changes")],
    ["files", msg(t, "inspector.files")],
    ["output", msg(t, "displaypanel.output")],
    ["context", msg(t, "inspector.run")],
  ] as const;
  const tools =
    panel === "output" && c
      ? transcript(c.state.messages, c.state.activity).flatMap((row) =>
          "tool" in row ? [row.tool] : [],
        )
      : [];
  const output =
    panel !== "output"
      ? ""
      : tools.length
        ? executionLog(tools, t)
        : c?.state.messages
            .map((m) => (m.role === "user" ? "› " : "") + printable(m.text))
            .join("\n\n");
  const [plan, setPlan] = useState<git.Plan>(),
    [commit, write] = useState<string>();
  function preview(next?: git.Plan) {
    if (next && position?.pendingGit) {
      toast(msg(t, "inspector.checkReceipt"));
      return;
    }
    if (next && (restricted || c?.readOnly)) {
      toast(msg(t, "inspector.thisViewIsReadOnly"));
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

  function settled(view: git.Preview) {
    if (!current) return;
    const { plan } = view;
    if (
      position &&
      owned &&
      (plan.action === "unstage" || plan.action === "stage")
    ) {
      owned.rows = owned.rows.filter((row) => !plan.paths.includes(row.path));
    }
    if (position && plan.action === "stage") {
      const workspace = current.workspace;
      const signal = new AbortController().signal;
      const previous = position.staged;
      const unchanged = previous?.rows;
      void (async () => {
        const after = await git.treeStatus(current, signal);
        if (!reviewed.sameCheckout(view, after)) return;
        const rows: reviewed.Row[] = [];
        for (const row of after.staged) {
          if (!plan.paths.includes(row.path)) {
            if (
              previous &&
              previous.workspace === workspace &&
              reviewed.sameCheckout(previous, after) &&
              previous.rows.some((old) => reviewed.sameRow(old, row))
            )
              rows.push(row);
            continue;
          }
          const patch = view.patches.find((p) => p.path === row.path)?.patch;
          if (!patch || !reviewed.editable(after, row, [row])) continue;
          const diff = await reviewPage(
            user,
            workspace,
            scope ?? current,
            {
              kind: "diff",
              revision: after.revision,
              scope: "staged",
              path: row.path,
            },
            signal,
          );
          if (diff.kind === "diff" && diff.patch === patch) rows.push(row);
        }
        if (
          position.staged !== previous ||
          previous?.rows !== unchanged ||
          position.pendingGit
        )
          return;
        position.staged = {
          workspace,
          head: after.head,
          branch: after.branch,
          rows,
        };
        refresh();
      })().catch(() =>
        toast(msg(t, "inspector.couldNotVerifyTheActionReviewCurrent")),
      );
    }
    if (plan.action === "commit") {
      if (position) delete position.staged;
      message.current = "";
      reviewIndex(undefined);
    }
  }
  const owned = position?.staged;
  const canStage = (row: reviewed.Row) =>
    !!status &&
    !restricted &&
    !c?.readOnly &&
    !position?.pendingGit &&
    reviewed.editable(
      status,
      row,
      owned &&
        owned.workspace === current?.workspace &&
        reviewed.sameCheckout(owned, status)
        ? owned.rows
        : [],
    );
  const bulk = focusDiff
    ? focused
      ? [focused]
      : []
    : status?.files.length
      ? status.files
      : (status?.staged ?? []);
  function stage(items: git.Status["files"]) {
    if (!items.every(canStage))
      return toast(msg(t, "inspector.checkPartialOrExternallyStagedFiles"));
    if (status && items.length)
      preview({
        revision: status.revision,
        action: items[0]!.scope === "staged" ? "unstage" : "stage",
        paths: git.paths(items),
      });
  }
  const [turn, setTurn] = useState(!!(route?.turn || route?.latest));
  useLayoutEffect(() => {
    setTurn(!!(route?.turn || route?.latest));
  }, [route?.turn, route?.latest]);
  useLayoutEffect(() => {
    if (panel === "diff" && c?.connected && status && direct?.mode === "review")
      destinations.remember(true, location.hash);
  }, [panel, c?.connected, status, turn, direct?.turn, direct?.latest]);
  const inside = useRef<HTMLDivElement>(null);
  const changes = useLoad(
    async (signal) =>
      turn && sid ? await reports(user, sid, signal) : undefined,
    String(turn) + key,
  );
  const report = route?.turn
    ? changes?.value?.items.find((v) => v.turn === route.turn)
    : changes?.value?.items.at(-1);
  useEffect(() => {
    if (turn && report && route?.latest && route.sid === sid) {
      history.replaceState(
        null,
        "",
        "#session/" + sid + "/review/turn/" + report.turn,
      );
    }
  }, [sid, turn, report, route?.latest]);
  useLayoutEffect(() => {
    const node = inside.current;
    if (!node || !position || panel !== "diff" || !status || !c?.connected)
      return;
    const destination = position.patch;
    if (destination && destination.turn === report?.turn) {
      const patch = Array.from(
        node.querySelectorAll<HTMLElement>("[data-patch]"),
      ).find((p) => p.dataset.patch === destination.path);
      if (patch) {
        patch.scrollIntoView({ block: "start" });
        delete position.patch;
      }
    }
  });
  useLayoutEffect(() => {
    const node = inside.current;
    if (
      !node ||
      !position ||
      !c?.connected ||
      panel !== "diff" ||
      !status ||
      (turn && !report)
    )
      return;
    const hash = JSON.stringify([location.hash, status.revision, report?.turn]);
    const memory = position.review;
    const top = memory.hash === hash ? memory.top : 0;
    let restoring = top > 0 && !position.patch;
    const restore = () => {
      if (!restoring) return;
      node.scrollTop = top;
      if (node.scrollTop >= top - 1) restoring = false;
    };
    const remember = () => {
      if (!restoring) {
        memory.hash = hash;
        memory.top = node.scrollTop;
      }
    };
    const interrupt = () => {
      restoring = false;
      remember();
    };
    const observer = new MutationObserver(restore);
    if (restoring) observer.observe(node, { childList: true, subtree: true });
    restore();
    node.addEventListener("scroll", remember);
    node.addEventListener("wheel", interrupt);
    node.addEventListener("pointerdown", interrupt);
    node.addEventListener("keydown", interrupt);
    return () => {
      observer.disconnect();
      node.removeEventListener("scroll", remember);
      node.removeEventListener("wheel", interrupt);
      node.removeEventListener("pointerdown", interrupt);
      node.removeEventListener("keydown", interrupt);
    };
  }, [panel, position, status, c?.connected, turn, report?.turn]);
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
  const warn = (warning: string) => (
    <div className="banner">
      {warning}
      <button onClick={refresh}>{msg(t, "inspector.refresh")}</button>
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
          label={msg(t, "inspector.resizeReview")}
          onClick={() => expand(!expanded)}
        />
        <Tool icon="x" label={label} onClick={() => inspect(undefined)} />
      </header>
      <div className="inside" ref={inside}>
        {panel === "output" ? (
          <>
            <div className="row">
              <Icon name="terminal" />
              <b>{msg(t, "inspector.executionLog")}</b>
              {spacer}
              {c?.state.active && <i className="spin" />}
              {activityLabel(c?.state.active?.state, t)}
              {output && (
                <Tool
                  icon="copy"
                  label={msg(t, "reading.copyOutput")}
                  onClick={() => copyText(output, t)}
                />
              )}
            </div>
            <pre className="terminal" tabIndex={0}>
              {output || msg(t, "inspector.noRunsYet")}
            </pre>
          </>
        ) : panel === "context" ? (
          <>
            <h3>{msg(t, "inspector.runDetails")}</h3>
            <div className="card readingCard">
              {[
                project?.name,
                c?.state.native
                  ? agentNames[c.state.native.provider]
                  : c?.state.profile,
                c?.state.native?.model,
              ]
                .filter(Boolean)
                .join(" · ")}
              <p>{activityLabel(c?.state.active?.state, t)}</p>
            </div>
            {c && <RunReadings c={c} literal={!!live?.report?.literal} />}
            {live && c && <RunDetails live={live} c={c} />}
          </>
        ) : panel === "history" && project ? (
          <History project={project} />
        ) : panel === "sharing" && c ? (
          <Members c={c} />
        ) : !data ? (
          <i className="spin" />
        ) : !current || data.error ? (
          warn(gitFailure(data?.error, t))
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
                      ? msg(t, "inspector.turnChanges")
                      : msg(t, "inspector.workspace")}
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
                    {msg(t, "inspector.stageTurnChanges")}
                  </button>
                )}
                {!turn && files.length > 0 && (
                  <button
                    className="small mute"
                    disabled={!bulk.length || !bulk.every(canStage)}
                    onClick={() => stage(bulk)}
                  >
                    {bulk[0]?.scope === "staged"
                      ? msg(t, "inspector.unstage")
                      : focusDiff
                        ? msg(t, "inspector.stageFile")
                        : msg(t, "inspector.stageAll")}
                  </button>
                )}
              </div>
              {focusDiff && !turn && (
                <div className="row small">
                  <span className="grow cut">
                    {focused
                      ? focusDiff.path
                      : msg(t, "inspector.requestedChangeIsNoLongerPresent")}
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
                    {msg(t, "inspector.allChanges")}
                  </button>
                </div>
              )}
              {turn ? (
                report ? (
                  report.files.map((f) => (
                    <section className="patch" data-patch={f.path} key={f.path}>
                      <div className="row patchTop">{f.path}</div>
                      <Code {...code} path={f.path} patch={f.patch} />
                    </section>
                  ))
                ) : (
                  <div className="banner">
                    {!changes ? (
                      <i className="spin" />
                    ) : changes.error ? (
                      warn(msg(t, "inspector.couldNotLoadTurnChanges"))
                    ) : changes.value?.partial || route?.turn ? (
                      msg(
                        t,
                        "inspector.reportUnavailableOrOutsideRecentHistory",
                      )
                    ) : (
                      msg(t, "inspector.noReportedChangesForThisTurn")
                    )}
                  </div>
                )
              ) : files.length ? (
                (focusDiff ? (focused ? [focused] : []) : files).map(
                  (row, i) => (
                    <Patch
                      key={row.scope + row.path + revision + status.revision}
                      {...{ code, row, stage }}
                      locked={!canStage(row)}
                      folded={
                        i > 7 &&
                        row.path !== position?.anchors.current.review.path
                      }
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
                  {msg(t, "inspector.noPendingChanges")}
                </div>
              )}
              {files.some((row) => !canStage(row)) && (
                <p className="small">
                  {msg(
                    t,
                    "inspector.partialAndExternallyStagedChangesAreProtected",
                  )}
                </p>
              )}
              {position?.pendingGit &&
                current &&
                position.pendingGit.workspace === current.workspace && (
                  <button
                    onClick={async () => {
                      const pending = position.pendingGit!;
                      try {
                        const result = await git.lookup(
                          current,
                          pending.key,
                          pending.plan,
                          new AbortController().signal,
                        );
                        if (result.state !== "unknown") {
                          if (position.pendingGit !== pending) return;
                          delete position.pendingGit;
                          if (result.state === "completed")
                            settled(pending.preview);
                          refresh();
                        }
                        toast(
                          result.state === "completed"
                            ? msg(t, "actions.completed")
                            : result.state === "failed"
                              ? msg(t, "inspector.failed")
                              : msg(t, "inspector.outcomeUnknown"),
                        );
                      } catch {
                        toast(msg(t, "inspector.receiptUnavailableTryAgain"));
                      }
                    }}
                  >
                    {msg(t, "inspector.checkReceipt")} ·{" "}
                    {position.pendingGit.key}
                  </button>
                )}
              {files.length > 0 && (
                <p className="mute small row">
                  <Icon name="quote" />
                  {msg(t, "inspector.selectLinesToQuoteInConversation")}
                </p>
              )}
              <button className="mute small" onClick={refresh}>
                {msg(t, "inspector.refresh")}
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
            {msg(t, "inspector.quoteInConversation")}
          </button>
          <Tool
            icon="x"
            label={msg(t, "inspector.clearSelection")}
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
              {msg(t, "inspector.commit")}
              {status.staged.length ? " (" + status.staged.length + ")" : ""}
            </button>
          </div>
        )
      )}
      {commit !== undefined && status && (
        <Popup
          title={msg(t, "inspector.commitChanges")}
          close={() => write(undefined)}
        >
          <p>
            {project?.name} · {status.branch}
          </p>
          {status.staged.length ? (
            <>
              <p className="small">
                {msg(t, "inspector.includesAllStagedFiles")}
              </p>
              <ul>
                {status.staged.map((row) => (
                  <li key={row.path}>{row.path}</li>
                ))}
              </ul>
              {changed && (
                <div className="banner">
                  {msg(t, "inspector.theStagedFilesOrBranchChangedReview")}
                  <button onClick={() => reviewIndex(status)}>
                    {msg(t, "inspector.useCurrentStagedFiles")}
                  </button>
                </div>
              )}
              <textarea
                className="field"
                value={commit}
                onChange={(e) => write((message.current = e.target.value))}
                placeholder={msg(t, "inspector.commitMessage")}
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
                  {msg(t, "inspector.reviewCommit")}
                </button>
              </div>
            </>
          ) : (
            <button
              className="border"
              onClick={() => {
                write(undefined);
                stage(bulk);
              }}
            >
              {msg(t, "inspector.stageChangesFirst")}
            </button>
          )}
        </Popup>
      )}
      {plan && current && status && !restricted && !c?.readOnly && (
        <ConfirmGit
          track={(view, key) => {
            if (!position) return;
            if (key && view)
              position.pendingGit = {
                preview: view,
                key,
                workspace: current.workspace,
                plan: { action: plan.action, revision: plan.revision },
              };
            else delete position.pendingGit;
          }}
          {...{ plan, status, target: current }}
          refresh={settled}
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
  locked,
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
  locked: boolean;
  folded: boolean;
}) {
  const [hide, fold] = useState(folded),
    t = useText();
  const result = useLoad(load, String(row.digest));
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
            staged ? msg(t, "inspector.unstage") : msg(t, "inspector.stageFile")
          }
          icon={staged ? "pass" : "plus"}
          c={staged ? "green" : ""}
          disabled={locked}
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
            {msg(t, "inspector.patchUnavailableOrBinaryFile")}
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
            label={msg(t, "inspector.referenceFile")}
            onClick={() => cite(path)}
          />
        </div>
        {page.kind === "binary" ? (
          <p>
            {msg(t, "inspector.binaryFile")} · {page.size} B
          </p>
        ) : (
          <>
            <Code
              key={JSON.stringify(page.query)}
              {...code}
              path={path}
              firstLine={page.firstLine}
              offset={page.query.offset}
              match={page.query.match}
              text={page.content}
            />
            {page.previous !== undefined && page.previous > 0 && (
              <button
                onClick={() =>
                  visit({ kind: "file", path, offset: page.previous! })
                }
              >
                {msg(t, "inspector.previousPage")}
              </button>
            )}
            {page.query.offset > 0 && (
              <button onClick={() => visit({ kind: "file", path, offset: 0 })}>
                {msg(t, "inspector.readFromStart")}
              </button>
            )}
            {page.next !== null && (
              <button
                onClick={() =>
                  visit({ kind: "file", path, offset: page.next! })
                }
              >
                {msg(t, "inspector.next")}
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
          {search === undefined
            ? msg(t, "inspector.search")
            : msg(t, "inspector.close")}
        </button>
      </div>
      {search !== undefined && (
        <>
          <div className="segments">
            <button
              aria-pressed={mode === "path"}
              onClick={() => setMode("path")}
            >
              {msg(t, "inspector.fileName")}
            </button>
            <button
              aria-pressed={mode === "content"}
              onClick={() => setMode("content")}
            >
              {msg(t, "inspector.contents")}
            </button>
          </div>
          <input
            className="field"
            autoFocus
            placeholder={
              mode === "path"
                ? msg(t, "inspector.searchFileNames")
                : msg(t, "inspector.searchContents")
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
          ? msg(t, "inspector.separateWorktree")
          : msg(t, "inspector.projectDirectory")}
      </p>
      {path && <Option icon="back" label=".." onClick={parent} />}
      {page.items
        .slice()
        .sort(
          (a, b) =>
            Number("directory" in b && b.directory) -
            Number("directory" in a && a.directory),
        )
        .map((item) => (
          <Option
            key={item.path + ("offset" in item ? ":" + item.offset : "")}
            icon={"directory" in item && item.directory ? "folder" : "file"}
            label={"name" in item ? item.name : item.path}
            detail={[
              status?.staged.some((r) => r.path === item.path) &&
                msg(t, "inspector.staged"),
              status?.files.some((r) => r.path === item.path) &&
                msg(t, "inspector.modified"),
            ]
              .filter(Boolean)
              .join(" · ")}
            tail={more}
            onClick={() =>
              visit(
                "directory" in item && item.directory
                  ? { kind: "tree", path: item.path }
                  : {
                      kind: "file",
                      path: item.path,
                      offset: "offset" in item ? item.offset : 0,
                      ...(page.kind === "search" &&
                        page.query.mode === "content" && {
                          match: page.query.q,
                        }),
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
          {msg(t, "actions.more")}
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
      // Listing accessible directories does not require branch management.
      const spaces = await workspaces(user, project.id, signal);
      const current = await git.treeStatus(target, signal).catch(() => null);
      const status = current && { ...current, list: [] };
      const branches =
        status && (await git.branches(target, signal).catch(() => null));
      return { status, branches, spaces };
    },
    JSON.stringify([sid, target.workspace, attempt]),
  );
  const status = data?.value?.status;
  const root = d.catalog.projects.find((row) => row.id === project.id);
  const title = msg(t, "inspector.newIndependentWorktree");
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
        title={msg(t, "inspector.branchesAndWorktrees")}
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
          {msg(t, "inspector.startFrom")}
          {status.branch}
          {msg(t, "inspector.withoutUncommittedChanges")}
        </p>
        <label>
          {msg(t, "inspector.branchName")}
          <input
            autoFocus
            className="field"
            value={name}
            onChange={(e) => edit(e.target.value)}
          />
        </label>
        <div className="actions">
          <button onClick={close}>{msg(t, "actions.cancel")}</button>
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
            {msg(t, "inspector.reviewAndCreate")}
          </button>
        </div>
      </Popup>
    );
  return (
    <Popup
      title={msg(t, "inspector.branchesAndWorktrees")}
      anchor={anchor}
      restore={anchor}
      kind="menu"
      close={close}
    >
      <Section>
        {msg(t, "inspector.worktree")} ·{" "}
        {project.managed
          ? msg(t, "inspector.independent")
          : msg(t, "inspector.projectDirectory")}
      </Section>
      <Option
        icon="branch"
        label={title}
        detail={
          status?.branch
            ? msg(t, "inspector.createABranchFrom") +
              status.branch +
              msg(t, "inspector.label2")
            : undefined
        }
        disabled={
          restricted || !data.value?.branches || !status?.branch || !status.head
        }
        onClick={() => create(true)}
      />
      <Option
        icon="edit"
        label={msg(t, "inspector.newSessionInThisWorktree")}
        onClick={() => open(project)}
      />
      {rule}
      <Section>{msg(t, "inspector.availableWorktrees")}</Section>
      {data.value && (
        <WorktreeRows
          target={target}
          status={data.value.status}
          spaces={data.value.spaces}
          rootName={root?.name ?? project.name}
          open={(space) =>
            open({ ...project, workspaceId: space.id, managed: !!space.branch })
          }
        />
      )}
      {!data.value && root && (
        <Option
          icon="folder"
          label={root.name}
          detail={msg(t, "inspector.projectDirectory")}
          tail={tick(target.workspace === root.workspaceId)}
          onClick={() => open(root)}
        />
      )}
      {!data.value?.branches ? (
        <Option
          icon="retry"
          label={msg(t, "inspector.gitUnavailableRetry")}
          onClick={() => retry((n) => n + 1)}
        />
      ) : (
        !project.managed &&
        status && (
          <>
            {rule}
            <Section>{msg(t, "inspector.switchBranch")}</Section>
            {data.value.branches.map((b) => (
              <Option
                key={b.branch}
                icon="branch"
                label={b.branch}
                detail={
                  b.busy && status.branch !== b.branch
                    ? msg(t, "inspector.inUse")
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
        label={msg(t, "inspector.manageBranchesAndWorktrees")}
        onClick={() => {
          close();
          manage();
        }}
      />
    </Popup>
  );
}

export function gitFailure(error: unknown, t: Copy) {
  if (error instanceof Failure) {
    if (error.status === 403) return msg(t, "inspector.gitDenied");
    if ([409, 412].includes(error.status)) return msg(t, "inspector.gitStale");
    if (error.status === 404)
      return msg(t, "inspector.workspaceUnavailableCheckTheProjectAndAccess");
    if (error.status === 413) return msg(t, "inspector.gitOversize");
    if (error.code && errorHint(error.code, t))
      return errorHint(error.code, t)!;
  }
  return msg(t, "inspector.gitTemporary");
}
function ConfirmGit({
  track,
  createTree,
  plan,
  status,
  target,
  refresh,
  close,
}: {
  track?: (view?: git.Preview, key?: string) => void;
  createTree?: ((workspaceId: string) => void) | undefined;
  plan: git.Plan;
  status: git.Status;
  target: git.Target;
  refresh: (view: git.Preview) => void;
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
    stage: msg(t, "inspector.stage"),
    unstage: msg(t, "inspector.unstage"),
    commit: msg(t, "inspector.commit"),
    branchSwitch: msg(t, "inspector.switchBranch"),
    branchCreate: createTree
      ? msg(t, "inspector.createWorktreeAndStartSession")
      : msg(t, "inspector.createBranch"),
  }[plan.action];
  async function confirm() {
    if (!view || pending) return;
    fail("");
    track?.(view, key);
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
      track?.();
      if (result.state === "failed") {
        receipt(false);
        fail(msg(t, "inspector.actionFailedRefreshChanges"));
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
            msg(t, "inspector.branchCreatedVerifyWorktreesBeforeContinuing"),
          );
        }
        return;
      }
      toast(
        title +
          msg(t, "inspector.completed") +
          (result.commit ? " · " + result.commit.slice(0, 10) : ""),
      );
      close();
      refresh(view);
    } catch (error) {
      if (
        !unknown &&
        error instanceof Failure &&
        error.status >= 400 &&
        error.status < 500
      )
        track?.();
      else receipt(true);
      fail(gitFailure(error, t));
    } finally {
      wait(false);
    }
  }
  return (
    <Popup title={title} busy={pending} close={close} width={560}>
      {!loaded ? (
        <i className="spin" />
      ) : !view ? (
        <p role="alert">{gitFailure(loaded?.error, t)}</p>
      ) : (
        <>
          <p>
            {status.branch} · {status.head?.slice(0, 10)}{" "}
            {"startPoint" in plan ? " · " + plan.startPoint : ""}
            {"branch" in plan ? " → " + plan.branch : ""}
          </p>
          {plan.action === "commit" && (
            <>
              <h4>{msg(t, "inspector.completeIndex")}</h4>
              {status.staged.map((row) => (
                <div key={row.path}>
                  {row.change} · {row.path}
                </div>
              ))}
              <h4>{msg(t, "inspector.leaveUnstaged")}</h4>
              {status.files.map((row) => (
                <div key={row.path}>
                  {row.change} · {row.path}
                </div>
              ))}
            </>
          )}
          {view.commit && "message" in plan && (
            <p>
              {view.commit.name} · {view.commit.email} <br />
              {msg(t, "inspector.tree")} · {view.commit.tree}
              <br />
              {plan.message}
            </p>
          )}
          {view.patches.map((p) => (
            <details key={p.path} open>
              <summary>{p.path}</summary>
              <pre className="terminal">
                {p.patch ?? msg(t, "inspector.binaryFile")}
              </pre>
            </details>
          ))}
          <p className="info">
            {msg(t, "inspector.gitHooksAreDisabledOtherProcessesMay")}
          </p>
          {unknown && (
            <div className="banner">
              {msg(t, "inspector.outcomeUnknownCheckReceiptBeforeRetrying")}
            </div>
          )}
        </>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="actions">
        <button disabled={pending} onClick={close}>
          {msg(t, "actions.cancel")}
        </button>
        <button
          className="primary"
          disabled={!view || pending || (!!error && !unknown)}
          onClick={confirm}
        >
          {unknown ? msg(t, "inspector.checkReceipt") : title}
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
    [attempt, retry] = useState(0),
    [pending, wait] = useState(false);
  const result = useLoad(
    async (signal) => ({
      rows: await git.branches(target, signal),
      status: await git.status(target, signal),
      spaces: await workspaces(target.user, project.id, signal),
    }),
    JSON.stringify([target.workspace, status.revision, attempt]),
  );
  useEffect(() => {
    if (locked) choose(undefined);
  }, [locked]);
  const rev = status.revision;
  const selected =
    tree && tree.action !== "create"
      ? result?.value?.spaces.find((w) => w.id === tree.workspaceId)
      : undefined;
  const controller = useRef<AbortController | null>(null);
  useEffect(() => () => controller.current?.abort(), [target.workspace]);
  async function confirm() {
    if (!tree || pending || locked) return;
    const ctl = (controller.current = new AbortController());
    wait(true);
    try {
      if (tree.action !== "create") {
        const space = (
          await workspaces(target.user, project.id, ctl.signal)
        ).find((w) => w.id === tree.workspaceId);
        const current =
          space &&
          (await git.treeStatus(
            { ...target, workspace: space.id },
            ctl.signal,
          ));
        if (
          !space ||
          !selected ||
          !canManage(tree, space, current) ||
          space.overlap !== selected.overlap ||
          directory(space) !== directory(selected)
        ) {
          toast(msg(t, "trees.changed"));
          return;
        }
      }
      ctl.signal.throwIfAborted();
      const workspaceId = await git.manage(target, tree, ctl.signal);
      if (tree.action === "create")
        start({ ...project, workspaceId, managed: true });
      else refresh();
    } catch (error) {
      if (!ctl.signal.aborted)
        toast(
          error instanceof Failure && error.status === 403
            ? gitFailure(error, t)
            : msg(t, "inspector.reviewWorktreeStatusBeforeTryingAgain"),
        );
    } finally {
      if (!ctl.signal.aborted) {
        choose(undefined);
        wait(false);
        retry((n) => n + 1);
      }
    }
  }
  return (
    <>
      <Section>
        {project.name} · {status.branch}
      </Section>
      <label className="row small">
        {msg(t, "inspector.startFrom2")}
        <select
          className="field"
          aria-label={msg(t, "inspector.startFrom2")}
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
        placeholder={msg(t, "inspector.branchName")}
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
        {msg(t, "inspector.createBranch")}
      </button>
      <Section>{msg(t, "inspector.branches")}</Section>
      {result?.error !== undefined && (
        <div className="banner">
          {msg(t, "inspector.branchManagementUnavailable")}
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
              label={msg(t, "inspector.createWorktree")}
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
      <Section>{msg(t, "inspector.separateWorktrees")}</Section>
      <p className="info">{msg(t, "trees.protected")}</p>
      <button
        className="border"
        disabled={!result || pending}
        onClick={() => retry((n) => n + 1)}
      >
        {msg(t, "trees.retry")}
      </button>
      {result?.value && (
        <WorktreeRows
          target={target}
          status={result.value.status}
          spaces={result.value.spaces}
          rootName={project.name}
          open={(space) =>
            start({
              ...project,
              workspaceId: space.id,
              managed: !!space.branch,
            })
          }
          edit={choose}
          locked={locked}
        />
      )}
      {tree && (
        <Popup
          close={() => choose(undefined)}
          busy={pending}
          title={
            tree.action === "create"
              ? msg(t, "inspector.createWorktree")
              : tree.action === "remove"
                ? msg(t, "inspector.removeWorktree")
                : msg(t, "inspector.renameBranch")
          }
        >
          {selected && (
            <div className="treeReview">
              <p>
                {[
                  directory(selected),
                  workspaceStatus(selected, t),
                  msg(t, "trees.clean"),
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
              <p>{msg(t, "trees.protected")}</p>
              {tree.action === "remove" && (
                <p>
                  {msg(t, "trees.retained", {
                    folder: "retired-yiwo-" + tree.workspaceId,
                  })}
                </p>
              )}
            </div>
          )}
          <p className="treeReview">
            {tree.branch} · {tree.expectedOid}{" "}
            {"newBranch" in tree && (
              <input
                className="field"
                aria-label={msg(t, "inspector.newBranchName")}
                value={tree.newBranch}
                onChange={(e) => choose({ ...tree, newBranch: e.target.value })}
              />
            )}
          </p>
          <div className="actions">
            <button
              className="primary"
              disabled={
                locked ||
                pending ||
                (tree.action !== "create" && !selected) ||
                ("newBranch" in tree &&
                  (!tree.newBranch.trim() ||
                    tree.newBranch.toLowerCase() === tree.branch.toLowerCase()))
              }
              onClick={confirm}
            >
              {msg(t, "inspector.confirm")}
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
    available: msg(t, "inspector.available"),
    external: msg(t, "inspector.inUseElsewhereViewOnly"),
    unverified: msg(t, "inspector.occupancyUnknownViewOnly"),
    unsupported: msg(t, "inspector.unsupportedFormat"),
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
      toast(msg(t, "inspector.couldNotVerifyImportRefreshTheList"));
    } finally {
      wait(false);
      choose(undefined);
    }
  }
  return (
    <>
      <input
        className="field"
        placeholder={msg(t, "inspector.searchNativeHistory")}
        value={query}
        onChange={(e) => filter(e.target.value)}
      />
      {rows?.error !== undefined ? (
        <button className="border" onClick={() => retry(attempt + 1)}>
          {msg(t, "inspector.couldNotLoadHistoryRetry")}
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
                ? msg(t, "inspector.openSession")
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
        <p>{!rows ? "…" : msg(t, "inspector.noNativeSessionsAvailable")}</p>
      )}
      {entry && (
        <Popup
          title={msg(t, "inspector.importNativeHistory")}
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
              {msg(t, "inspector.import")}
            </button>
          </div>
        </Popup>
      )}
    </>
  );
}
function Members({ c }: { c: Conversation }) {
  const { t, user, entries } = useStudio(),
    [proposal, review] = useState<{
      action: "grant" | "revoke";
      name: string;
      revision: number;
      sid: string;
    }>(),
    [issue, fail] = useState<number>(),
    [revision, reload] = useState(0),
    [target, edit] = useState(""),
    [pending, wait] = useState(false);
  const result = useLoad(
    () => viewers(user, c.state.sid),
    c.state.sid + ":" + revision,
  );
  const list = result?.value;
  const sid = c.state.sid;
  function propose(action: "grant" | "revoke", name: string) {
    if (list && !pending)
      review({ action, name, revision: list.revision, sid });
  }
  async function update() {
    if (
      !proposal ||
      !list ||
      pending ||
      proposal.sid !== sid ||
      proposal.revision !== list.revision
    )
      return;
    const { action, name } = proposal;
    fail(undefined);
    wait(true);
    try {
      await changeSession(user, c.state, {
        action,
        target: name,
        revision: list.revision,
      });
      if (action === "grant") edit("");
    } catch (error) {
      fail(error instanceof Failure ? error.status : 0);
    } finally {
      review(undefined);
      wait(false);
      reload((n) => n + 1);
    }
  }
  return (
    <>
      {issue !== undefined && (
        <p role="alert" className="banner red">
          {msg(
            t,
            issue === 404
              ? "inspector.shareUnavailable"
              : issue === 409
                ? "inspector.shareConflict"
                : issue === 403
                  ? "inspector.shareDenied"
                  : "inspector.couldNotVerifyAccessCheckTheUpdated",
          )}
        </p>
      )}
      {list ? (
        <>
          <strong role="status">
            {list.members.length
              ? msg(t, "inspector.sharedWith", { count: list.members.length })
              : msg(t, "inspector.privateSession")}
          </strong>
          <p>
            {msg(t, "inspector.readersCanSeeThisConversationIncludingEarlier")}
          </p>
          <input
            className="field"
            placeholder={msg(t, "inspector.memberID")}
            aria-label={msg(t, "inspector.memberID")}
            aria-describedby="memberHint"
            value={target}
            disabled={pending}
            onChange={(e) => {
              fail(undefined);
              edit(e.target.value);
            }}
          />
          <p id="memberHint" className="small mute">
            {msg(t, "inspector.memberHint")}
          </p>
          <button
            className="primary"
            disabled={
              pending || !validMember(target) || list.members.includes(target)
            }
            onClick={() => propose("grant", target)}
          >
            {msg(t, "inspector.shareReadOnly")}
          </button>
          {proposal &&
            proposal.sid === sid &&
            proposal.revision === list.revision && (
              <Popup
                title={msg(
                  t,
                  proposal.action === "grant"
                    ? "inspector.confirmShare"
                    : "inspector.confirmRevoke",
                )}
                busy={pending}
                close={() => review(undefined)}
              >
                <p className="shareTarget">
                  <bdi>
                    {entries.find((e) => e.session.id === sid)?.title ?? sid}
                  </bdi>
                  <bdi>{proposal.name}</bdi>
                  {msg(
                    t,
                    list.controls.has(proposal.name)
                      ? "inspector.control"
                      : "inspector.readOnly",
                  )}
                </p>
                <p>
                  {msg(
                    t,
                    proposal.action === "grant"
                      ? "inspector.shareNotice"
                      : "inspector.revokeNotice",
                  )}
                </p>
                <div className="row">
                  <button disabled={pending} onClick={() => review(undefined)}>
                    {msg(t, "actions.cancel")}
                  </button>
                  <button
                    disabled={pending}
                    className={
                      proposal.action === "grant" ? "primary" : "red border"
                    }
                    onClick={update}
                  >
                    {msg(
                      t,
                      proposal.action === "grant"
                        ? "inspector.confirmShare"
                        : "inspector.confirmRevoke",
                    )}
                  </button>
                </div>
              </Popup>
            )}
          {list.members.map((m) => (
            <div className="shareMember" key={m}>
              <bdi>{m}</bdi>
              <span className="small mute">
                {list.controls.has(m)
                  ? msg(t, "inspector.control")
                  : msg(t, "inspector.readOnly")}
              </span>
              <button
                className="red"
                disabled={pending}
                onClick={() => propose("revoke", m)}
              >
                {msg(t, "inspector.revoke")}
              </button>
            </div>
          ))}
        </>
      ) : result ? (
        msg(t, "inspector.noAccessToMemberList")
      ) : (
        "…"
      )}
    </>
  );
}

export function RunReadings({
  c,
  literal,
}: {
  c: Conversation;
  literal: boolean;
}) {
  const t = useText();
  const coverage =
    c.display && composition(c.display.items, c.display.coverage);
  return (
    <>
      <div className="inspectBlock">
        {c.state.native && (
          <p>
            {c.state.native.host} · {c.state.native.root}
          </p>
        )}
        <details>
          <summary>{msg(t, "inspector.sessionAndSynchronization")}</summary>
          <p>
            {msg(t, "displaypanel.session")} · {c.state.sid}
          </p>
          <p>
            {msg(t, "displaypanel.binding")} · {c.state.bindingId} ·{" "}
            {c.state.profile} · #{c.state.profileRevision}
          </p>
          <p>
            {msg(t, "inspector.revision")} · {c.state.revision}
          </p>
          <p>
            {msg(t, "inspector.eventPosition")} · {c.state.through} /{" "}
            {c.state.high}
          </p>
          <button onClick={c.refresh}>{msg(t, "inspector.reconnect")}</button>
        </details>
      </div>
      <details className="inspectBlock">
        <summary>{msg(t, "actions.thinkingDisplay")}</summary>
        <ThinkingChoices />
      </details>
      <div data-readings="">
        {c.display?.items.length ? (
          <>
            {coverage && (
              <p className="info">
                {coverage === "complete"
                  ? msg(t, "inspector.completeComposition")
                  : msg(t, "inspector.partialComposition")}
              </p>
            )}
            <Metrics c={c} literal={literal} t={t} />
          </>
        ) : (
          <p className="info">{msg(t, "inspector.unknownAwaitingReadings")}</p>
        )}
      </div>
      <div className="row">
        <button className="border" onClick={c.refresh}>
          {msg(t, "inspector.refreshReadings")}
        </button>
        {!c.state.native &&
          !c.state.shared &&
          !c.state.archived &&
          c.permission === "ask" && <ProfileHandoff c={c} />}
      </div>
      {c.state.events
        .filter((e) => e.type === "turn.completed")
        .map((e) => (
          <details key={e.seq} data-seq={e.seq} className="card readingCard">
            <summary>
              {msg(t, "actions.completed")} · #{e.seq}
            </summary>
            {e.source && (
              <p className="small">
                {msg(t, "pane.messageSource")} ·{" "}
                <bdi>{printable(e.source)}</bdi>
              </p>
            )}
            {e.usage?.length ? (
              <Usage items={e.usage} t={t} />
            ) : (
              msg(t, "inspector.usageNotReported")
            )}
          </details>
        ))}
    </>
  );
}
