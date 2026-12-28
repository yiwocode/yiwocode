import { useContext } from "react";
import { Icon, Pane, UnreadCount } from "./Workbench";
import { EnterHelp, openManagement } from "./Preferences";
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import type { Copy } from "./Access";
import type { Drafts } from "./drafts";
import type { Identity } from "./api";
import {
  matches,
  navigation,
  phase,
  readBranches,
  visit,
  type Entry,
  type Filter,
} from "./navigation";
import type { Timeline } from "./replay";
import type { Library } from "./sessions";
import "./navigation.css";

export { sessionTitle } from "./navigation";

type Props = {
  user: Identity;
  t: Copy;
  drafts: Drafts;
  catalog: Library | undefined;
  state: Timeline;
  add: () => void;
  branchActions?:
    { name: "fork" | "clear" | "clone"; open: () => void }[] | undefined;
  compact: (() => void) | undefined;
  tree?: (() => void) | undefined;
  piIdle?: "ready" | "model" | "effort" | undefined;
  hostActions?:
    | {
        kind:
          | "template"
          | "skill"
          | "rename"
          | "export"
          | "bash"
          | "bug-summary"
          | "extension";
        open: () => void;
      }[]
    | undefined;
  subagent?: (() => void) | undefined;
  collapsed: boolean;
  menu: boolean;
  closeMenu: () => void;
  composer: RefObject<HTMLTextAreaElement | null>;
  seen: Map<string, number>;
  readThrough: number;
  branch: (value: string | undefined) => void;
};

type Page = "sessions" | "actions" | "help";

export function Modal({
  children,
  cancel,
  label,
  drawer = false,
}: {
  children: ReactNode;
  cancel: () => void;
  label: string;
  drawer?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    const layout = dialog.parentElement!;
    const align = () => {
      if (!drawer) return;
      dialog.style.top = Math.max(0, layout.getBoundingClientRect().top) + "px";
      // The header is inert while the modal is up. Put its real close
      // control at the same screen position as the opener.
      const toggle = document.querySelector("#session-menu button");
      const close = dialog.querySelector<HTMLButtonElement>(".drawer-close");
      if (toggle && close) {
        const { top, left, width, height } = toggle.getBoundingClientRect();
        Object.assign(close.style, {
          top: top + "px",
          left: left + "px",
          width: width + "px",
          height: height + "px",
        });
      }
    };
    align();
    const observer = new ResizeObserver(align);
    observer.observe(layout);
    dialog.showModal();
    return () => {
      observer.disconnect();
      dialog.close();
    };
  }, []);
  return (
    <dialog
      ref={ref}
      aria-label={label}
      className={drawer ? "session-drawer" : "session-palette"}
      onCancel={(event) => {
        event.preventDefault();
        cancel();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) cancel();
      }}
    >
      {children}
    </dialog>
  );
}

function Badge({ entry, t }: { entry: Entry; t: Copy }) {
  const { activity } = entry.session;
  const status =
    activity === "waiting_approval"
      ? t("Approval", "待审批")
      : activity === "waiting_input"
        ? t("Input needed", "待回答")
        : activity === "unknown"
          ? t("Check result", "核对结果")
          : activity === "cancelling"
            ? t("Stopping", "中止中")
            : phase(activity) === "running"
              ? t("Running", "运行中")
              : "";
  if (!status && !entry.unread) return null;
  return (
    <small>
      {entry.unread && status && (
        <span aria-label={t("Unread", "未读")} role="img">
          ●{" "}
        </span>
      )}
      {status || t("Unread", "未读")}
    </small>
  );
}

function activate(id: string, panel?: Element | null) {
  // Close the drawer or picker first so a new modal records a live
  // return target and does not capture focus inside the outgoing dialog.
  requestAnimationFrame(() => {
    if (["server-settings", "site-admin", "site-inbox"].includes(id))
      openManagement(id);
    else if (panel)
      panel.querySelector<HTMLElement>('[data-action="' + id + '"]')?.click();
    else document.getElementById(id)?.click();
  });
}

function newSession(current: Entry | undefined, catalog: Library | undefined) {
  if (current?.project)
    return (
      "#project/" +
      current.project.id +
      (current.session.projectId ? "/new/" + current.session.workspaceId : "")
    );
  return catalog?.projects[0] ? "#project/" + catalog.projects[0].id : "#";
}
export function Sidebar({
  user,
  catalog,
  entries,
  current,
  t,
  add,
  switcher,
  dismiss,
  collapsed,
}: {
  user: Identity;
  catalog: Library | undefined;
  entries: Entry[];
  current: Entry | undefined;
  t: Copy;
  add: () => void;
  switcher: () => void;
  dismiss?: () => void;
  collapsed: boolean;
}) {
  const pane = useContext(Pane);
  const unread = useContext(UnreadCount);
  const [folded, fold] = useState(new Set<string>());
  const groups = useMemo(() => {
    const byProject = new Map(
      (catalog?.projects ?? []).map((p) => [
        p.id,
        { id: p.id, name: p.name, entries: [] as Entry[] },
      ]),
    );
    for (const entry of entries) {
      const id = entry.project?.id ?? "";
      if (!byProject.has(id))
        byProject.set(id, {
          id,
          name: t("Other sessions", "其他会话"),
          entries: [],
        });
      byProject.get(id)!.entries.push(entry);
    }
    return Array.from(byProject.values());
  }, [catalog, entries, t]);
  const list = useRef<HTMLDivElement>(null);
  const sid = current?.session.id;
  const previous = useRef<string>(undefined);
  useLayoutEffect(() => {
    const host = list.current;
    if (!sid || previous.current === sid || !host || collapsed) return;
    const reveal = () => {
      previous.current = sid;
      host
        .querySelector("[aria-current]")
        ?.scrollIntoView({ block: "nearest" });
    };
    if (host.clientHeight) return reveal();
    // The desktop list can mount behind the narrow layout. Reveal once
    // when it first becomes visible, before the reader scrolls elsewhere.
    const observer = new ResizeObserver(() => {
      if (!host.clientHeight) return;
      observer.disconnect();
      reveal();
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, [sid, collapsed]);
  function open(action: () => void) {
    dismiss?.();
    action();
  }
  return (
    <aside
      className="session-nav"
      hidden={collapsed}
      aria-label={t("Project sessions", "项目会话")}
    >
      {dismiss && (
        <button
          className="drawer-close"
          aria-label={t("Close menu", "收起")}
          onClick={dismiss}
        >
          <span aria-label={t("Close menu", "收起")}>{t("Close", "收起")}</span>
        </button>
      )}
      <div className="rail-brand">
        <svg width="26" viewBox="0 0 28 28" aria-hidden="true">
          <path
            fill="#ff8644"
            stroke="#212225"
            strokeWidth="2"
            d="M4 2h20v3h2v18h-3v3H5v-3H2V5h2z"
          />
          <path
            stroke="#212225"
            fill="none"
            strokeWidth="2.8"
            d="m7 8 6 6-6 6m7-1h7"
          />
        </svg>
        YiwoCode
      </div>
      <div className="rail-actions">
        <a
          className="new-chat"
          href={newSession(current, catalog)}
          onClick={(e) => {
            dismiss?.();
            if (!catalog?.projects.length) {
              e.preventDefault();
              add();
            }
          }}
        >
          <Icon name="new" />
          {t("New session", "新建会话")}
          <kbd>Alt N</kbd>
        </a>
        <button className="catalog-search" onClick={() => open(switcher)}>
          <Icon name="search" />
          {t("Search", "搜索")}
          <kbd>Ctrl K</kbd>
        </button>
        <button onClick={() => open(() => activate("site-inbox"))}>
          <Icon name="inbox" />
          {t("Inbox", "收件箱")}
          {unread && (
            <span className="badge" aria-hidden="true">
              {unread}
            </span>
          )}
        </button>
      </div>
      <div className="rail-projects">
        <button onClick={() => open(() => activate("site-projects"))}>
          {t("Projects", "项目")} ﹀
        </button>
        <button onClick={() => open(add)}>
          ＋ {t("Add project", "添加项目")}
        </button>
      </div>
      <div className="session-list" ref={list}>
        {groups.map((group) => (
          <div className="rail-group" key={group.id}>
            <div className="session-heading">
              <button
                aria-expanded={!folded.has(group.id)}
                onClick={() => {
                  const next = new Set(folded);
                  if (!next.delete(group.id)) next.add(group.id);
                  fold(next);
                }}
              >
                {folded.has(group.id) ? "›" : "⌄"}
                <Icon name="folder" />
                <bdi>{group.name}</bdi>
              </button>
              {group.id && (
                <button
                  className="new-in-project"
                  aria-label={t("New session in ", "新建会话 · ") + group.name}
                  onClick={() =>
                    open(() => {
                      location.hash = "#project/" + group.id;
                    })
                  }
                >
                  ＋
                </button>
              )}
            </div>
            {!folded.has(group.id) &&
              group.entries.map((entry) => (
                <a
                  key={entry.session.id}
                  rel="noopener"
                  href={"#session/" + entry.session.id}
                  aria-current={entry.session.id === sid ? "page" : undefined}
                  onClick={(e) => {
                    if (e.shiftKey && sid && !dismiss) {
                      e.preventDefault();
                      pane.open(entry.session.id);
                    } else dismiss?.();
                  }}
                >
                  <bdi>{entry.title}</bdi>
                  <Badge entry={entry} t={t} />
                </a>
              ))}
          </div>
        ))}
      </div>
      <footer>
        <button onClick={() => open(() => activate("workbench-settings"))}>
          <Icon name="settings" />
          {t("Settings", "设置")}
        </button>
        <button
          className="rail-account"
          onClick={() => open(() => activate("account-trigger"))}
        >
          <i>{Array.from(user.username)[0]}</i>
          <span>
            <bdi>{user.username}</bdi>
            <small>{location.host}</small>
          </span>
          ⌄
        </button>
      </footer>
    </aside>
  );
}

function useBranches(user: Identity, scope: string, searching: boolean) {
  const [data, set] = useState<{
    scope: string;
    names: Map<string, string>;
    partial: boolean;
  }>();
  useEffect(() => {
    set(undefined);
    if (!scope) return;
    const controller = new AbortController();
    void readBranches(user, scope.split(","), controller.signal)
      .then((result) => {
        if (!controller.signal.aborted) set({ scope, ...result });
      })
      .catch(() => {
        if (!controller.signal.aborted)
          set({ scope, names: new Map(), partial: true });
      });
    return () => controller.abort();
  }, [scope, user, searching]);
  return data?.scope === scope ? data : undefined;
}

type Result = {
  native?: boolean;
  id: string;
  label: ReactNode;
  href?: string;
  sid?: string;
  action?: () => void;
};

function Palette({
  composer,
  page,
  show,
  cancel,
  entries,
  current,
  branches,
  drafts,
  t,
  state,
  add,
  compact,
  tree,
  piIdle,
  branchActions,
  hostActions,
  subagent,
}: Pick<
  Props,
  | "composer"
  | "t"
  | "state"
  | "add"
  | "compact"
  | "tree"
  | "piIdle"
  | "branchActions"
  | "hostActions"
  | "subagent"
> & {
  branches: ReturnType<typeof useBranches>;
  drafts: Drafts;
  page: Page;
  show: (page: Page | null) => void;
  cancel: () => void;
  entries: Entry[];
  current: Entry | undefined;
}) {
  const [term, search] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [selection, select] = useState<string>();
  const input = useRef<HTMLInputElement>(null);
  const pane = useContext(Pane);
  const sessions = page === "sessions";
  const help = page === "help";
  const names = branches?.names ?? new Map<string, string>();
  const base = "#session/" + state.sid;
  const switchTitle = t("Switch sessions", "快速切换会话");
  const shortcuts = t("Keyboard shortcuts and help", "键盘快捷键与帮助");
  const title = sessions
    ? switchTitle
    : help
      ? t("Keyboard shortcuts", "键盘快捷键")
      : t("Find actions", "查找操作");
  const nativeCommand =
    state.native?.provider === "rpi"
      ? t("RPi command", "RPi 命令")
      : state.native?.provider === "pi"
        ? t("Pi command", "Pi 命令")
        : state.native?.provider === "claude"
          ? t("Claude Code command", "Claude Code 命令")
          : t("Codex command", "Codex 命令");
  const actions: (Result & { label: string })[] = [
    ...(state.shared
      ? []
      : [
          {
            id: "review",
            label: t("Review changes", "查看变更"),
            href: base + "/review",
          },
          {
            id: "files",
            label: t("Browse project files", "浏览项目文件"),
            href: base + "/files",
          },
        ]),
    ...(state.native && !state.shared && !state.archived
      ? [
          {
            id: "status",
            label: piIdle
              ? t(
                  "/status · Session capabilities and host settings",
                  "/status · 会话能力和主机设置",
                )
              : t("/status · Session capabilities", "/status · 会话能力"),
            action: () =>
              activate(
                "session-capabilities",
                composer.current?.closest("article"),
              ),
          },
        ]
      : []),
    ...(tree
      ? [
          {
            id: "tree",
            native: true,
            label: t(
              "/tree · Session tree and statistics",
              "/tree · 会话树与统计",
            ),
            action: tree,
          },
        ]
      : []),
    ...(piIdle === "effort" || piIdle === "model"
      ? [
          {
            id: "effort",
            native: true,
            label:
              piIdle === "model"
                ? t(
                    "/model · Model and thinking this turn",
                    "/model · 本轮模型与思考级别",
                  )
                : t(
                    "/effort · Thinking level this turn",
                    "/effort · 本轮思考级别",
                  ),
            action: () =>
              activate("turn-effort", composer.current?.closest("article")),
          },
        ]
      : []),
    ...(branchActions ?? []).map(({ name, open }) => ({
      id: name,
      native: true,
      label:
        name === "clone"
          ? t("/clone · Copy private history", "/clone · 复制私有历史")
          : name === "fork"
            ? t("/fork · Preview private branch", "/fork · 预览私有分支")
            : t("/clear · Preview a fresh branch", "/clear · 预览全新分支"),
      action: open,
    })),
    ...(hostActions ?? []).map(({ kind, open }) => ({
      id: kind,
      native: true,
      label:
        kind === "extension"
          ? t(
              "/extension · List or run Pi host commands",
              "/extension · 列出或运行 Pi 主机扩展命令",
            )
          : kind === "bug-summary"
            ? t(
                "/bug-summary · Draft a private bug report summary",
                "/bug-summary · 起草私有故障摘要",
              )
            : kind === "bash"
              ? t(
                  "/bash · Review workspace shell command",
                  "/bash · 核对工作区命令",
                )
              : kind === "export"
                ? t(
                    "/export · Save branch text · HTML or JSONL",
                    "/export · 保存分支文本 · HTML 或 JSONL",
                  )
                : kind === "rename"
                  ? t("/rename · Name native history", "/rename · 命名原生历史")
                  : kind === "skill"
                    ? t("/skill · Host skill", "/skill · 主机技能")
                    : t(
                        "/template · Host prompt template",
                        "/template · 主机提示模板",
                      ),
      action: open,
    })),
    ...(subagent
      ? [
          {
            id: "subagent",
            native: true,
            label:
              state.native?.provider === "codex"
                ? t(
                    "/subagent · Delegate this draft to Codex",
                    "/subagent · 委派这份草稿给 Codex",
                  )
                : t(
                    "/subagent · Delegate this draft to Pi",
                    "/subagent · 委派这份草稿给 Pi",
                  ),
            action: subagent,
          },
        ]
      : []),
    ...(!state.archived && state.native?.provider === "codex"
      ? [
          {
            id: "context",
            label: t("@ Choose context and attachments", "@ 选择上下文与附件"),
            action: () =>
              activate("open-context", composer.current?.closest("article")),
          },
        ]
      : []),
    ...(!state.archived &&
    (state.native?.provider === "codex" ||
      ((state.native?.provider === "claude" ||
        state.native?.provider === "pi" ||
        state.native?.provider === "rpi") &&
        compact))
      ? [
          {
            id: "compact",
            native: true,
            label: t(
              "/compact · Compact conversation",
              "/compact · 压缩上下文",
            ),
            action: () => compact?.(),
          },
        ]
      : []),
    { id: "switch", label: switchTitle, action: () => show("sessions") },
    ...(state.native && current?.project && !state.shared && !state.archived
      ? [
          {
            id: "profiles",
            label: t("Agent and model profiles", "Agent 与模型配置"),
            action: () =>
              activate(
                "session-profiles",
                composer.current?.closest("article"),
              ),
          },
        ]
      : []),
    ...(current?.project && !state.shared
      ? [
          {
            id: "worktrees",
            label: t("Switch worktrees", "切换工作树"),
            href:
              "#project/" +
              current.project.id +
              "/worktrees/" +
              current.session.workspaceId,
          },
        ]
      : []),
    {
      id: "projects",
      label: t("All projects", "全部项目"),
      action: () => activate("site-projects"),
    },
    ...(state.native?.provider === "pi" && !state.archived && !state.shared
      ? [
          {
            id: "read-permissions",
            label: t("Session permissions", "会话权限"),
            action: () =>
              activate(
                "read-permissions",
                composer.current?.closest("article"),
              ),
          },
        ]
      : []),
    { id: "add", label: t("Add project", "添加项目"), action: add },
    {
      id: "inbox",
      label: t("Notifications", "通知与待办"),
      action: () => activate("site-inbox"),
    },
    {
      id: "settings",
      label: t("Settings", "设置"),
      action: () => activate("workbench-settings"),
    },
    {
      id: "policy",
      label: t("Server policy", "服务端策略"),
      action: () => activate("server-settings"),
    },
    {
      id: "devices",
      label: t("Devices, members and audit", "设备、成员与审计"),
      action: () => activate("site-admin"),
    },
    { id: "help", label: shortcuts, action: () => show("help") },
  ];
  const rooms: Result[] = help
    ? []
    : entries
        .filter((entry) => matches(entry, term, filter, names))
        .map((entry) => {
          const { session, projectName } = entry;
          const branch = entry.project && names.get(session.workspaceId);
          return {
            id: session.id,
            sid: session.id,
            href: "#session/" + session.id,
            label: (
              <>
                <bdi>{entry.title}</bdi>
                <span>
                  <bdi>{projectName}</bdi>
                  {branch && (
                    <>
                      {" "}
                      / <bdi>{branch}</bdi>
                    </>
                  )}
                  {session.shared && t(" · View only", " · 只读")}
                  {!session.shared && drafts.hasDraft(session.id) && (
                    <em>{t("Draft", "草稿")}</em>
                  )}
                </span>
                <Badge entry={entry} t={t} />
              </>
            ),
          };
        });
  const commands = sessions
    ? []
    : actions.filter(
        (item) =>
          !(help && item.id === "help") &&
          (item.label.toLowerCase().includes(term.trim().toLowerCase()) ||
            (piIdle &&
              item.id === "status" &&
              "rpi settings pi settings host settings host defaults host tools mcp extension tools retry auto compaction steer follow-up cache 主机设置 主机工具 扩展工具 默认 重试 自动压缩 引导 后续输入 缓存".includes(
                term.trim().toLowerCase(),
              )) ||
            (item.id === "export" &&
              "save download 下载 保存".includes(term.trim().toLowerCase())) ||
            (item.id === "tree" &&
              "stats".includes(term.trim().toLowerCase())) ||
            (item.id === "effort" &&
              "/effort reasoning thinking 推理强度".includes(
                term.trim().toLowerCase(),
              ))),
      );
  const options: Result[] =
    term.trim() && !term.trim().startsWith("/")
      ? [...rooms, ...commands]
      : [...commands, ...rooms];
  const index = Math.max(
    0,
    options.findIndex((option) => option.id === selection),
  );
  const selected = options[index];
  const filters: Record<Filter, string> = {
    all: t("All", "全部"),
    running: t("Running", "运行中"),
    requests: t("Requests", "待办"),
    unread: t("Unread", "未读"),
  };

  useLayoutEffect(() => {
    if (selected)
      document
        .getElementById("choice-" + selected.id)
        ?.scrollIntoView({ block: "nearest" });
  }, [selected?.id]);
  function activateSelected() {
    if (selected) document.getElementById("choice-" + selected.id)?.click();
  }
  function split(id: string) {
    show(null);
    pane.open(id);
  }
  return (
    <Modal label={title} cancel={cancel}>
      <div className="palette-content">
        <h2>{title}</h2>
        <p>
          {sessions ? (
            t(
              "Switching does not interrupt running sessions.",
              "工作中的会话不会因切换而停止。",
            )
          ) : (
            <>
              {t("Current session", "当前会话")} · <bdi>{current?.title}</bdi>
            </>
          )}
        </p>
        {help && (
          <dl>
            <dt>Tab / Shift + Tab</dt>
            <dd>{t("Move focus", "切换焦点")}</dd>
            <dt>↑ ↓</dt>
            <dd>{t("Select a search result", "选择搜索结果")}</dd>
            <dt>Enter</dt>
            <dd>{t("Open the selected result", "打开选中项")}</dd>
            <dt>Esc</dt>
            <dd>{t("Dismiss a menu", "关闭菜单")}</dd>
            <dt>Enter</dt>
            <dd>
              {state.native ? (
                <EnterHelp t={t} />
              ) : (
                t("Insert a new line in the draft", "草稿换行")
              )}
            </dd>
            {state.native?.provider === "codex" && (
              <>
                <dt>@</dt>
                <dd>
                  {t(
                    "Choose project files. Drop device files or paste PNGs in the draft.",
                    "选择项目文件。可将设备文件拖入草稿或粘贴 PNG 图片。",
                  )}
                </dd>
              </>
            )}
          </dl>
        )}
        <label>
          {t("Search", "查找")}
          <input
            autoComplete="off"
            value={term}
            ref={input}
            aria-controls="palette-results"
            aria-activedescendant={selected && "choice-" + selected.id}
            placeholder={
              sessions
                ? t("Session, project or branch", "会话、项目或分支")
                : help
                  ? t("Type an action name", "输入操作名")
                  : t("Session, project or action", "会话、项目或操作")
            }
            onChange={(e) => {
              search(e.target.value);
              select(undefined);
            }}
            onKeyDown={(e) => {
              if (
                e.nativeEvent.isComposing ||
                e.altKey ||
                e.ctrlKey ||
                e.metaKey
              )
                return;
              if (e.shiftKey) {
                if (e.key === "Enter" && selected?.sid) {
                  e.preventDefault();
                  split(selected.sid);
                }
                return;
              }
              if (e.key === "Enter") {
                e.preventDefault();
                activateSelected();
                return;
              }
              if (
                !options.length ||
                (e.key !== "ArrowUp" && e.key !== "ArrowDown")
              )
                return;
              e.preventDefault();
              const next =
                options[
                  (index + (e.key === "ArrowUp" ? -1 : 1) + options.length) %
                    options.length
                ]!;
              select(next.id);
            }}
          />
        </label>
        {sessions && (
          <div className="palette-filters">
            {(["all", "running", "requests", "unread"] as const).map(
              (value) => (
                <button
                  key={value}
                  aria-pressed={filter === value}
                  onClick={() => {
                    setFilter(value);
                    select(undefined);
                    input.current?.focus();
                  }}
                >
                  {filters[value]}
                </button>
              ),
            )}
          </div>
        )}
        <div id="palette-results">
          {!options.length && (
            <p role="status">
              {!sessions &&
              state.native?.provider === "pi" &&
              piIdle &&
              /^\/?compact$/i.test(term.trim())
                ? t(
                    "Pi needs enough earlier messages to compact. Continue the conversation, then check again.",
                    "Pi 需要足够的早期消息才能压缩。请继续对话后再检查。",
                  )
                : !sessions && term.trim().startsWith("/")
                  ? t(
                      "No matching command here. Type /status in your draft to check capabilities.",
                      "没有匹配命令。请在草稿输入 /status 查看会话能力。",
                    )
                  : sessions && !branches && entries.some((e) => e.project)
                    ? t("Checking branches…", "正在查找分支…")
                    : t(
                        "No matches. Try another search.",
                        "没有匹配项，请换个关键词。",
                      )}
            </p>
          )}
          {options.map((item) => {
            const props = {
              id: "choice-" + item.id,
              "data-selected": selected === item,
              onFocus: () => select(item.id),
            };
            return item.href ? (
              <a
                key={item.id}
                {...props}
                rel="noopener"
                href={item.href}
                onClick={(event) => {
                  if (event.shiftKey && item.sid) {
                    event.preventDefault();
                    split(item.sid);
                    return;
                  }
                  if (!event.ctrlKey && !event.metaKey && !event.shiftKey)
                    show(null);
                }}
              >
                {item.label}
                {!item.sid && <small>{t("Platform", "平台操作")}</small>}
              </a>
            ) : (
              <button
                key={item.id}
                {...props}
                disabled={item.id === "compact" && !compact}
                onClick={() => {
                  show(null);
                  item.action?.();
                }}
              >
                {item.label}
                {!sessions && (
                  <small>
                    {item.id === "compact" && !compact
                      ? t("Codex · Check /status", "Codex · 请查看 /status")
                      : item.native
                        ? nativeCommand
                        : t("Platform", "平台操作")}
                  </small>
                )}
              </button>
            );
          })}
        </div>
        {sessions && term.trim() && branches?.partial && (
          <p>
            {t(
              "Some branches are unavailable. Search by title or project.",
              "部分分支不可用，请按会话标题或项目查找。",
            )}
          </p>
        )}
        <div className="palette-keys">
          <kbd>↑ ↓</kbd>
          {t("Select", "选择")} <kbd>Enter</kbd>
          {t("Open", "打开")}{" "}
          {selected?.sid && (
            <>
              <kbd>Shift+Enter</kbd>
              {t("Split view", "分栏")}
            </>
          )}{" "}
          <kbd>Esc</kbd>
          {t("Cancel", "取消")}
        </div>
        <div className="foot">
          <button onClick={cancel}>{t("Back to draft", "回到草稿")}</button>
          <button
            className="primary"
            disabled={!selected || (selected.id === "compact" && !compact)}
            onClick={activateSelected}
          >
            {t("Open selected", "打开选中项")}
          </button>
        </div>
      </div>
    </Modal>
  );
}

export function Navigator({
  user,
  t,
  catalog,
  drafts,
  state,
  add,
  compact,
  tree,
  piIdle,
  branchActions,
  hostActions,
  subagent,
  collapsed,
  menu,
  closeMenu,
  composer,
  seen,
  readThrough,
  branch,
}: Props) {
  const [page, show] = useState<Page | null>(null);
  const anchor = useRef<HTMLSpanElement>(null);
  const [target, setTarget] = useState<HTMLElement | null>(null);
  const [footer, setFooter] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const panel = anchor.current?.closest("article");
    setTarget(panel?.querySelector(".session-switch") ?? null);
    setFooter(panel?.querySelector(".operation-search") ?? null);
  }, []);
  // Use the saved anchor directly. A layout effect can update the Latest
  // button one render after incoming activity advanced the replay cursor.
  const { sid } = state;
  const unread = readThrough < state.through;
  useEffect(() => {
    if (catalog) visit(catalog, seen, sid, readThrough);
  }, [catalog, sid, seen, readThrough]);
  const entries = useMemo(() => {
    if (!catalog) return [];
    const list = navigation(catalog, seen);
    const current = list.find((x) => x.session.id === sid);
    if (current) {
      current.unread = unread;
      current.session = { ...current.session, activity: state.active?.state };
    }
    return list;
  }, [catalog, seen, sid, unread, state.active?.state]);
  const current = entries.find((x) => x.session.id === sid);
  const active = current?.project ? current.session.workspaceId : "";
  const scope = useMemo(
    () =>
      page === "sessions"
        ? [
            ...new Set(
              entries
                .filter((entry) => entry.project)
                .map((entry) => entry.session.workspaceId),
            ),
          ].join(",")
        : active,
    [page, entries, active],
  );
  const branches = useBranches(user, scope, page === "sessions");
  useLayoutEffect(
    () => branch(branches?.names.get(active)),
    [active, branch, branches],
  );
  const pane = useContext(Pane);
  const sidebar = {
    user,
    catalog,
    entries,
    current,
    t,
    add,
    switcher: () => show("actions"),
  };
  return (
    <>
      <span hidden ref={anchor} />
      {pane.secondary ? (
        current?.project && (
          <a hidden className="new-chat" href={newSession(current, catalog)}>
            {t("New session", "新建会话")}
          </a>
        )
      ) : (
        <Sidebar {...sidebar} collapsed={collapsed} />
      )}
      {menu && (
        <Modal drawer label={t("Menu", "菜单")} cancel={closeMenu}>
          <Sidebar {...sidebar} collapsed={false} dismiss={closeMenu} />
        </Modal>
      )}
      {target &&
        createPortal(
          <button
            aria-label={t("Switch sessions", "快速切换会话")}
            aria-haspopup="dialog"
            onClick={() => show("sessions")}
          >
            <svg
              aria-hidden="true"
              width="18"
              height="18"
              viewBox="0 0 20 20"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.6"
            >
              <circle cx="8.5" cy="8.5" r="6.5" />
              <path d="M13 13l5 5" />
            </svg>
          </button>,
          target,
        )}
      {footer &&
        createPortal(
          <button
            aria-label={t("Find actions", "查找操作")}
            aria-haspopup="dialog"
            onClick={() => show("actions")}
          >
            {t("Find actions", "查找操作")}
          </button>,
          footer,
        )}
      {page && (
        <Palette
          composer={composer}
          key={page}
          page={page}
          show={show}
          cancel={() => {
            show(null);
            queueMicrotask(() =>
              composer.current?.focus({ preventScroll: true }),
            );
          }}
          entries={entries}
          current={current}
          t={t}
          branches={branches}
          drafts={drafts}
          state={state}
          compact={compact}
          tree={tree}
          piIdle={piIdle}
          branchActions={branchActions}
          hostActions={hostActions}
          subagent={subagent}
          add={add}
        />
      )}
    </>
  );
}
