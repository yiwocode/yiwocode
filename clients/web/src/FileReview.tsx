import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import {
  resolveWorkspace,
  reviewPage,
  type Target,
  type Query,
  type Review,
} from "./workspace";

type Props = { user: Identity; target: Target; t: Copy; tabs?: boolean };
type Navigate = (query: Query) => void;
const root = { kind: "tree", path: "" } as const;

export function FileReview(props: Props) {
  const [open, setOpen] = useState<Query>();
  return (
    <>
      <button type="button" onClick={() => setOpen(root)}>
        {props.tabs
          ? props.t("Files", "文件")
          : props.t("Browse workspace files", "浏览工作区文件")}
      </button>
      {props.tabs && (
        <button type="button" onClick={() => setOpen({ kind: "git" })}>
          {props.t("Changes", "变更")}
        </button>
      )}
      {open && (
        <Browser {...props} initial={open} close={() => setOpen(undefined)} />
      )}
    </>
  );
}

function Browser({
  user,
  target: input,
  t,
  initial,
  close,
}: Props & { initial: Query; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [target] = useState(input);
  const [scope, setScope] = useState("");
  const [query, navigate] = useState<Query>(initial);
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
          <form
            className="review-bar"
            onSubmit={(event) => {
              event.preventDefault();
              go({ kind: "search", path: directory, q: search });
            }}
          >
            <input
              type="search"
              maxLength={256}
              required
              value={search}
              onChange={(e) => edit(e.target.value)}
              aria-label={t("Search text in folder", "在目录中搜索文本")}
            />
            <button type="submit">{t("Search", "搜索")}</button>
          </form>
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

// Keep syntax accents local to a single text page. Render every token
// as a React text node, including any HTML or terminal escape sequences.
function highlight(value: string, match?: string) {
  const output: ReactNode[] = [];
  let index = 0;
  if (match && value.startsWith(match)) {
    output.push(<mark key="match">{match}</mark>);
    index = match.length;
  }
  const keywords =
    /\b(?:async|await|break|case|class|const|def|else|enum|export|false|fn|for|from|function|if|impl|import|in|interface|let|match|mod|mut|new|null|pub|return|static|struct|true|type|use|var|while)\b/g;
  keywords.lastIndex = index;
  for (const token of value.matchAll(keywords)) {
    if (output.length >= 1024) break;
    output.push(
      value.slice(index, token.index),
      <strong key={token.index}>{token[0]}</strong>,
    );
    index = token.index + token[0].length;
  }
  output.push(value.slice(index));
  return output;
}

function Contents({ page, t, go }: { page: Review; t: Copy; go: Navigate }) {
  const [start, move] = useState(0);
  const next = (query: Query) => (
    <button onClick={() => go(query)}>{t("Next page", "下一页")}</button>
  );
  const empty = <p>{t("No items on this page", "本页没有条目")}</p>;
  const binary = t("Binary file", "二进制文件");
  switch (page.kind) {
    case "tree":
      return (
        <>
          {!page.items.length && empty}
          <div className="review-list">
            {page.items.map((item) => (
              <button
                key={item.name}
                onClick={() =>
                  go(
                    item.directory
                      ? { kind: "tree", path: item.path }
                      : { kind: "file", path: item.path, offset: 0 },
                  )
                }
              >
                {item.name}
                {item.directory ? "/" : ""}
              </button>
            ))}
          </div>
          {page.next &&
            next({ kind: "tree", path: page.path, cursor: page.next })}
        </>
      );
    case "search":
      return (
        <>
          <p>
            {t(
              "First match per text file up to 256 KiB",
              "每个不超过 256 KiB 的文本文件仅显示首个匹配",
            )}
          </p>
          {!page.items.length && empty}
          <div className="review-list">
            {page.items.map((item) => (
              <button
                key={item.path}
                onClick={() =>
                  go({
                    kind: "file",
                    path: item.path,
                    offset: item.offset,
                    match: page.query.q,
                  })
                }
              >
                {item.path}
              </button>
            ))}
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
      return (
        <>
          <p>
            {page.query.path} · {page.query.offset} / {page.size}{" "}
            {t("bytes", "字节")}
          </p>
          <pre tabIndex={0}>{highlight(page.content, page.query.match)}</pre>
          {page.query.offset > 0 && (
            <button
              onClick={() =>
                go({ kind: "file", path: page.query.path, offset: 0 })
              }
            >
              {t("From start", "从头读取")}
            </button>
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
          {!page.items.length && empty}
          <div className="review-list">
            {page.items.slice(start, start + 50).map((item) => (
              <button
                key={item.scope + ":" + item.path}
                onClick={() =>
                  go({
                    kind: "diff",
                    scope: item.scope,
                    path: item.path,
                    revision: page.revision,
                  })
                }
              >
                {item.scope === "staged"
                  ? t("Staged", "已暂存")
                  : t("Working tree", "工作区")}{" "}
                · {item.original && item.original + " → "}
                {item.path}
                <small aria-hidden="true">{item.change}</small>
              </button>
            ))}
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
            <pre tabIndex={0}>{page.patch}</pre>
          )}
        </>
      );
  }
}
