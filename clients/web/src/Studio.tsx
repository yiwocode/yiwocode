import { useInbox } from "./useInbox";
import type { ModelChoice } from "./Models";
import { reviewRoute } from "./reviewRoute";
import type { Pick, Selection } from "./turnInputs";
import { Inbox } from "./Actions";
import { changeSession } from "./history";
import {
  Fragment,
  useMemo,
  useState,
  useRef,
  useEffect,
  useCallback,
  createContext,
  useContext,
  type ReactNode,
} from "react";
import { Failure, IdentityChanged, current, type Identity } from "./api";
import { Drafts } from "./drafts";
import {
  library,
  snapshot,
  registerProject,
  type Snapshot,
  type Library,
} from "./sessions";
import { browse, type Directory, type Target } from "./native";
import {
  phase,
  navigation,
  visit,
  matches,
  type Entry,
  type Filter,
} from "./navigation";
import { Icon, logo, more, spacer, down, type SymbolName } from "./Symbols";
import {
  useText,
  Tool,
  Popup,
  Option,
  Section,
  tick,
  rule,
  useMedia,
  useLook,
  toast,
  type Anchor,
} from "./UI";
import { Pane } from "./Pane";
import { Settings } from "./Settings";

import type { Permission } from "./presentation";
export type Panel =
  "files" | "diff" | "output" | "context" | "trees" | "sharing" | "history";
type Channel =
  | {
      room: Snapshot;
      files?: Pick[];
      send?: string;
      permission?: Permission;
      next?: boolean;
      restore?: boolean;
    }
  | { project: Target; nonce: number };
type Overlay =
  | "renameProject"
  | "renameSession"
  | "add"
  | "search"
  | "inbox"
  | "archive"
  | "projects"
  | "split"
  | "account"
  | "filter"
  | "project"
  | "session";
type Props = {
  recovery: (codes: string[] | null | undefined) => void;
  user: Identity;
  expire: () => void;
  logout: () => void;
};
function useDesk({ user, expire, logout, recovery }: Props) {
  const t = useText(),
    narrow = useMedia("(max-width:850px)"),
    phone = useMedia("(max-width:650px)");
  const [actions] = useState(
    () => new Map<string, { run: (item: string) => void; turn: boolean }>(),
  );
  const [starts] = useState(
    () =>
      new Map<
        string,
        {
          projectId: string;
          draft: string;
          choice: ModelChoice | undefined;
          files: Selection[];
          permission: Permission | undefined;
        }
      >(),
  );
  const [drafts] = useState(() => new Drafts(user)),
    [seen] = useState(() => new Map<string, number>());
  const [aliases, renameItem] = useState(new Map<string, string>());
  const [libraryData, update] = useState<Library>({
      projects: [],
      sessions: [],
    }),
    [loaded, finish] = useState(false);
  const [main, display] = useState<Channel>(),
    [peer, pair] = useState<Channel>();
  const [panel, inspect] = useState<Panel>(),
    [overlay, open] = useState<{
      kind: Overlay;
      anchor: Anchor;
      entry?: Entry | undefined;
      project?: Target | undefined;
    }>();
  const look = useLook();
  const [settings, setSettings] = useState(""),
    [side, fold] = useState(look.value.side !== false),
    [drawer, reveal] = useState(false);
  const [filter, filterBy] = useState<Filter>("all"),
    [error, fail] = useState<{ sid: string; lost: boolean }>();
  const [branch, named] = useState(new Map<string, string>()),
    [pins, pin] = useState<string[]>([]);
  const [offline, network] = useState(!navigator.onLine);
  const serial = useRef(0),
    listSerial = useRef(0),
    [busy, wait] = useState(false);
  const sid = main && "room" in main ? main.room.sid : "",
    second = peer && "room" in peer ? peer.room.sid : "";
  const key = "yiwo.session." + user.serverId + "." + user.deviceId;
  const catalog = useMemo<Library>(
    () =>
      aliases.size
        ? {
            projects: libraryData.projects.map((p) => ({
              ...p,
              name: aliases.get("p" + p.id) ?? p.name,
            })),
            sessions: libraryData.sessions.map((s) => ({
              ...s,
              title: aliases.get("s" + s.id) ?? s.title,
            })),
          }
        : libraryData,
    [libraryData, aliases],
  );
  useEffect(() => {
    const visible = new Set([
      ...libraryData.projects.map((p) => "p" + p.id),
      ...libraryData.sessions.map((s) => "s" + s.id),
    ]);
    renameItem((old) =>
      [...old.keys()].some((k) => !visible.has(k))
        ? new Map([...old].filter(([key]) => visible.has(key)))
        : old,
    );
  }, [libraryData]);
  const entries = navigation(catalog, seen);
  const watching = useRef(new Set<string>());
  useEffect(() => {
    const active = new Set<string>();
    for (const { session, title } of entries) {
      if (phase(session.activity)) active.add(session.id);
      else if (
        watching.current.has(session.id) &&
        look.value.notify !== false &&
        session.id !== sid &&
        session.id !== second &&
        session.activity !== "archived"
      ) {
        toast(title + " · " + t("Turn ended", "本轮已结束"));
      }
    }
    watching.current = active;
  }, [catalog]);
  function store(sid: string, mode: "push" | "replace" = "push") {
    const hash = sid ? "#session/" + sid : "";
    if (location.hash !== hash)
      history[mode === "push" ? "pushState" : "replaceState"](
        null,
        "",
        location.pathname + location.search + hash,
      );
    try {
      if (sid) sessionStorage.setItem(key, sid);
      else sessionStorage.removeItem(key);
    } catch {
      /* Tab storage is optional. */
    }
  }
  useEffect(() => {
    if (busy || !sid) return;
    const route = reviewRoute(location.hash);
    if (
      route?.sid === sid &&
      panel !== (route.mode === "review" ? "diff" : "files")
    )
      store(sid, "replace");
  }, [busy, sid, panel]);
  function close() {
    open(undefined);
  }
  function menu(
    kind: Overlay,
    anchor: Anchor = null,
    entry?: Entry,
    project?: Target,
  ) {
    open({ kind, anchor, entry, project });
  }
  const inbox = useInbox(
    user,
    () => {
      if (!overlay) menu("inbox");
    },
    overlay?.kind === "inbox",
  );
  function toggle() {
    if (narrow) reveal(!drawer);
    else fold(!side);
  }
  function showPanel(name?: Panel) {
    if (name) pair(undefined);
    inspect(name === panel ? undefined : name);
    close();
    reveal(false);
  }
  function configure(section: string) {
    if (section || !sid) {
      setSettings(section);
      return;
    }
    // Readers are disconnected while settings are open. Re-authorize both
    // panes before mounting their timelines again.
    display(undefined);
    pair(undefined);
    setSettings("");
    wait(true);
    const token = ++serial.current;
    void Promise.allSettled([
      snapshot(user, sid),
      second ? snapshot(user, second) : undefined,
    ]).then(([first, other]) => {
      if (token !== serial.current) return;
      wait(false);
      if (other.status === "rejected") denied(other.reason, second, true);
      if (first.status === "rejected") return denied(first.reason, sid);
      display({ room: first.value });
      if (other.status === "fulfilled" && other.value)
        pair({ room: other.value });
    });
  }
  function home() {
    serial.current++;
    close();
    inspect(undefined);
    reveal(false);
    pair(undefined);
    fail(undefined);
    setSettings("");
    wait(false);
  }
  function start(project?: Target) {
    if (!project)
      project =
        main && "project" in main
          ? main.project
          : entries.find((e) => e.session.id === sid)?.project;
    if (!project) {
      if (catalog.projects.length === 1) project = catalog.projects[0];
      else return menu(catalog.projects.length ? "projects" : "add");
    }
    home();
    store("");
    display({ project: project!, nonce: serial.current });
  }
  const refresh = useCallback(async () => {
    const token = ++listSerial.current;
    try {
      const next = await library(user);
      if (listSerial.current !== token) return;
      for (const [id, entry] of starts)
        if (!next.projects.some((p) => p.id === entry.projectId))
          starts.delete(id);
      drafts.retain(new Set(next.sessions.map((s) => s.id)));
      update(next);
      finish(true);
      return next;
    } catch (e) {
      if (listSerial.current !== token) return;
      if (
        e instanceof IdentityChanged ||
        (e instanceof Failure && e.status === 401)
      )
        expire();
      else fail((old) => old ?? { sid: "", lost: false });
    }
  }, [user, drafts, expire]);
  function denied(e: unknown, id: string, side = false) {
    if (
      e instanceof IdentityChanged ||
      (e instanceof Failure && e.status === 401)
    ) {
      expire();
      return;
    }
    const lost = e instanceof Failure && [403, 404].includes(e.status);
    if (lost) {
      drafts.delete(id);
      seen.delete(id);
      update((old) => ({
        ...old,
        sessions: old.sessions.filter((s) => s.id !== id),
      }));
      if (!side) store("", "replace");
      void refresh();
    }
    if (side) {
      pair(undefined);
      toast(t("Could not open the other session", "无法打开另一会话"));
      return;
    }
    display(undefined);
    pair(undefined);
    close();
    inspect(undefined);
    fail({ sid: id, lost });
    finish(true);
  }
  async function jump(id: string, split = false, back = false) {
    if (!id || (split && sid === id)) return;
    const secondary = split && !phone && !!sid;
    close();
    setSettings("");
    reveal(false);
    if (!secondary) {
      pair(undefined);
      display(undefined);
    }
    inspect(undefined);
    fail(undefined);
    const token = ++serial.current;
    wait(true);
    try {
      const next = await snapshot(user, id);
      if (token !== serial.current) return;
      if (secondary) pair({ room: next });
      else {
        display({ room: next });
        const route = back && reviewRoute(location.hash);
        if (route && route.sid === id && !next.shared)
          inspect(route.mode === "review" ? "diff" : "files");
        else store(id, back ? "replace" : "push");
      }
      seen.set(id, next.through);
    } catch (e) {
      if (token === serial.current) denied(e, id, secondary);
    } finally {
      if (token === serial.current) wait(false);
    }
  }
  function created(
    room: Snapshot,
    body: string,
    next: boolean,
    files: Pick[],
    permission: Permission,
    restore = false,
  ) {
    home();
    store(room.sid);
    display({ room, send: body, next, files, restore, permission });
    void refresh();
  }
  function swap() {
    if (!peer || !second) return;
    display(peer);
    pair(main);
    store(second);
  }
  useEffect(() => {
    const link = () =>
      location.hash.match(/^#session\/([a-f0-9]{32})(?:\/|$)/)?.[1];
    function navigate() {
      const id = link();
      if (id) void jump(id, false, true);
      else {
        home();
        display(undefined);
      }
    }
    let initial = link();
    if (!location.hash)
      try {
        initial = sessionStorage.getItem(key) ?? undefined;
      } catch {
        /* Optional. */
      }
    if (initial && /^[a-f0-9]{32}$/.test(initial))
      void jump(initial, false, true);
    void refresh().then((v) => {
      if (
        !initial &&
        !location.hash &&
        v?.projects.length === 1 &&
        !serial.current
      )
        start(v.projects[0]);
    });
    const pop = () => navigate();
    window.addEventListener("popstate", pop);
    return () => {
      window.removeEventListener("popstate", pop);
      serial.current++;
      listSerial.current++;
    };
  }, [user]);
  const listed = useRef(new Set<string>());
  useEffect(() => {
    if (!loaded) return;
    const prior = listed.current;
    listed.current = new Set(catalog.sessions.map((s) => s.id));
    const removed = (id: string) => prior.has(id) && !listed.current.has(id);
    if (removed(sid) || removed(second)) {
      close();
      pair(undefined);
      if (removed(sid)) {
        display(undefined);
        inspect(undefined);
        store("", "replace");
        fail({ sid, lost: true });
      }
    }
    if (
      main &&
      "project" in main &&
      !catalog.projects.some((p) => p.id === main.project.id)
    ) {
      starts.delete(main.project.workspaceId);
      home();
      display(undefined);
    }
    visit(
      catalog,
      seen,
      sid,
      catalog.sessions.find((s) => s.id === sid)?.lastSeq ?? 0,
    );
    if (second)
      seen.set(
        second,
        catalog.sessions.find((s) => s.id === second)?.lastSeq ?? 0,
      );
  }, [catalog, sid, second, seen, loaded]);
  useEffect(() => {
    const timer = setInterval(() => {
      if (!document.hidden)
        void current(user)
          .then(refresh)
          .catch((e) => {
            if (
              e instanceof IdentityChanged ||
              (e instanceof Failure && e.status === 401)
            )
              expire();
          });
    }, 10000);
    return () => clearInterval(timer);
  }, [user, refresh, expire]);
  useEffect(() => {
    const sync = () => {
      network(!navigator.onLine);
      if (navigator.onLine) void refresh();
    };
    window.addEventListener("online", sync);
    window.addEventListener("offline", sync);
    return () => {
      window.removeEventListener("online", sync);
      window.removeEventListener("offline", sync);
    };
  }, [refresh]);
  useEffect(() => {
    if (phone) {
      pair(undefined);
      inspect(undefined);
    }
  }, [phone]);
  useEffect(() => {
    function shortcuts(e: KeyboardEvent) {
      if (
        e.isComposing ||
        e.defaultPrevented ||
        document.querySelector("[aria-modal=true]")
      )
        return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k")
        menu(
          "search",
          document.activeElement instanceof HTMLElement
            ? document.activeElement
            : null,
        );
      else if (!settings && (e.ctrlKey || e.metaKey) && e.code === "KeyB")
        toggle();
      else if (!settings && e.altKey && e.code === "KeyO") menu("add");
      else if (!settings && e.altKey && e.code === "KeyD" && main)
        showPanel("diff");
      else if (e.key === "F6") {
        const other = document.activeElement?.closest("#main")
          ? "#right"
          : "#main";
        document
          .querySelector<HTMLElement>(
            other + " .box textarea," + other + " .tab.active",
          )
          ?.focus();
      } else if (e.altKey && e.code === "KeyN") start();
      else if (e.key === "Escape") {
        if (settings) configure("");
        else if (drawer) reveal(false);
        else if (panel) inspect(undefined);
        else if (peer) pair(undefined);
        else return;
      } else return;
      e.preventDefault();
    }
    window.addEventListener("keydown", shortcuts);
    return () => window.removeEventListener("keydown", shortcuts);
  });
  return {
    t,
    user,
    recovery,
    actions,
    starts,
    inbox,
    offline,
    serverName:
      look.value.servers?.find((item) => item.url === location.origin)?.name ||
      location.host,
    drafts,
    entries,
    markSeen: () => {
      for (const { session } of entries)
        seen.set(
          session.id,
          Math.max(seen.get(session.id) ?? 0, session.lastSeq),
        );
      update((previous) => ({ ...previous }));
    },
    renameItem,
    refresh,
    update,
    catalog,
    loaded,
    menu,
    overlay,
    close,
    jump,
    start,
    created,
    main,
    peer,
    pair,
    display,
    second,
    sid,
    swap,
    panel,
    showPanel,
    inspect,
    settings,
    configure,
    fold,
    side: narrow ? drawer : side,
    toggle,
    reveal,
    narrow,
    phone,
    logout,
    expire,
    denied,
    busy,
    error,
    home,
    store,
    filter,
    filterBy,
    branch,
    named,
    pins,
    pin,
  };
}
type Desk = ReturnType<typeof useDesk>;
const Context = createContext<Desk | null>(null);
export function useStudio() {
  const value = useContext(Context);
  if (!value) throw new Error("Missing workspace");
  return value;
}
export function Studio(props: Props) {
  const desk = useDesk(props);
  return (
    <Context.Provider value={desk}>
      <Workspace />
    </Context.Provider>
  );
}
export function navButton(
  icon: SymbolName,
  label: string,
  click: () => void,
  extra?: ReactNode,
  active = false,
) {
  return (
    <button className={"navitem" + (active ? " active" : "")} onClick={click}>
      <Icon name={icon} />
      <span className="cut grow">{label}</span>
      {extra}
    </button>
  );
}
const mac = /Mac|iPhone|iPad/.test(navigator.platform);
function Sidebar() {
  const {
    serverName,
    offline,
    t,
    entries,
    second,
    sid,
    user,
    inbox,
    catalog,
    menu,
    filter,
    jump,
    start,
    side,
    toggle,
    drafts,
    pins,
    configure,
    reveal,
  } = useStudio();
  const [folded, set] = useState<string[]>([]);
  const { count } = inbox;
  return (
    <nav
      id="nav"
      className={"stack" + (side ? "" : " hidden")}
      aria-label={t("Projects and sessions", "项目与会话")}
    >
      <div className="brand row">
        {logo}YiwoCode{spacer}
        <Tool
          icon="panel"
          label={t("Collapse sidebar", "收起侧栏")}
          onClick={toggle}
        />
      </div>
      {navButton(
        "edit",
        t("New session", "新建会话"),
        () => start(),
        <kbd>{mac ? "⌥ N" : "Alt N"}</kbd>,
      )}
      {navButton(
        "search",
        t("Search", "搜索"),
        () => menu("search"),
        <kbd>{mac ? "⌘" : "Ctrl"} K</kbd>,
      )}
      {navButton(
        "inbox",
        t("Inbox", "收件箱"),
        () => menu("inbox"),
        count ? <span className="badge">{count}</span> : null,
      )}
      <div className="between section">
        <button
          className="g4"
          aria-label={t("Filter sessions", "筛选项目会话")}
          onClick={(e) => menu("filter", e.currentTarget)}
        >
          {filter === "all"
            ? t("Projects", "项目")
            : t("In progress", "进行中")}
          {down}
        </button>
        <button className="small" onClick={() => menu("add")}>
          <Icon name="plus" />
          {t("Add project", "添加项目")}
        </button>
      </div>
      <div className="scroll grow" id="projects">
        {catalog.projects.length ? (
          catalog.projects.map((p) => {
            const rows = entries
              .filter(
                (e) =>
                  e.project?.id === p.id &&
                  e.session.activity !== "archived" &&
                  (filter === "all" ||
                    phase(e.session.activity) ||
                    sid === e.session.id),
              )
              .sort(
                (a, b) =>
                  Number(pins.includes(b.session.id)) -
                  Number(pins.includes(a.session.id)),
              );
            const hidden = folded.includes(p.id);
            return (
              <section key={p.id} className="group" data-proj={p.id}>
                <div className="row project">
                  <button
                    className="grow"
                    onClick={() =>
                      set(
                        hidden
                          ? folded.filter((x) => x !== p.id)
                          : [...folded, p.id],
                      )
                    }
                  >
                    {hidden ? more : down}
                    <Icon name="folder" />
                    <span className="cut">{p.name}</span>
                  </button>
                  <Tool
                    icon="more"
                    label={p.name + t(" project options", " 项目选项")}
                    onClick={(e) =>
                      menu("project", e.currentTarget, undefined, p)
                    }
                  />
                  <Tool
                    icon="plus"
                    label={
                      t("New session in ", "在 ") + p.name + t("", " 新建会话")
                    }
                    onClick={() => start(p)}
                  />
                </div>
                {!hidden &&
                  (rows.length ? (
                    rows.map((entry) => {
                      const id = entry.session.id,
                        status = phase(entry.session.activity),
                        draft = drafts.hasDraft(id);
                      const mark =
                        status === "running" ? (
                          <i className="spin" />
                        ) : status === "requests" ? (
                          <Icon
                            name={
                              entry.session.activity === "waiting_approval"
                                ? "shield"
                                : "chat"
                            }
                            c="accent"
                          />
                        ) : pins.includes(id) ? (
                          <Icon name="pin" />
                        ) : draft ? (
                          <Icon name="edit" />
                        ) : null;
                      return (
                        <div
                          className={"thread" + (id === sid ? " selected" : "")}
                          data-thread={id}
                          key={id}
                        >
                          <button
                            className="entry"
                            data-hint={entry.title}
                            onClick={(e) => jump(id, e.shiftKey)}
                          >
                            <span
                              className={
                                "status " +
                                (mark ? "" : entry.unread ? "unread" : "idle")
                              }
                            >
                              {mark}
                            </span>
                            <span className="grow cut">{entry.title}</span>
                            <small>
                              {id === second
                                ? t("Side", "并排")
                                : draft
                                  ? t("Draft", "草稿")
                                  : null}
                            </small>
                          </button>
                          <Tool
                            icon="more"
                            label={
                              t("Session actions", "会话操作") +
                              " · " +
                              entry.title
                            }
                            c="more"
                            onClick={(e) =>
                              menu("session", e.currentTarget, entry)
                            }
                          />
                        </div>
                      );
                    })
                  ) : (
                    <button className="mute small" onClick={() => start(p)}>
                      <Icon name="plus" />
                      {t("New session", "新建会话")}
                    </button>
                  ))}
              </section>
            );
          })
        ) : (
          <button className="border" onClick={() => menu("add")}>
            <Icon name="addfolder" />
            {t("Choose project directory", "选择项目目录")}
          </button>
        )}
      </div>
      <footer>
        {navButton("archive", t("Archived sessions", "归档会话"), () =>
          menu("archive"),
        )}
        {navButton("settings", t("Settings", "设置"), () => {
          reveal(false);
          configure("general");
        })}
        <button
          className="account"
          onClick={(e) => menu("account", e.currentTarget)}
        >
          <span className="avatar">
            {Array.from(user.username)[0]?.toUpperCase()}
          </span>
          <span className="cut grow strong">
            {user.username}
            <small>
              {!offline && <i className="dot" />}
              {serverName} ·{" "}
              {offline ? t("Offline", "离线") : t("Connected", "已连接")}
            </small>
          </span>
          {down}
        </button>
      </footer>
    </nav>
  );
}
function Workspace() {
  const d = useStudio(),
    {
      t,
      main,
      peer,
      panel,
      overlay,
      loaded,
      error,
      menu,
      settings,
      busy,
      toggle,
      side,
    } = d;
  const returning = useRef(false);
  useEffect(() => {
    if (settings) returning.current = true;
    if (
      !busy &&
      !settings &&
      !overlay &&
      (document.activeElement === document.body ||
        document.activeElement?.closest(".entry")) &&
      (!d.narrow || returning.current)
    )
      document
        .querySelector<HTMLTextAreaElement>("#main .box textarea")
        ?.focus({ preventScroll: true });
    if (!busy && !settings) returning.current = false;
  }, [busy, settings]);
  const drag = useRef(false);
  function resizePanel(width: number) {
    const desk = document.getElementById("desk")!;
    const left = document.getElementById("main")!.getBoundingClientRect().left;
    desk.style.setProperty(
      peer ? "--split" : "--inspector",
      Math.max(330, Math.min(width, innerWidth - left - 330)) + "px",
    );
  }
  function layout(channel: Channel, secondary = false) {
    const key =
      "room" in channel
        ? JSON.stringify([
            channel.room.sid,
            channel.room.bindingId,
            channel.room.epoch,
            channel.room.draftReset,
            channel.room.profileRevision,
            channel.room.archived,
            channel.room.shared,
          ])
        : channel.nonce;
    return <Pane key={key} channel={channel} secondary={secondary} />;
  }
  return (
    <>
      {d.offline && (
        <button role="alert" className="error-note" onClick={() => d.refresh()}>
          {t("Offline · Reconnect", "离线 · 重新连接")}
        </button>
      )}
      {settings ? (
        <Settings />
      ) : (
        <>
          <Sidebar />
          <main
            className="panel grow"
            id="main"
            inert={busy || (d.narrow && side)}
            aria-busy={busy}
          >
            {main ? (
              layout(main)
            ) : (
              <div className="stack pane">
                <header className="row topbar">
                  <Tool
                    icon="panel"
                    label={t("Toggle sidebar", "切换侧栏")}
                    onClick={toggle}
                  />
                  {d.serverName}
                  {spacer}
                  <Tool
                    icon="monitor"
                    label={t("Switch server", "切换服务器")}
                    onClick={(e) => menu("account", e.currentTarget)}
                  />
                </header>
                <div className="stack empty grow" style={{ minHeight: 0 }}>
                  {logo}
                  {busy || !loaded ? (
                    <i className="spin" />
                  ) : error ? (
                    <>
                      <h2>
                        {error.lost
                          ? t(
                              "This session is no longer available",
                              "此会话已无法访问",
                            )
                          : t(
                              "Unable to verify this session",
                              "暂时无法核实会话状态",
                            )}
                      </h2>
                      <button
                        className="primary"
                        onClick={() =>
                          error.sid
                            ? d.jump(error.sid)
                            : d.refresh().then((v) => {
                                if (v) d.home();
                              })
                        }
                      >
                        {t("Refresh access", "刷新权限")}
                      </button>
                      <button
                        onClick={() => {
                          d.store("", "replace");
                          d.home();
                        }}
                      >
                        {t("Back to projects", "返回项目")}
                      </button>
                    </>
                  ) : d.catalog.projects.length ? (
                    <>
                      <h2>{t("New session", "新建会话")}</h2>
                      <button className="primary" onClick={() => d.start()}>
                        <Icon name="edit" />
                        {t("Choose project", "选择项目")}
                      </button>
                    </>
                  ) : (
                    <>
                      <h2>{t("Open your first project", "打开第一个项目")}</h2>
                      <p className="mute">
                        {t("Choose a working directory on ", "在 ") +
                          d.serverName +
                          t(".", " 上选择工作目录。")}
                      </p>
                      <button className="primary" onClick={() => menu("add")}>
                        <Icon name="addfolder" />
                        {t("Add project", "添加项目")}
                      </button>
                      <button
                        className="mute"
                        onClick={() => d.configure("servers")}
                      >
                        {t("Manage servers", "管理服务器")}
                      </button>
                    </>
                  )}
                </div>
              </div>
            )}
          </main>
          <div
            id="shade"
            onClick={() => {
              if (d.narrow && side) d.reveal(false);
              else {
                d.pair(undefined);
                d.inspect(undefined);
              }
            }}
          />
          <aside id="right" className={"panel stack" + (peer ? " side" : "")}>
            {(peer || panel) && (
              <>
                <div
                  id="handle"
                  role="separator"
                  aria-label={d.t("Adjust pane width", "调整分栏宽度")}
                  aria-orientation="vertical"
                  tabIndex={0}
                  onKeyDown={(e) => {
                    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
                    e.preventDefault();
                    resizePanel(
                      e.currentTarget.parentElement!.getBoundingClientRect()
                        .width + (e.key === "ArrowLeft" ? 24 : -24),
                    );
                  }}
                  onPointerDown={(e) => {
                    e.currentTarget.setPointerCapture(e.pointerId);
                    drag.current = true;
                  }}
                  onLostPointerCapture={() => (drag.current = false)}
                  onPointerMove={(e) => {
                    if (!drag.current) return;
                    resizePanel(innerWidth - e.clientX);
                  }}
                />
                {peer && layout(peer, true)}
              </>
            )}
          </aside>
        </>
      )}
      {overlay && <Overlays key={overlay.kind} {...overlay} />}
    </>
  );
}
export type { Channel };
function Overlays({
  kind,
  anchor,
  entry,
  project,
}: NonNullable<Desk["overlay"]>) {
  const d = useStudio(),
    { t, catalog, entries, start, menu, jump, close, user, sid } = d;
  const [query, search] = useState(""),
    [index, move] = useState(0),
    look = useLook();
  const options = entries.filter(
    (e) =>
      matches(e, query, "all", d.branch) &&
      (kind !== "split" || e.session.id !== sid),
  );
  const active = entry ?? entries.find((e) => e.session.id === sid);
  const target = project ?? active?.project;
  const renaming =
    kind === "renameProject"
      ? target && {
          key: "p" + target.id,
          title: t("Project name", "项目名称"),
          name: target.name,
        }
      : kind === "renameSession"
        ? active && {
            key: "s" + active.session.id,
            title: t("Session title", "会话标题"),
            name: active.title,
          }
        : undefined;
  if (renaming)
    return (
      <Popup title={renaming.title} close={close}>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const name = String(new FormData(e.currentTarget).get("name") ?? "")
              .trim()
              .replace(/[\p{Cc}\p{Bidi_Control}]/gu, "");
            if (name)
              d.renameItem((items) => new Map(items).set(renaming.key, name));
            close();
          }}
        >
          <input
            className="field"
            autoFocus
            id="name"
            name="name"
            aria-label={renaming.title}
            maxLength={96}
            defaultValue={renaming.name}
            required
          />
          <p className="small mute">
            {t(
              "Display name for this tab only.",
              "仅更改本标签页内的显示名称。",
            )}
          </p>
          <div className="actions">
            <button type="button" onClick={close}>
              {t("Cancel", "取消")}
            </button>
            <button className="primary">{t("Save", "保存")}</button>
          </div>
        </form>
      </Popup>
    );
  if (kind === "add") return <Folders />;
  if (kind === "search" || kind === "split") {
    const split = kind === "split";
    const focused =
      anchor?.closest<HTMLElement>("[data-pane]")?.dataset.pane ?? sid;
    const pane = d.actions.get(focused);
    const action = (icon: SymbolName, label: string, run: () => void) => ({
      icon,
      label,
      detail: "",
      run,
    });
    const setting = (section: string, icon: SymbolName, label: string) =>
      action(icon, label, () => {
        close();
        d.configure(section);
      });
    const local = (key: string, icon: SymbolName, label: string) =>
      action(icon, label, () => {
        close();
        d.actions.get(focused)?.run(key);
      });
    const items = [
      ...options.map((e) => ({
        label: e.title,
        detail: [e.projectName, e.session.profileId, e.session.activity]
          .filter(Boolean)
          .join(" · "),
        icon: "chat" as SymbolName,
        run: (side: boolean) => jump(e.session.id, split || side),
      })),
      ...(split
        ? []
        : [
            {
              label: t("New session", "新建会话"),
              detail: "Alt N",
              icon: "edit" as const,
              run: () => start(),
            },
            {
              label: t("Add project", "添加项目"),
              detail: "",
              icon: "addfolder" as const,
              run: () => menu("add"),
            },
            action("inbox", t("Inbox", "收件箱"), () => menu("inbox")),
            ...(pane
              ? [
                  local(
                    "permissions",
                    "shield",
                    t("Session permissions", "会话权限"),
                  ),
                ]
              : []),
            setting(
              "appearance",
              "sun",
              t("Appearance and thinking display", "外观与思考显示"),
            ),
            ...(pane && focused
              ? [
                  local(
                    "context",
                    "gauge",
                    t("Run details and context", "运行详情与上下文"),
                  ),
                  local(
                    "status",
                    "list",
                    t(
                      "Session capabilities and native commands",
                      "会话能力与原生命令",
                    ),
                  ),
                  ...(pane.turn
                    ? [
                        local(
                          "turn",
                          "clock",
                          t("This turn only", "仅本轮参数"),
                        ),
                      ]
                    : []),
                ]
              : []),
            setting("general", "settings", t("Settings", "打开设置")),
            setting("servers", "monitor", t("Manage servers", "管理服务器")),
            setting(
              "policy",
              "shield",
              t(
                "Run policy · concurrency and approvals",
                "运行策略 · 并发与审批",
              ),
            ),
            setting("members", "user", t("Members and audit", "成员与审计")),
            setting(
              "agents",
              "terminal",
              t("Agent configuration and discovery", "Agent 配置与探测"),
            ),
            setting("shortcuts", "keyboard", t("Shortcuts", "快捷键")),
            action("moon", t("Toggle theme", "切换明暗主题"), () => {
              const next = {
                ...look.value,
                theme: document.documentElement.classList.contains("dark")
                  ? "light"
                  : "dark",
              };
              if (!look.save(next)) look.choose(next);
              close();
            }),
            ...(d.main && !d.settings
              ? [
                  action(
                    "history",
                    t("Restore native history", "恢复原生历史"),
                    () => {
                      if (focused && focused === d.second) d.swap();
                      d.showPanel("history");
                    },
                  ),
                ]
              : []),
            ...catalog.projects.map((p) => ({
              label: p.name,
              detail: t("New session", "新建会话"),
              icon: "folder" as const,
              run: () => start(p),
            })),
          ].filter((item) =>
            item.label.toLowerCase().includes(query.toLowerCase()),
          )),
    ];
    return (
      <Popup
        kind="palette"
        c="palette"
        title={t("Search", "搜索")}
        close={close}
        keys={(e) => {
          if (!items.length) return;
          if (e.key === "Enter") items[index]?.run(e.shiftKey);
          else if (["ArrowUp", "ArrowDown"].includes(e.key)) {
            const i =
              (index + items.length + (e.key === "ArrowUp" ? -1 : 1)) %
              items.length;
            move(i);
            e.currentTarget
              .querySelectorAll(".results .option")
              .item(i)
              ?.scrollIntoView({ block: "nearest" });
          } else return;
          e.preventDefault();
        }}
      >
        <div className="row search">
          <Icon name="search" c="mute" />
          <input
            id="query"
            autoComplete="off"
            aria-label={t("Search", "搜索")}
            placeholder={
              split
                ? t("Choose a parallel session", "选择并排会话")
                : t(
                    "Search sessions, projects or actions…",
                    "搜索会话、项目或操作…",
                  )
            }
            value={query}
            onChange={(e) => {
              search(e.target.value);
              move(0);
            }}
          />
          <Tool icon="x" label={t("Close", "关闭")} onClick={close} />
        </div>
        <div className="results">
          {items.map((item, i) => (
            <Fragment key={i}>
              {!i && options.length > 0 && (
                <Section>{t("Sessions", "会话")}</Section>
              )}
              {i === options.length && (
                <Section>{t("Actions", "操作")}</Section>
              )}
              <Option
                icon={item.icon}
                label={item.label}
                detail={item.detail}
                active={index === i}
                onClick={(e) => item.run(e.shiftKey)}
              />
            </Fragment>
          ))}
          {!items.length && (
            <div className="info">
              {t("No matching sessions", "没有匹配的会话")}
            </div>
          )}
        </div>
        <div className="keys">
          {t("↑ ↓ Select　↵ Open　", "↑ ↓ 选择　 ↵ 打开　")}
          {!split &&
            t("Shift ↵ Open alongside　", "Shift ↵ 并排打开　")}Esc{" "}
          {t("Cancel", "取消")}
        </div>
      </Popup>
    );
  }
  if (kind === "inbox") return <Inbox />;
  if (kind === "archive") {
    const list = entries.filter((e) => e.session.activity === "archived");
    return (
      <Popup title={t("Archived sessions", "归档会话")} close={close}>
        {list.length ? (
          list.map((e) => (
            <Option
              key={e.session.id}
              icon="chat"
              label={e.title}
              detail={e.projectName}
              onClick={() => jump(e.session.id)}
            />
          ))
        ) : (
          <div className="info">{t("Nothing here yet", "暂无记录")}</div>
        )}
      </Popup>
    );
  }
  return (
    <Popup
      title={t("Options", "选项")}
      anchor={anchor}
      kind="menu"
      close={close}
    >
      {kind === "filter" &&
        (["all", "running"] as const).map((v) => (
          <Option
            key={v}
            label={
              v === "all"
                ? t("All projects", "所有项目")
                : t("Active and waiting only", "只看进行中和待处理")
            }
            tail={tick(d.filter === v)}
            onClick={() => {
              d.filterBy(v);
              close();
            }}
          />
        ))}
      {kind === "projects" && (
        <>
          <Section>
            {t("Choose project · New session", "选择项目 · 新建会话")}
          </Section>
          {catalog.projects.map((p) => (
            <Option
              key={p.id}
              icon="folder"
              label={p.name}
              onClick={() => start(p)}
            />
          ))}
          {rule}
          <Option
            icon="addfolder"
            label={t("Add project", "添加项目")}
            onClick={() => menu("add")}
          />
        </>
      )}
      {kind === "account" && (
        <>
          <Section>
            {user.username} · {d.serverName}
          </Section>
          <Option
            icon="user"
            label={t("Account and devices", "账号与设备")}
            onClick={() => {
              close();
              d.configure("account");
            }}
          />
          <Option
            icon="retry"
            label={t("Refresh projects", "刷新项目")}
            onClick={() => {
              void d.refresh();
              close();
            }}
          />
          <Option
            icon="monitor"
            label={t("Servers", "服务器")}
            onClick={() => {
              close();
              d.configure("servers");
            }}
          />
          <Option
            icon="settings"
            label={t("Settings", "设置")}
            onClick={() => {
              close();
              d.configure("general");
            }}
          />
          <Option
            icon="chat"
            label={t("中文", "English")}
            onClick={() => {
              look.save({ ...look.value, zh: !look.value.zh });
              close();
            }}
          />
          {rule}
          <Option
            icon="back"
            label={t("Sign out", "退出登录")}
            onClick={() => {
              close();
              d.logout();
            }}
          />
        </>
      )}
      {kind === "project" && target && (
        <>
          <Section>{target.name}</Section>
          <Option
            icon="edit"
            label={t("New session", "新建会话")}
            onClick={() => start(target)}
          />
          <Option
            icon="history"
            label={t("Discover native history", "发现原生历史")}
            onClick={() => {
              start(target);
              d.showPanel("history");
            }}
          />
          <Option
            icon="folder"
            label={t("Rename project", "重命名项目")}
            onClick={() => menu("renameProject", null, undefined, target)}
          />
          <Option
            icon="settings"
            label={t("Manage projects and directories", "管理项目与目录")}
            onClick={() => {
              close();
              d.configure("projects");
            }}
          />
          <Option
            icon="branch"
            label={t("Branches and worktrees", "分支与工作树")}
            onClick={() => {
              start(target);
              d.showPanel("trees");
            }}
          />
        </>
      )}
      {kind === "session" && active && <SessionMenu entry={active} />}
    </Popup>
  );
}
function SessionMenu({ entry }: { entry: Entry }) {
  const d = useStudio(),
    { t, jump, sid, pins, pin, close } = d,
    id = entry.session.id;
  const [pending, wait] = useState(false);
  const pinned = pins.includes(id);
  async function archive() {
    wait(true);
    try {
      const room = await snapshot(d.user, id);
      await changeSession(d.user, room, {
        action: room.archived ? "reopen" : "archive",
      });
      await d.refresh();
      close();
      if (sid === id) await jump(id);
    } catch {
      toast(t("Check session access and refresh.", "请核对会话权限并刷新。"));
    } finally {
      wait(false);
    }
  }
  return (
    <>
      <Section>{entry.title}</Section>
      <Option
        icon="edit"
        label={t("Rename", "重命名")}
        onClick={() => d.menu("renameSession", null, entry)}
      />
      <Option
        icon="pin"
        label={pinned ? t("Unpin", "取消置顶") : t("Pin session", "置顶会话")}
        onClick={() => {
          pin(pinned ? pins.filter((i) => i !== id) : [...pins, id]);
          close();
        }}
      />
      <Option
        icon="split"
        label={
          sid === id
            ? t("Open another session alongside", "并排打开另一会话")
            : t("Open alongside", "在旁边打开")
        }
        onClick={() => (sid === id ? d.menu("split") : jump(id, true))}
      />
      {entry.project && (
        <Option
          icon="plus"
          label={t("New session in this project", "在此项目新建会话")}
          onClick={() => d.start(entry.project)}
        />
      )}
      <Option
        icon="copy"
        label={t("Copy link", "复制链接")}
        onClick={() => {
          void navigator.clipboard.writeText(
            location.origin + location.pathname + "#session/" + id,
          );
          close();
        }}
      />
      {!entry.session.shared && (
        <>
          <Option
            icon="user"
            label={t("Sharing and permissions", "分享与权限")}
            onClick={async () => {
              if (sid !== id) await jump(id);
              d.showPanel("sharing");
            }}
          />
          {entry.project && (
            <Option
              icon="history"
              label={t("Restore native history", "恢复原生历史")}
              onClick={() => {
                d.start(entry.project);
                d.showPanel("history");
              }}
            />
          )}
          {rule}
          <Option
            disabled={pending}
            icon="archive"
            label={
              entry.session.activity === "archived"
                ? t("Reopen", "取消归档")
                : t("Archive", "归档会话")
            }
            onClick={archive}
          />
        </>
      )}
    </>
  );
}
function Folders() {
  const { t, user, start, update, close } = useStudio();
  const [dir, set] = useState<Directory>(),
    [path, edit] = useState(""),
    [alias, rename] = useState(""),
    [busy, wait] = useState(false),
    [error, fail] = useState("");
  const request = useRef<AbortController | null>(null);
  const typed = useRef(0);
  async function visit(path: string, add = false) {
    const version = typed.current;
    request.current?.abort();
    const ctl = (request.current = new AbortController());
    wait(true);
    fail("");
    try {
      const result = await browse(user, path, ctl.signal);
      if (ctl.signal.aborted) return;
      if (add && path) {
        const receipt = await registerProject(
          user,
          alias.trim() || path.split("/").at(-1)!,
          path,
        );
        if (ctl.signal.aborted) return;
        update(receipt.catalog);
        start(receipt.catalog.projects.find((p) => p.id === receipt.project));
      } else {
        set(result);
        if (typed.current === version) edit(path ? path + "/" : "");
      }
    } catch (e) {
      if (!ctl.signal.aborted)
        fail(
          e instanceof Failure && e.status === 403
            ? t(
                "Permission denied. Choose another directory.",
                "没有访问这个目录的权限。请选择其他目录。",
              )
            : t(
                "Check the path under the server project root and try again.",
                "请检查服务器项目根目录下的路径后重试。",
              ),
        );
    } finally {
      if (!ctl.signal.aborted) wait(false);
    }
  }
  useEffect(() => {
    void visit("");
    return () => request.current?.abort();
  }, []);
  const rows = (dir?.directories ?? [])
    .map((name) => ({ name, path: dir?.path ? dir.path + "/" + name : name }))
    .filter((r) => r.path.toLowerCase().includes(path.trim().toLowerCase()));
  const first = path.includes("/") ? undefined : rows[0];
  const next = first?.path ?? path.trim().replace(/\/+$/, "");
  return (
    <Popup title={t("Add project", "添加项目")} close={close} busy={busy}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (next && !busy) void visit(next, true);
        }}
      >
        <p className="row">
          <Icon name="monitor" />
          {dir?.host ?? location.hostname} · {location.origin}
        </p>
        <input
          autoComplete="off"
          aria-label={t("Project directory", "项目目录")}
          id="path"
          className="field"
          value={path}
          placeholder={t(
            "Search or enter a relative path",
            "搜索目录，或粘贴相对路径",
          )}
          onChange={(e) => {
            typed.current++;
            edit(e.target.value);
            fail("");
          }}
        />
        <details>
          <summary className="small mute">
            {t("Project name", "项目名称")} ·{" "}
            {alias.trim() || next.split("/").at(-1) || location.host}
          </summary>
          <input
            className="field"
            value={alias}
            aria-label={t("Project name", "项目名称")}
            onChange={(e) => rename(e.target.value)}
            placeholder={next.split("/").at(-1)}
          />
        </details>
        <div id="error" className="red small" role="alert">
          {error}
        </div>
        <Section>
          {t("Choose a directory to start a session", "选择目录并开始会话")}
        </Section>
        <div id="dirs" className="scroll" style={{ maxHeight: "32dvh" }}>
          {dir?.path && (
            <Option
              icon="back"
              label=".."
              onClick={() => visit(dir.path.split("/").slice(0, -1).join("/"))}
            />
          )}
          {rows.map((r) => (
            <div key={r.path} className="row">
              <Option
                icon="folder"
                label={r.name}
                detail={r.path}
                active={first === r}
                onClick={() => visit(r.path, true)}
              />
              <Tool
                icon="right"
                label={t("Browse ", "浏览 ") + r.name}
                onClick={() => visit(r.path)}
              />
            </div>
          ))}
          {busy ? (
            <i className="spin" />
          ) : (
            !rows.length && (
              <div className="info">
                {t(
                  "Press Enter to use the path above.",
                  "按 Enter 使用上方的自定义目录。",
                )}
              </div>
            )
          )}
        </div>
        <div className="actions">
          <button type="button" onClick={close} disabled={busy}>
            {t("Cancel", "取消")}
          </button>
          <button className="primary" disabled={!next || busy}>
            {first
              ? t("Open ", "打开 ") + first.name
              : t("Open directory", "打开此目录")}
          </button>
        </div>
      </form>
    </Popup>
  );
}
