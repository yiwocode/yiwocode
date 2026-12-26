import { highlight } from "./highlight";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import {
  resolveWorkspace,
  sessionReview,
  reviewPage,
  type ReviewRequest,
  type Target,
  type Query,
  type Review,
} from "./workspace";
import type { ReviewPosition } from "./drafts";
import { reviewHref, reviewRoute, type useReviewTabs } from "./reviewRoute";
import {
  LineReview,
  TurnReports,
  type Anchor,
  type ReviewActions,
} from "./LineReview";
import "./review.css";
import { SessionGit, type Draft } from "./SessionGit";
import type { Destination, Report } from "./reviewedIndex";

type Props = { user: Identity; target: Target; t: Copy };
type Navigate = (query: Query) => void;
type FileMatch = { hash: string; text: string };
const root = { kind: "tree", path: "" } as const;

export function FileReview(props: Props) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        {props.t("Browse workspace files", "浏览工作区文件")}
      </button>
      {open && <Browser {...props} close={() => setOpen(false)} />}
    </>
  );
}

function Browser({
  user,
  target: input,
  t,
  close,
}: Props & { close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [target] = useState(input);
  const [scope, setScope] = useState("");
  const [query, navigate] = useState<Query>(root);
  const [search, edit] = useState("");
  const [page, show] = useState<Review>();
  const [error, fail] = useState<number>();
  const [lost, deny] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const directory =
    query.kind === "tree" || query.kind === "search"
      ? query.path
      : "path" in query
        ? query.path.split("/").slice(0, -1).join("/")
        : "";
  const go: Navigate = (next) => {
    show(undefined);
    fail(undefined);
    navigate({ ...next });
  };
  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    const signal = controller.signal;
    let timer: number;
    const revoke = () => {
      controller.abort();
      clearTimeout(timer);
      deny(true);
      show(undefined);
      edit("");
      setScope("");
      navigate(root);
    };
    window.addEventListener("offline", revoke);
    async function poll() {
      try {
        const space = await resolveWorkspace(user, target, signal);
        if (signal.aborted) return;
        if (scope && scope !== space) return revoke();
        if (!scope) setScope(space);
        else timer = window.setTimeout(poll, 2000);
      } catch {
        if (!signal.aborted) revoke();
      }
    }
    if (!lost) {
      if (navigator.onLine) void poll();
      else revoke();
    }
    return () => {
      controller.abort();
      clearTimeout(timer);
      window.removeEventListener("offline", revoke);
    };
  }, [user, target, scope, lost]);
  useEffect(() => {
    if (!scope || lost) return;
    const controller = new AbortController();
    const signal = controller.signal;
    void reviewPage(user, scope, target, query, signal)
      .then((result) => {
        if (!signal.aborted) show(result);
      })
      .catch((e: unknown) => {
        if (signal.aborted) return;
        if (e instanceof Failure && [400, 409, 422].includes(e.status))
          fail(e.status);
        else {
          deny(true);
          show(undefined);
          edit("");
          setScope("");
          navigate(root);
        }
      });
    return () => controller.abort();
  }, [scope, target, user, query, lost]);
  useLayoutEffect(() => {
    if (page || error || lost) heading.current?.focus();
  }, [page, error, lost]);
  return (
    <dialog
      ref={dialog}
      className="file-review"
      aria-label={t("Workspace files", "工作区文件")}
      onClose={(event) => {
        event.stopPropagation();
        close();
      }}
    >
      <div className="review-bar">
        <h3 tabIndex={-1} ref={heading}>
          {t("Workspace files", "工作区文件")}
        </h3>
        <button type="button" onClick={() => dialog.current?.close()}>
          {t("Close files", "关闭文件")}
        </button>
      </div>
      {lost ? (
        <p role="alert">
          {t(
            "Access could not be verified. Close and reopen to check again.",
            "无法确认访问权限。关闭后重新打开以核对。",
          )}
        </p>
      ) : (
        <>
          <div className="review-bar">
            <button onClick={() => go(root)}>{t("Root", "根目录")}</button>
            {directory && (
              <button
                onClick={() =>
                  go({
                    kind: "tree",
                    path:
                      query.kind === "tree"
                        ? directory.split("/").slice(0, -1).join("/")
                        : directory,
                  })
                }
              >
                {t("Back to folder", "返回目录")}
              </button>
            )}
            <button onClick={() => go({ kind: "git" })}>
              {t("Git changes", "Git 变更")}
            </button>
            {"sid" in target && (
              <button onClick={() => go({ kind: "history" })}>
                {t("Change evidence", "变更来源")}
              </button>
            )}
          </div>
          <Search
            t={t}
            go={go}
            search={search}
            edit={edit}
            directory={directory}
          />
          <code dir="auto">/{directory}</code>
          {error !== undefined ? (
            <p role="alert">
              {error === 422
                ? t("Git unavailable in this folder.", "此目录无法使用 Git。")
                : error === 409
                  ? t(
                      "State changed. Open a fresh view.",
                      "状态已变化，请重新打开。",
                    )
                  : t(
                      "Cannot read this page. Check the selection or narrow the search.",
                      "无法读取，请检查选择或缩小搜索范围。",
                    )}
            </p>
          ) : page ? (
            <Contents t={t} page={page} go={go} />
          ) : (
            <p role="status">{t("Loading…", "正在加载…")}</p>
          )}
        </>
      )}
    </dialog>
  );
}

function Search({
  t,
  go,
  search,
  edit,
  directory,
}: {
  t: Copy;
  go: Navigate;
  search: string;
  edit: (text: string) => void;
  directory: string;
}) {
  const [mode, setMode] = useState<"content" | "path" | "name">("content");
  const label =
    mode === "content"
      ? t("Search text in folder", "在目录中搜索文本")
      : mode === "path"
        ? t("Search paths", "搜索路径")
        : t("Search filenames", "搜索文件名");
  return (
    <form
      className="review-bar"
      onSubmit={(e) => {
        e.preventDefault();
        go({ kind: "search", path: directory, q: search, mode });
      }}
    >
      <select
        aria-label={t("Search by", "搜索方式")}
        value={mode}
        onChange={(e) => setMode(e.target.value as typeof mode)}
      >
        <option value="content">{t("Contents", "内容")}</option>
        <option value="path">{t("Path", "路径")}</option>
        <option value="name">{t("Filename", "文件名")}</option>
      </select>
      <input
        type="search"
        maxLength={256}
        required
        value={search}
        onChange={(e) => edit(e.target.value)}
        placeholder={label}
        aria-label={label}
      />
      <button type="submit">{t("Search", "搜索")}</button>
    </form>
  );
}

function Contents({
  page,
  t,
  go,
  sid,
  selected,
  fileMatch,
  actions,
}: {
  actions?: ReviewActions | undefined;
  page: Review;
  t: Copy;
  go: Navigate;
  sid?: string;
  selected?: Review;
  fileMatch?: RefObject<FileMatch | undefined>;
}) {
  const index =
    page.kind === "git" && selected?.kind === "diff"
      ? page.items.findIndex(
          (item) =>
            item.path === selected.path && item.scope === selected.scope,
        )
      : -1;
  const [start, move] = useState(Math.max(0, Math.floor(index / 50) * 50));
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const current = list.current?.querySelector<HTMLElement>("[aria-current]");
    if (current && list.current)
      list.current.scrollTop =
        current.offsetTop -
        (list.current.clientHeight - current.offsetHeight) / 2;
  }, [index, start]);
  const entry = (
    query: Query,
    label: ReactNode,
    key?: string,
    current = false,
  ) => {
    if (
      sid &&
      (query.kind === "file" ||
        query.kind === "diff" ||
        (query.kind === "tree" && !query.cursor))
    )
      return (
        <a
          key={key}
          rel="noopener"
          href={reviewHref(sid, query)}
          onClick={(e) => {
            if (
              fileMatch &&
              query.kind === "file" &&
              page.kind === "search" &&
              e.button === 0 &&
              !e.defaultPrevented &&
              !e.ctrlKey &&
              !e.metaKey &&
              !e.shiftKey &&
              !e.altKey
            ) {
              fileMatch.current = query.match
                ? {
                    hash: e.currentTarget.hash,
                    text: query.match,
                  }
                : undefined;
              if (actions) {
                delete actions.anchor.start;
                delete actions.anchor.end;
              }
              if (location.hash === e.currentTarget.hash) {
                e.preventDefault();
                go(query);
              }
            }
          }}
          aria-current={current ? "page" : undefined}
        >
          {key && (
            <svg
              width="16"
              height="16"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path
                d={
                  query.kind === "tree"
                    ? "M1 3h5l2 2h7v8H1z M1 7h14"
                    : "M3 1h6l4 4v10H3z M9 1v4h4 M5 8h6 M5 11h5"
                }
              />
            </svg>
          )}
          {label}
        </a>
      );
    return (
      <button key={key} onClick={() => go(query)}>
        {label}
      </button>
    );
  };
  const next = (query: Query) => entry(query, t("Next page", "下一页"));
  const empty = <p>{t("No items on this page", "本页没有条目")}</p>;
  const binary = t("Binary file", "二进制文件");
  switch (page.kind) {
    case "tree":
      return (
        <>
          {!page.items.length && empty}
          <div className="review-list">
            {page.items.map((item) =>
              entry(
                item.directory
                  ? { kind: "tree", path: item.path }
                  : { kind: "file", path: item.path, offset: 0 },
                <>
                  {item.name}
                  {item.directory ? "/" : ""}
                </>,
                item.name,
                selected?.kind === "file" && selected.query.path === item.path,
              ),
            )}
          </div>
          {page.next &&
            next({ kind: "tree", path: page.path, cursor: page.next })}
        </>
      );
    case "search":
      return (
        <>
          <p>
            {page.query.mode === "path" || page.query.mode === "name"
              ? t("Matching files", "匹配的文件")
              : t(
                  "First match per text file up to 256 KiB",
                  "每个不超过 256 KiB 的文本文件仅显示首个匹配",
                )}
          </p>
          {!page.items.length && empty}
          <div className="review-list">
            {page.items.map((item) =>
              entry(
                {
                  kind: "file",
                  path: item.path,
                  offset: item.offset,
                  ...(page.query.mode === "path" || page.query.mode === "name"
                    ? {}
                    : { match: page.query.q }),
                },
                item.path,
                item.path,
              ),
            )}
          </div>
          {page.next && next({ ...page.query, cursor: page.next })}
        </>
      );
    case "binary":
      return (
        <p>
          {page.path} · {binary} · {page.size} {t("bytes", "字节")}
        </p>
      );
    case "file":
      if (actions && page.size > 0 && page.size <= 262144)
        return (
          <LineReview
            {...actions}
            path={page.query.path}
            offset={page.query.offset}
            {...(page.query.match ? { match: page.query.match } : {})}
            fallback={<Contents t={t} go={go} page={page} />}
          />
        );
      return (
        <>
          <p>
            {page.size > 262144 &&
              t("Too large to quote · ", "文件过大，无法引用 · ")}
            {page.query.path} · {page.query.offset} / {page.size}{" "}
            {t("bytes", "字节")}
          </p>
          <pre tabIndex={0}>{highlight(page.content, page.query.match)}</pre>
          {page.query.offset > 0 &&
            entry(
              { kind: "file", path: page.query.path, offset: 0 },
              t("From start", "从头读取"),
            )}
          {page.next !== null &&
            next({ kind: "file", path: page.query.path, offset: page.next })}
        </>
      );
    case "history":
      return (
        <>
          <p>
            {t(
              "Historical evidence does not identify the current writer.",
              "历史证据不能证明当前内容的写入者。",
            )}
          </p>
          {!page.items.length && empty}
          {page.items.map((item, i) => (
            <p key={i}>
              #{item.seq} · <code>{item.path}</code> ·{" "}
              {item.source === "toolReported"
                ? t("Tool reported", "工具报告")
                : item.source === "external"
                  ? t("External", "外部")
                  : t("Unknown", "未知")}{" "}
              ·{" "}
              {item.evidence
                .map((kind) =>
                  kind === "external"
                    ? t("external change", "外部变更")
                    : kind === "toolReport"
                      ? t("tool report", "工具记录")
                      : t("workspace observation", "工作区观察"),
                )
                .join(" + ")}{" "}
              {item.binding && <code>{item.binding} </code>}
              {item.fixture && t("Fixture", "样本")}
            </p>
          ))}
          {page.next && next({ kind: "history", cursor: page.next })}
        </>
      );
    case "git":
      return (
        <>
          {!page.items.length &&
            (sid ? (
              <p>
                {t(
                  "No staged or unstaged changes.",
                  "暂无已暂存或未暂存的变更。",
                )}
              </p>
            ) : (
              empty
            ))}
          <div className="review-list" ref={list}>
            {page.items.slice(start, start + 50).map((item, i) =>
              entry(
                {
                  kind: "diff",
                  scope: item.scope,
                  path: item.path,
                  revision: page.revision,
                },
                <>
                  {item.scope === "staged"
                    ? t("Staged", "已暂存")
                    : t("Working tree", "工作区")}{" "}
                  · {item.original && item.original + " → "}
                  {item.path}
                  <small aria-hidden="true">{item.change}</small>
                </>,
                item.scope + ":" + item.path,
                i + start === index,
              ),
            )}
          </div>
          {start > 0 && (
            <button onClick={() => move(start - 50)}>
              {t("Previous page", "上一页")}
            </button>
          )}
          {start + 50 < page.items.length && (
            <button onClick={() => move(start + 50)}>
              {t("Next page", "下一页")}
            </button>
          )}
        </>
      );
    case "diff":
      if (actions && page.patch)
        return <LineReview {...actions} path={page.path} patch={page.patch} />;
      return (
        <>
          <p>
            {page.scope === "staged"
              ? t("Staged", "已暂存")
              : t("Working tree", "工作区")}{" "}
            · {page.path}
          </p>
          {page.patch === null ? (
            <p>{binary}</p>
          ) : (
            <pre tabIndex={0}>
              {sid ? <PatchLines patch={page.patch} /> : page.patch}
            </pre>
          )}
        </>
      );
  }
}

// Bound the number of nodes for large patches. Preserve the exact diff text
// even when it exceeds the highlighting budget.
const PatchLines = memo(function PatchLines({ patch }: { patch: string }) {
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

type PaneProps = {
  position: ReviewPosition;
  git: Destination | undefined;
  revision: number;
  user: Identity;
  t: Copy;
  sid: string;
  hash: string;
  connected: boolean;
  composer: RefObject<HTMLTextAreaElement | null>;
  tabs: ReturnType<typeof useReviewTabs>;
  hasReference: ReviewActions["hasReference"];
  quote?: ReviewActions["quote"] | undefined;
};

export function ReviewPane({
  position,
  git,
  user,
  t,
  sid,
  hash,
  connected,
  composer,
  tabs,
  revision,
  hasReference,
  quote,
}: PaneProps) {
  const route = reviewRoute(hash);
  const [intent, request] = useState<Report | null>();
  const [fresh, refresh] = useState(0);
  const draft = useRef<Draft>({ message: "", own: [] });
  useLayoutEffect(() => {
    draft.current = { message: "", own: [] };
    request(undefined);
  }, [tabs.owner]);
  const binding = git?.binding;
  useLayoutEffect(() => {
    request(undefined);
  }, [hash, connected, binding]);
  const pane = useRef<HTMLElement>(null);
  const wasOpen = useRef(false);
  // Carry a search hit across the pane remount without sharing it in a link.
  const fileMatch = useRef<FileMatch | undefined>(undefined);
  useLayoutEffect(() => {
    fileMatch.current = undefined;
  }, [connected, tabs.owner]);
  const chat = "#session/" + sid;
  useLayoutEffect(() => {
    if (fileMatch.current?.hash !== hash) fileMatch.current = undefined;
    if (pane.current) pane.current.focus({ preventScroll: true });
    else if (wasOpen.current && hash === chat)
      composer.current?.focus({ preventScroll: true });
    wasOpen.current = !!pane.current;
  }, [hash, chat, composer]);
  if (route?.sid !== sid) return null;
  const files = route.mode === "files";
  const title = files ? t("Files", "文件") : t("Changes", "变更");
  const back = t("Back to chat", "返回会话");
  return (
    <section
      ref={pane}
      tabIndex={-1}
      className="review-pane"
      aria-label={title}
      onKeyDown={(e) => {
        if (
          e.key === "Escape" &&
          !e.nativeEvent.isComposing &&
          !(e.target instanceof HTMLInputElement && e.target.value)
        ) {
          e.preventDefault();
          location.hash = chat;
        }
      }}
    >
      <div className="pane-tabs">
        <strong>{title}</strong>
        <a rel="noopener" href={files ? tabs.review : tabs.files}>
          {files ? t("Changes", "变更") : t("Files", "文件")}
        </a>
        <a className="pane-back" href={chat} aria-label={back} title={back}>
          <span aria-hidden="true">×</span>
          <span>‹ {back}</span>
        </a>
      </div>
      {connected ? (
        <PaneContent
          stage={git && !files ? request : undefined}
          key={tabs.owner + hash + (files ? "" : ":" + revision) + ":" + fresh}
          user={user}
          t={t}
          sid={sid}
          hash={hash}
          initial={route.query ?? (files ? root : { kind: "git" })}
          remember={tabs.remember}
          fileMatch={fileMatch}
          position={position[route.mode]}
          hasReference={hasReference}
          quote={quote}
          anchors={position.anchors}
        />
      ) : (
        <p role="status">
          {t(
            "Waiting for a connection to verify access.",
            "等待联网后核对访问权限。",
          )}
        </p>
      )}
      {connected && !files && git && intent !== undefined && (
        <SessionGit
          target={git}
          report={intent}
          draft={draft.current}
          t={t}
          close={() => {
            request(undefined);
            refresh((n) => n + 1);
          }}
        />
      )}
    </section>
  );
}

function scrollRegions(pane: HTMLElement) {
  return {
    list: pane.querySelector(".review-list:has([aria-current])"),
    neighbors: pane.querySelector(".file-neighbors"),
    file: pane.querySelector(".pane-file"),
  };
}

function PaneContent({
  stage,
  user,
  t,
  sid,
  hash,
  initial,
  remember,
  fileMatch,
  position,
  hasReference,
  quote,
  anchors,
}: Pick<PaneProps, "user" | "t" | "sid" | "hash" | "quote" | "hasReference"> & {
  stage: ((report: Report | null) => void) | undefined;
  anchors: RefObject<{ files: Anchor; review: Anchor }>;
  initial: ReviewRequest;
  remember: (allowed: boolean) => void;
  fileMatch: RefObject<FileMatch | undefined>;
  position: ReviewPosition["files"];
}) {
  const [query, setQuery] = useState(initial);
  const [result, show] = useState<Awaited<ReturnType<typeof sessionReview>>>();
  const [folder, showFolder] = useState<Review>();
  const [error, fail] = useState<number>();
  const [search, edit] = useState("");
  const scroll = useRef<HTMLDivElement>(null);
  const clear = useCallback(
    (status: number) => {
      show(undefined);
      showFolder(undefined);
      fileMatch.current = undefined;
      remember(false);
      edit("");
      fail(status);
    },
    [fileMatch, remember],
  );
  const go = (next: ReviewRequest) => {
    show(undefined);
    fail(undefined);
    setQuery({ ...next });
  };
  useEffect(() => {
    const controller = new AbortController();
    const signal = controller.signal;
    const request =
      query.kind === "file" && fileMatch.current?.hash === hash
        ? { ...query, match: fileMatch.current.text }
        : query;
    showFolder(undefined);
    void sessionReview(user, sid, request, signal)
      .then(async (result) => {
        if (
          request.kind === "file" &&
          result.page.kind === "file" &&
          result.page.size <= 262144
        ) {
          const path = request.path.split("/").slice(0, -1).join("/");
          try {
            const listing = await sessionReview(
              user,
              sid,
              { kind: "tree", path },
              signal,
            );
            if (!signal.aborted) showFolder(listing.page);
          } catch (error) {
            if (
              error instanceof Failure &&
              [401, 403, 404].includes(error.status)
            )
              throw error;
          }
        }
        if (signal.aborted) return;
        show(result);
        remember(true);
      })
      .catch((error: unknown) => {
        if (signal.aborted) return;
        const status = error instanceof Failure ? error.status : 0;
        if (![400, 409, 422].includes(status)) {
          clear(status);
          return;
        }
        fail(status);
      });
    return () => controller.abort();
  }, [user, sid, query, remember, clear, hash, fileMatch]);
  // Capture the visible layout on departure, before any of its independent
  // scroll regions disappear. A loading placeholder cannot replace a snapshot.
  const ready = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    const pane = scroll.current;
    return () => {
      if (!pane || !ready.current) return;
      position.hash = ready.current;
      position.top = pane.scrollTop;
      const regions = scrollRegions(pane);
      for (const key of ["list", "neighbors", "file"] as const)
        position[key] = regions[key]?.scrollTop ?? 0;
    };
  }, [position]);
  // Reports and versioned rows resolve after the outer request. Wait for
  // the final content before the browser can clamp a saved offset.
  const restore = useCallback(
    (same = true, key = hash) => {
      const pane = scroll.current;
      if (!pane) return;
      ready.current = key;
      pane.scrollTop = same && position.hash === key ? position.top : 0;
      if (!same || position.hash !== key) return;
      const regions = scrollRegions(pane);
      for (const key of ["list", "neighbors", "file"] as const) {
        const el = regions[key];
        const saved = position[key];
        if (el && saved !== undefined) el.scrollTop = saved;
      }
    },
    [hash, position],
  );
  const canQuote = !!quote;
  useLayoutEffect(() => {
    if (!result) return;
    const page = result.page;
    if (
      canQuote &&
      (query.kind === "git" ||
        (page.kind === "file" && page.size > 0 && page.size <= 262144) ||
        (page.kind === "diff" && page.patch))
    )
      return;
    restore();
  }, [result, canQuote, query, restore]);
  const files = initial.kind === "tree" || initial.kind === "file";
  const parent =
    "path" in query ? query.path.split("/").slice(0, -1).join("/") : "";
  const directory =
    query.kind === "tree" || query.kind === "search" ? query.path : parent;
  const inFolder =
    query.kind === "search" || (query.kind === "tree" && query.cursor);
  const denied = error !== undefined && ![400, 409, 422].includes(error);
  const actions = quote
    ? {
        user,
        t,
        sid,
        hasReference,
        quote,
        clear,
        hash,
        restore,
        anchor: anchors.current[files ? "files" : "review"],
      }
    : undefined;
  const wrap = (body: ReactNode) =>
    actions && query.kind === "git" ? (
      <TurnReports
        stage={stage}
        requested={reviewRoute(hash)?.turn}
        actions={actions}
        worktree={(
          result?.status?.items ??
          (result?.page.kind === "git" ? result.page.items : [])
        ).map((item) => item.path)}
      >
        {body}
      </TurnReports>
    ) : (
      body
    );
  return (
    <>
      <div className="pane-scroll" ref={scroll}>
        {error !== undefined ? (
          <p role="alert">
            {error === 409
              ? t(
                  "The worktree changed. Refresh or select a different file.",
                  "变更已更新，请刷新或重新选取文件。",
                )
              : error === 422
                ? t("Git unavailable in this folder.", "此目录无法使用 Git。")
                : error === 400
                  ? t(
                      "Cannot read this page. Check the selection or narrow the search.",
                      "无法读取，请检查选择或缩小搜索范围。",
                    )
                  : t(
                      "Access could not be verified. Refresh to check again.",
                      "无法核对访问权限，请刷新后重试。",
                    )}
          </p>
        ) : !result ? (
          <p role="status">{t("Loading…", "正在加载…")}</p>
        ) : (
          wrap(
            <>
              {files ? (
                <>
                  <div className="pane-title">
                    <strong>{t("Project files", "项目文件")}</strong>
                    <small>{t("Read only", "只读")}</small>
                  </div>
                  {query.kind === "file" && folder && (
                    <div className="file-neighbors">
                      <Search
                        t={t}
                        go={go}
                        search={search}
                        edit={edit}
                        directory={directory}
                      />
                      <p>
                        <bdi>/{directory}</bdi>
                      </p>
                      <Contents
                        page={folder}
                        go={go}
                        t={t}
                        sid={sid}
                        selected={result.page}
                      />
                    </div>
                  )}
                  {query.kind !== "file" && (
                    <Search
                      t={t}
                      go={go}
                      search={search}
                      edit={edit}
                      directory={directory}
                    />
                  )}
                  {directory && query.kind !== "file" && (
                    <p>
                      <bdi>{directory}/</bdi>
                    </p>
                  )}
                </>
              ) : (
                query.kind !== "history" && (
                  <div className="pane-title">
                    {t("All worktree changes", "工作树全部变更")} ·{" "}
                    {result.status?.items.length ??
                      (result.page.kind === "git"
                        ? result.page.items.length
                        : 0)}
                    <small>{t("Read only", "只读")}</small>
                  </div>
                )
              )}
              {result.unavailable && (
                <p role="alert">
                  {t(
                    "Cannot display this patch. Choose another file or refresh.",
                    "此差异无法显示，请选择其他文件或刷新。",
                  )}
                </p>
              )}
              {result.status && (
                <Contents
                  t={t}
                  sid={sid}
                  page={result.status}
                  selected={result.page}
                  go={go}
                />
              )}
              <div className={"pane-" + result.page.kind}>
                <Contents
                  t={t}
                  sid={sid}
                  page={result.page}
                  go={go}
                  actions={actions}
                  fileMatch={fileMatch}
                />
                {result.page.kind === "file" && (
                  <a className="preview-back" href={"#session/" + sid}>
                    {t("Return to conversation", "返回对话")}
                  </a>
                )}
              </div>
            </>,
          )
        )}
      </div>
      <footer>
        {stage && result && !denied && (
          <button className="primary" onClick={() => stage(null)}>
            {t("Review commit", "核对提交")}
          </button>
        )}
        {files ? (
          inFolder ? (
            <button onClick={() => go(initial)}>
              {t("Back to folder", "返回目录")}
            </button>
          ) : (
            <>
              {!denied && parent && (
                <a
                  rel="noopener"
                  href={reviewHref(sid, { kind: "tree", path: parent })}
                >
                  {t("Back to folder", "返回目录")}
                </a>
              )}
              {"path" in query && query.path && (
                <a rel="noopener" href={reviewHref(sid, root)}>
                  {t("Root", "根目录")}
                </a>
              )}
            </>
          )
        ) : (
          <>
            {query.kind === "history" ? (
              <button onClick={() => go(initial)}>
                {t("Changes", "变更")}
              </button>
            ) : (
              !denied && (
                <button onClick={() => go({ kind: "history" })}>
                  {t("Change evidence", "变更来源")}
                </button>
              )
            )}
            {initial.kind === "diff" && (
              <a rel="noopener" href={"#session/" + sid + "/review"}>
                {t("All changes", "全部变更")}
              </a>
            )}
          </>
        )}
        <button onClick={() => go(denied ? initial : query)}>
          {t("Refresh", "刷新")}
        </button>
      </footer>
    </>
  );
}
