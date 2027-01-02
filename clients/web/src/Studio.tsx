import { msg, type Copy } from "./i18n";
import { region, languages } from "./i18n";
import { connect, returnOrigin } from "./servers";
import { destination } from "./api";
import { agentNames } from "./native";
import { copyText } from "./Reading";
import { useInbox } from "./useInbox";
import type { ModelChoice } from "./Models";
import { reviewRoute } from "./reviewRoute";
import type { Pick, Selection } from "./turnInputs";
import { Inbox } from "./Actions";
import { changeSession, viewers } from "./history";
import {
  Fragment,
  useMemo,
  useEffectEvent,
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
  draftScope,
  workspaces,
  snapshot,
  registerProject,
  type Snapshot,
  type Library,
} from "./sessions";
import {
  browse,
  type Directory,
  type Target,
  type LaunchReceipt,
} from "./native";
import {
  phase,
  readBranches,
  navigation,
  visit,
  matches,
  type Entry,
  type Filter,
} from "./navigation";
import {
  Avatar,
  Icon,
  logo,
  more,
  spacer,
  down,
  type SymbolName,
} from "./Symbols";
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
import { advance, initial } from "./replay";
import { prepareAccess } from "./useGrants";
import { Settings } from "./Settings";

import type { Permission } from "./presentation";
export type Panel =
  "files" | "diff" | "output" | "context" | "trees" | "sharing" | "history";
type Channel =
  | {
      room: Snapshot;
      prepared?: Awaited<ReturnType<typeof advance>>;
      access?: Awaited<ReturnType<typeof prepareAccess>>;
      files?: Pick[];
      send?: string;
      launchTop?: number | undefined;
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
  | "newProject"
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
function activity(entry: Entry, t: Copy) {
  return activityLabel(entry.session.activity, t);
}
export function activityLabel(state: string | undefined, t: Copy) {
  return state === "waiting_approval"
    ? msg(t, "studio.waitingForApproval")
    : state === "waiting_input"
      ? msg(t, "studio.waitingForInput")
      : state === "unknown"
        ? msg(t, "inspector.outcomeUnknown")
        : state === "archived"
          ? msg(t, "studio.archived")
          : phase(state) === "running"
            ? msg(t, "studio.running")
            : msg(t, "inspector.idle");
}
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
          opened: LaunchReceipt | undefined;
          files: Selection[];
          permission: Permission | undefined;
        }
      >(),
  );
  const [drafts] = useState(() => new Drafts(user)),
    [seen] = useState(() => new Map<string, number>());
  const look = useLook();
  const [aliases, renameItem] = useState(() => new Map(look.value.aliases));
  const [folded, setFolded] = useState<string[]>(look.value.folded ?? []);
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
  const [settings, setSettings] = useState(""),
    [side, fold] = useState(look.value.side !== false),
    [drawer, reveal] = useState(false);
  const [filter, filterBy] = useState<Filter>("all"),
    [error, fail] = useState<{ sid: string; lost: boolean }>();
  const [branch, named] = useState(new Map<string, string>()),
    [pins, pin] = useState<string[]>(look.value.pins ?? []);
  useEffect(() => {
    if (loaded)
      look.save({ ...look.value, pins, folded, aliases: [...aliases] });
  }, [pins, folded, aliases, loaded]);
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
    if (!loaded) return;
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
        toast(title + " · " + msg(t, "studio.turnEnded"));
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
    else {
      fold(!side);
      const next = { ...look.value, side: !side };
      if (!look.save(next)) look.choose(next);
    }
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
  function start(project?: Target, alongside = false) {
    if (!project) {
      const focused =
        document.activeElement?.closest<HTMLElement>("[data-pane]")?.dataset
          .pane ?? sid;
      const e = entries.find((item) => item.session.id === focused);
      if (e?.project)
        project =
          e.project.workspaceId === e.session.workspaceId
            ? e.project
            : {
                ...e.project,
                workspaceId: e.session.workspaceId,
                managed: true,
              };
      else if (main && "project" in main) project = main.project;
    }
    if (!project) {
      if (catalog.projects.length === 1) project = catalog.projects[0];
      else return menu(catalog.projects.length ? "newProject" : "add");
    }
    if (alongside && !phone && sid) {
      close();
      inspect(undefined);
      reveal(false);
      pair({ project: project!, nonce: ++serial.current });
      return;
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
      toast(msg(t, "studio.couldNotOpenTheOtherSession"));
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
    // Keep the current pane inert until its replacement is ready. Clearing
    // it first paints an empty workspace between two readable conversations.
    const switching =
      !secondary &&
      !settings &&
      !!sid &&
      id !== sid &&
      main &&
      "room" in main &&
      !main.send;
    if (!secondary) {
      pair(undefined);
      if (!switching) display(undefined);
    }
    inspect(undefined);
    fail(undefined);
    const token = ++serial.current;
    wait(true);
    try {
      let next = await snapshot(user, id);
      if (token !== serial.current) return;
      if (secondary) pair({ room: next });
      else {
        if (
          switching &&
          next.native &&
          next.through &&
          draftScope(next) &&
          !next.archived
        ) {
          const prepared = await advance(user, initial(next));
          if (token !== serial.current) return;
          const view = prepared.next;
          if (
            view.archived !== next.archived ||
            draftScope(view) !== draftScope(next)
          ) {
            next = await snapshot(user, id);
            if (token !== serial.current) return;
            display({ room: next });
          } else {
            const access =
              view.high === view.through
                ? await prepareAccess(user, view)
                : undefined;
            if (token !== serial.current) return;
            display({ room: next, prepared, access });
          }
        } else display({ room: next });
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
  function reviewReply(id: string, turn: string) {
    if (id !== sid && id !== second) return;
    const hash = "#session/" + id + "/review/turn/" + turn;
    if (location.hash !== hash) history.pushState(null, "", hash);
    void jump(id, false, true);
  }
  function created(
    room: Snapshot,
    body: string,
    next: boolean,
    files: Pick[],
    permission: Permission,
    restore = false,
    secondary = false,
    launchTop?: number,
  ) {
    if (secondary) {
      pair({ room, send: body, next, files, restore, permission, launchTop });
      void refresh();
      return;
    }
    home();
    store(room.sid);
    display({ room, send: body, next, files, restore, permission, launchTop });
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
  const handleKey = useEffectEvent((e: KeyboardEvent) => {
    if (settings && e.key !== "Escape") return;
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
    else if (!busy && !settings && e.altKey && e.code === "KeyD" && main)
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
    } else if (e.altKey && e.code === "KeyN") {
      const side = !!peer && !!document.activeElement?.closest("#right");
      start(side && peer && "project" in peer ? peer.project : undefined, side);
    } else if (e.key === "Escape") {
      if (settings) configure("");
      else if (drawer) reveal(false);
      else if (panel) inspect(undefined);
      else if (peer) pair(undefined);
      else return;
    } else return;
    e.preventDefault();
  });
  useEffect(() => {
    const shortcuts = (e: KeyboardEvent) => handleKey(e);
    window.addEventListener("keydown", shortcuts);
    return () => window.removeEventListener("keydown", shortcuts);
  }, []);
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
    reviewReply,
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
    folded,
    setFolded,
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
  click: (event: React.MouseEvent<HTMLButtonElement>) => void,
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
function contextAnchor(e: React.MouseEvent<HTMLElement>): Anchor {
  e.preventDefault();
  return e.clientX || e.clientY
    ? { left: e.clientX, top: e.clientY, bottom: e.clientY }
    : e.currentTarget;
}
function Sidebar() {
  const {
    serverName,
    phone,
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
    folded,
    setFolded: set,
    configure,
    reveal,
  } = useStudio();
  const count = inbox.alerts.length;
  return (
    <nav
      id="nav"
      className={"stack" + (side ? "" : " hidden")}
      aria-label={msg(t, "studio.projectsAndSessions")}
    >
      <div className="brand row">
        {logo}YiwoCode{spacer}
        <Tool
          icon="panel"
          label={msg(t, "studio.collapseSidebar")}
          onClick={toggle}
        />
      </div>
      {navButton(
        "edit",
        msg(t, "pane.newSession"),
        (e) =>
          !e.shiftKey && !phone && catalog.projects.length > 1
            ? menu("newProject", e.currentTarget)
            : start(),
        <kbd>{mac ? "⌥ N" : "Alt N"}</kbd>,
      )}
      {navButton(
        "search",
        msg(t, "inspector.search"),
        () => menu("search"),
        <kbd>{mac ? "⌘" : "Ctrl"} K</kbd>,
      )}
      {navButton(
        "inbox",
        msg(t, "actions.inbox"),
        () => menu("inbox"),
        count ? <span className="badge">{count}</span> : null,
      )}
      <div className="between section">
        <button
          className="g4"
          aria-label={msg(t, "studio.filterSessions")}
          onClick={(e) => menu("filter", e.currentTarget)}
        >
          {filter === "all"
            ? msg(t, "studio.projects")
            : msg(t, "studio.inProgress")}
          {down}
        </button>
        <button className="small" onClick={() => menu("add")}>
          <Icon name="plus" />
          {msg(t, "settings.addProject")}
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
                <div
                  className="row project"
                  onContextMenu={(e) =>
                    menu("project", contextAnchor(e), undefined, p)
                  }
                >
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
                    label={p.name + msg(t, "studio.projectOptions")}
                    onClick={(e) =>
                      menu("project", e.currentTarget, undefined, p)
                    }
                  />
                  <Tool
                    icon="plus"
                    label={
                      msg(t, "studio.newSessionIn") +
                      p.name +
                      msg(t, "studio.label")
                    }
                    onClick={(event) => start(p, event.shiftKey)}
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
                          onContextMenu={(e) =>
                            menu("session", contextAnchor(e), entry)
                          }
                          key={id}
                        >
                          <button
                            className="entry"
                            data-hint={entry.title + " · " + activity(entry, t)}
                            onClick={(e) => jump(id, e.shiftKey)}
                          >
                            <span
                              className={
                                "status " +
                                (mark ? "" : entry.unread ? "unread" : "idle")
                              }
                            >
                              <span
                                aria-label={activity(entry, t)}
                                title={activity(entry, t)}
                              >
                                {mark}
                              </span>
                            </span>
                            <span className="grow cut">
                              {entry.session.shared &&
                                msg(t, "studio.sharedReadOnly")}
                              {entry.title}
                              {draft && drafts.preview(id) && (
                                <small> · {drafts.preview(id)}</small>
                              )}
                            </span>
                            <small>
                              {id === second ? (
                                msg(t, "studio.side")
                              ) : draft ? (
                                msg(t, "studio.draft")
                              ) : entry.session.updatedAt ? (
                                <time
                                  dateTime={new Date(
                                    entry.session.updatedAt * 1000,
                                  ).toISOString()}
                                >
                                  {new Date(
                                    entry.session.updatedAt * 1000,
                                  ).toLocaleTimeString(region(t), {
                                    hour: "2-digit",
                                    minute: "2-digit",
                                  })}
                                </time>
                              ) : null}
                            </small>
                          </button>
                          <Tool
                            icon="more"
                            label={
                              msg(t, "studio.sessionActions") +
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
                    <button
                      className="mute small"
                      onClick={(event) => start(p, event.shiftKey)}
                    >
                      <Icon name="plus" />
                      {msg(t, "pane.newSession")}
                    </button>
                  ))}
              </section>
            );
          })
        ) : (
          <button className="border" onClick={() => menu("add")}>
            <Icon name="addfolder" />
            {msg(t, "studio.chooseProjectDirectory")}
          </button>
        )}
      </div>
      <footer>
        {navButton("archive", msg(t, "studio.archivedSessions"), () =>
          menu("archive"),
        )}
        {navButton("settings", msg(t, "settings.settings"), () => {
          reveal(false);
          configure("general");
        })}
        <button
          className="account"
          onClick={(e) => menu("account", e.currentTarget)}
        >
          <Avatar name={user.username} />
          <span className="cut grow strong">
            {user.username}
            <small>
              {!offline && <i className="dot" />}
              {serverName} ·{" "}
              {offline
                ? msg(t, "settings.offline")
                : msg(t, "settings.connected")}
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
          {msg(t, "studio.offlineReconnect")}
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
                    label={msg(t, "settings.toggleSidebar")}
                    onClick={toggle}
                  />
                  {d.serverName}
                  {spacer}
                  <Tool
                    icon="monitor"
                    label={msg(t, "studio.switchServer")}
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
                          ? msg(t, "studio.thisSessionIsNoLongerAvailable")
                          : msg(t, "studio.unableToVerifyThisSession")}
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
                        {msg(t, "studio.refreshAccess")}
                      </button>
                      <button
                        onClick={() => {
                          d.store("", "replace");
                          d.home();
                        }}
                      >
                        {msg(t, "studio.backToProjects")}
                      </button>
                    </>
                  ) : d.catalog.projects.length ? (
                    <>
                      <h2>{msg(t, "pane.newSession")}</h2>
                      <button className="primary" onClick={() => d.start()}>
                        <Icon name="edit" />
                        {msg(t, "studio.chooseProject")}
                      </button>
                    </>
                  ) : (
                    <>
                      <h2>{msg(t, "studio.openYourFirstProject")}</h2>
                      <p className="mute">
                        {msg(t, "studio.chooseAWorkingDirectoryOn") +
                          d.serverName +
                          msg(t, "studio.label2")}
                      </p>
                      <button
                        className="border"
                        onClick={() => d.configure("agents")}
                      >
                        <Icon name="terminal" />
                        {msg(t, "agents.setup")}
                      </button>
                      <button className="primary" onClick={() => menu("add")}>
                        <Icon name="addfolder" />
                        {msg(t, "settings.addProject")}
                      </button>
                      <button
                        className="mute"
                        onClick={() => d.configure("servers")}
                      >
                        {msg(t, "studio.manageServers")}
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
                  aria-label={msg(d.t, "studio.adjustWidth")}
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
  useEffect(() => {
    if (kind !== "search" && kind !== "split") return;
    const ctl = new AbortController();
    void readBranches(
      user,
      catalog.sessions.filter((s) => !s.shared).map((s) => s.workspaceId),
      ctl.signal,
    )
      .then(({ names }) => {
        if (!ctl.signal.aborted) d.named((old) => new Map([...old, ...names]));
      })
      .catch(() => {});
    return () => ctl.abort();
  }, [user, kind, catalog.sessions]);
  const [roots, paths] = useState(new Map<string, string>());
  useEffect(() => {
    if (kind !== "projects" && kind !== "newProject" && kind !== "project")
      return;
    const abort = new AbortController();
    const queue = (
      kind === "project"
        ? catalog.projects.filter((p) => p.id === project?.id)
        : catalog.projects
    ).values();
    async function load() {
      for (const p of queue) {
        if (abort.signal.aborted) return;
        try {
          const root = (await workspaces(user, p.id, abort.signal))[0]?.root;
          if (root && !abort.signal.aborted)
            paths((old) => new Map(old).set(p.id, root));
        } catch {
          /* One inaccessible project does not hide other choices. */
        }
      }
    }
    void Promise.all([load(), load(), load()]);
    return () => abort.abort();
  }, [catalog.projects, kind, user, project?.id]);
  function toggleTheme() {
    const next = {
      ...look.value,
      theme: document.documentElement.classList.contains("dark")
        ? "light"
        : "dark",
    };
    if (!look.save(next)) look.choose(next);
    close();
  }
  function accessLabel(e: Entry) {
    return e.session.shared
      ? msg(t, "studio.sharedReadOnly2")
      : e.session.activity === "archived" ||
          e.session.profileId === "rpi-history" ||
          !e.session.profileId
        ? msg(t, "inspector.readOnly")
        : "";
  }
  const options = entries.filter(
    (e) =>
      (matches(e, query, "all", d.branch) ||
        [
          activity(e, t),
          accessLabel(e),
          agentNames[e.session.profileId as keyof typeof agentNames],
        ].some((label) =>
          label?.toLowerCase().includes(query.trim().toLowerCase()),
        )) &&
      (kind !== "split" || e.session.id !== sid),
  );
  const active = entry ?? entries.find((e) => e.session.id === sid);
  const target =
    project ??
    active?.project ??
    (d.main && "project" in d.main ? d.main.project : undefined);
  const renaming =
    kind === "renameProject"
      ? target && {
          key: "p" + target.id,
          title: msg(t, "studio.projectName"),
          name: target.name,
        }
      : kind === "renameSession"
        ? active && {
            key: "s" + active.session.id,
            title: msg(t, "studio.sessionTitle"),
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
            {msg(t, "studio.displayNameForThisTabOnly")}
          </p>
          <div className="actions">
            <button type="button" onClick={close}>
              {msg(t, "actions.cancel")}
            </button>
            <button className="primary">{msg(t, "pane.save")}</button>
          </div>
        </form>
      </Popup>
    );
  if (kind === "add") return <Folders />;
  if (kind === "search" || kind === "split") {
    const split = kind === "split";
    const focused =
      (anchor instanceof HTMLElement
        ? anchor.closest<HTMLElement>("[data-pane]")?.dataset.pane
        : undefined) ?? sid;
    const pane = d.busy ? undefined : d.actions.get(focused);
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
        detail: [
          e.projectName,
          agentNames[e.session.profileId as keyof typeof agentNames] ??
            e.session.model,
          d.branch.get(e.session.workspaceId),
          activity(e, t),
          accessLabel(e),
        ]
          .filter(Boolean)
          .join(" · "),
        icon: "chat" as SymbolName,
        run: (side: boolean) => jump(e.session.id, split || side),
      })),
      ...(split
        ? []
        : [
            {
              label: msg(t, "pane.newSession"),
              detail: "Alt N",
              icon: "edit" as const,
              run: () => start(),
            },
            {
              label: msg(t, "settings.addProject"),
              detail: "",
              icon: "addfolder" as const,
              run: () => menu("add"),
            },
            action("inbox", msg(t, "actions.inbox"), () => menu("inbox")),
            ...(pane
              ? [
                  local(
                    "permissions",
                    "shield",
                    msg(t, "pane.sessionPermissions"),
                  ),
                ]
              : []),
            setting(
              "appearance",
              "sun",
              msg(t, "studio.appearanceAndThinkingDisplay"),
            ),
            ...(pane && focused
              ? [
                  local(
                    "context",
                    "gauge",
                    msg(t, "studio.runDetailsAndContext"),
                  ),
                  local(
                    "status",
                    "list",
                    msg(t, "studio.sessionCapabilitiesAndNativeCommands"),
                  ),
                  ...(pane.turn
                    ? [local("turn", "clock", msg(t, "pane.thisTurnOnly"))]
                    : []),
                ]
              : []),
            setting("general", "settings", msg(t, "studio.settings")),
            setting("servers", "monitor", msg(t, "studio.manageServers")),
            setting(
              "policy",
              "shield",
              msg(t, "studio.runPolicyConcurrencyAndApprovals"),
            ),
            setting("members", "user", msg(t, "settings.membersAndAudit")),
            setting(
              "agents",
              "terminal",
              msg(t, "studio.agentConfigurationAndDiscovery"),
            ),
            setting("shortcuts", "keyboard", msg(t, "settings.shortcuts")),
            action("moon", msg(t, "studio.toggleTheme"), toggleTheme),
            ...(d.main && !d.settings
              ? [
                  action(
                    "history",
                    msg(t, "studio.restoreNativeHistory"),
                    () => {
                      if (focused && focused === d.second) d.swap();
                      d.showPanel("history");
                    },
                  ),
                ]
              : []),
            ...catalog.projects.map((p) => ({
              label: p.name,
              detail: msg(t, "pane.newSession"),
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
        title={msg(t, "inspector.search")}
        close={close}
        keys={(e) => {
          if (
            !items.length ||
            !(e.target instanceof HTMLInputElement) ||
            e.target.id !== "query"
          )
            return;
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
            aria-label={msg(t, "inspector.search")}
            placeholder={
              split
                ? msg(t, "studio.chooseAParallelSession")
                : msg(t, "studio.searchSessionsProjectsOrActions")
            }
            value={query}
            onChange={(e) => {
              search(e.target.value);
              move(0);
            }}
          />
          <Tool icon="x" label={msg(t, "inspector.close")} onClick={close} />
        </div>
        <div className="results">
          {items.map((item, i) => (
            <Fragment key={i}>
              {!i && options.length > 0 && (
                <Section>{msg(t, "studio.sessions")}</Section>
              )}
              {i === options.length && (
                <Section>{msg(t, "studio.actions")}</Section>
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
            <div className="info">{msg(t, "studio.noMatchingSessions")}</div>
          )}
        </div>
        <div className="keys">
          {msg(t, "studio.selectOpen")}
          {!split && msg(t, "studio.shiftOpenAlongside")}Esc{" "}
          {msg(t, "actions.cancel")}
        </div>
      </Popup>
    );
  }
  if (kind === "inbox") return <Inbox />;
  if (kind === "archive") {
    const list = entries.filter((e) => e.session.activity === "archived");
    return (
      <Popup title={msg(t, "studio.archivedSessions")} close={close}>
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
          <div className="info">{msg(t, "studio.nothingHereYet")}</div>
        )}
      </Popup>
    );
  }
  return (
    <Popup
      title={msg(t, "studio.options")}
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
                ? msg(t, "studio.allProjects")
                : msg(t, "studio.activeAndWaitingOnly")
            }
            tail={tick(d.filter === v)}
            onClick={() => {
              d.filterBy(v);
              close();
            }}
          />
        ))}
      {(kind === "projects" || kind === "newProject") && (
        <>
          <Section>
            {kind === "projects"
              ? msg(t, "pane.switchProject")
              : msg(t, "studio.chooseProjectNewSession")}
          </Section>
          {catalog.projects.map((p) => (
            <Option
              key={p.id}
              icon="folder"
              label={p.name}
              detail={roots.get(p.id) ?? ""}
              tail={tick(target?.id === p.id)}
              onClick={() => {
                const prior = entries.find(
                  (e) =>
                    e.project?.id === p.id && e.session.activity !== "archived",
                );
                if (kind === "projects" && target?.id === p.id) close();
                else if (kind === "projects" && prior)
                  void jump(prior.session.id);
                else start(p);
              }}
            />
          ))}
          {rule}
          <Option
            icon="addfolder"
            label={msg(t, "settings.addProject")}
            onClick={() => menu("add")}
          />
        </>
      )}
      {kind === "account" && (
        <>
          <Section>
            {msg(t, "studio.currentServer")} · {location.origin}
          </Section>
          <Option
            icon="monitor"
            label={d.serverName}
            detail={location.origin}
            tail={tick(true)}
            onClick={close}
          />
          {returnOrigin() && (
            <Option
              icon="monitor"
              label={msg(t, "studio.returnTo") + " · " + returnOrigin()}
              onClick={() => connect(returnOrigin()!, t)}
            />
          )}
          {look.value.servers
            ?.filter(
              (item) =>
                item.url !== returnOrigin() &&
                destination(item.url, location.href) === item.url,
            )
            .map((item) => (
              <Option
                key={item.url}
                icon="monitor"
                label={item.name || item.url}
                detail={item.url}
                onClick={() => connect(item.url, t)}
              />
            ))}
          {rule}
          <Option
            icon="settings"
            label={msg(t, "studio.manageServers")}
            onClick={() => {
              close();
              d.configure("servers");
            }}
          />
          <Option
            icon="user"
            label={msg(t, "settings.accountAndDevices")}
            onClick={() => {
              close();
              d.configure("account");
            }}
          />
          <Option
            icon="moon"
            label={msg(t, "studio.toggleTheme")}
            onClick={toggleTheme}
          />
          {rule}
          <Option
            icon="terminal"
            label={msg(t, "agents.setup")}
            onClick={() => {
              close();
              d.configure("agents");
            }}
          />
          <Option
            icon="retry"
            label={msg(t, "studio.refreshProjects")}
            onClick={() => {
              void d.refresh();
              close();
            }}
          />
          <Option
            icon="settings"
            label={msg(t, "settings.settings")}
            onClick={() => {
              close();
              d.configure("general");
            }}
          />
          {languages
            .filter((item) => item.id !== t.language)
            .map((item) => (
              <Option
                key={item.id}
                icon="chat"
                label={item.name}
                onClick={() => {
                  const next = { ...look.value, language: item.id };
                  if (!look.save(next)) look.choose(next);
                  close();
                }}
              />
            ))}
          {rule}
          <Option
            icon="back"
            label={msg(t, "settings.signOut")}
            onClick={() => {
              close();
              d.logout();
            }}
          />
        </>
      )}
      {kind === "project" && target && (
        <>
          <Section>{roots.get(target.id) ?? target.name}</Section>
          <Option
            icon="edit"
            label={msg(t, "pane.newSession")}
            onClick={() => start(target)}
          />
          <Option
            icon="history"
            label={msg(t, "studio.discoverNativeHistory")}
            onClick={() => {
              start(target);
              d.showPanel("history");
            }}
          />
          <Option
            icon="folder"
            label={msg(t, "studio.renameProject")}
            onClick={() => menu("renameProject", null, undefined, target)}
          />
          <Option
            icon="settings"
            label={msg(t, "studio.manageProjectsAndDirectories")}
            onClick={() => {
              close();
              d.configure("projects");
            }}
          />
          <Option
            icon="branch"
            label={msg(t, "inspector.branchesAndWorktrees")}
            onClick={() => {
              start(target);
              d.showPanel("trees");
            }}
          />
        </>
      )}
      {kind === "session" && active && (
        <SessionMenu key={active.session.id} entry={active} />
      )}
    </Popup>
  );
}
function SessionMenu({ entry }: { entry: Entry }) {
  const d = useStudio(),
    { t, jump, sid, pins, pin, close } = d,
    id = entry.session.id;
  const [pending, wait] = useState(false);
  const [readers, showReaders] = useState<number>();
  useEffect(() => {
    if (entry.session.shared) return;
    const ctl = new AbortController();
    void viewers(d.user, id, ctl.signal)
      .then((list) => {
        if (!ctl.signal.aborted) showReaders(list.members.length);
      })
      .catch(() => {
        if (!ctl.signal.aborted) showReaders(undefined);
      });
    return () => ctl.abort();
  }, [d.user, id, entry.session.shared]);
  const pinned = pins.includes(id);
  async function archive() {
    wait(true);
    try {
      const room = await snapshot(d.user, id);
      if (room.active || room.handoff) {
        toast(msg(t, "studio.finishTheActiveOperationFirst"));
        return;
      }
      if (
        room.archived &&
        room.native?.provider === "acp" &&
        !window.confirm(msg(t, "studio.verifyTheACPSessionBeforeReopening"))
      )
        return;
      await changeSession(d.user, room, {
        action: room.archived ? "reopen" : "archive",
      });
      await d.refresh();
      close();
      if (sid === id) {
        const next = room.archived
          ? id
          : d.entries.find(
              (e) => e.session.id !== id && e.session.activity !== "archived",
            )?.session.id;
        if (next) await jump(next);
        else d.start(entry.project);
      } else if (d.second === id) d.pair(undefined);
    } catch {
      toast(msg(t, "studio.checkSessionAccessAndRefresh"));
    } finally {
      wait(false);
    }
  }
  return (
    <>
      <Section>{entry.title}</Section>
      <Option
        icon="edit"
        label={msg(t, "studio.rename")}
        onClick={() => d.menu("renameSession", null, entry)}
      />
      <Option
        icon="pin"
        label={pinned ? msg(t, "studio.unpin") : msg(t, "studio.pinSession")}
        onClick={() => {
          pin(pinned ? pins.filter((i) => i !== id) : [...pins, id]);
          close();
        }}
      />
      <Option
        icon="split"
        label={
          sid === id
            ? msg(t, "studio.openAnotherSessionAlongside")
            : msg(t, "studio.openAlongside")
        }
        onClick={() => (sid === id ? d.menu("split") : jump(id, true))}
      />
      {entry.project && (
        <Option
          icon="plus"
          label={msg(t, "studio.newSessionInThisProject")}
          onClick={() => d.start(entry.project)}
        />
      )}
      <Option
        icon="copy"
        label={msg(t, "studio.copyLink")}
        onClick={() => {
          void copyText(
            location.origin + location.pathname + "#session/" + id,
            t,
          );
          close();
        }}
      />
      {!entry.session.shared && (
        <>
          <Option
            icon="user"
            label={<span>{msg(t, "inspector.sharingAndPermissions")}</span>}
            detail={
              readers === undefined
                ? msg(t, "studio.checkAccess")
                : readers
                  ? msg(t, "inspector.sharedWith", { count: readers })
                  : msg(t, "studio.private")
            }
            onClick={async () => {
              if (sid !== id) await jump(id);
              d.showPanel("sharing");
            }}
          />
          {entry.project && (
            <Option
              icon="history"
              label={msg(t, "studio.restoreNativeHistory")}
              onClick={() => {
                d.start(entry.project);
                d.showPanel("history");
              }}
            />
          )}
          {rule}
          <Option
            disabled={
              pending ||
              !!phase(entry.session.activity) ||
              entry.session.activity === "unknown"
            }
            icon="archive"
            label={
              entry.session.activity === "archived"
                ? msg(t, "pane.reopen")
                : msg(t, "studio.archive")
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
            ? msg(t, "studio.permissionDeniedChooseAnotherDirectory")
            : msg(t, "studio.checkThePathUnderTheServerProject"),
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
    <Popup title={msg(t, "settings.addProject")} close={close} busy={busy}>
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
          aria-label={msg(t, "inspector.projectDirectory")}
          id="path"
          className="field"
          value={path}
          placeholder={msg(t, "studio.searchOrEnterARelativePath")}
          onChange={(e) => {
            typed.current++;
            edit(e.target.value);
            fail("");
          }}
        />
        <details>
          <summary className="small mute">
            {msg(t, "studio.projectName")} ·{" "}
            {alias.trim() || next.split("/").at(-1) || location.host}
          </summary>
          <input
            className="field"
            value={alias}
            aria-label={msg(t, "studio.projectName")}
            onChange={(e) => rename(e.target.value)}
            placeholder={next.split("/").at(-1)}
          />
        </details>
        <div id="error" className="red small" role="alert">
          {error}
        </div>
        <Section>{msg(t, "studio.chooseADirectoryToStartASession")}</Section>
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
                label={msg(t, "studio.browse") + r.name}
                onClick={() => visit(r.path)}
              />
            </div>
          ))}
          {busy ? (
            <i className="spin" />
          ) : (
            !rows.length && (
              <div className="info">
                {msg(t, "studio.pressEnterToUseThePathAbove")}
              </div>
            )
          )}
        </div>
        <div className="actions">
          <button type="button" onClick={close} disabled={busy}>
            {msg(t, "actions.cancel")}
          </button>
          <button className="primary" disabled={!next || busy}>
            {first
              ? msg(t, "studio.open") + first.name
              : msg(t, "studio.openDirectory")}
          </button>
        </div>
      </form>
    </Popup>
  );
}
