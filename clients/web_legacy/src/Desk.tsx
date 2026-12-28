import { Panes, UnreadCount } from "./Workbench";
import { Sidebar } from "./Navigator";
import { navigation } from "./navigation";
import { createPortal } from "react-dom";
import { Worktrees } from "./Worktrees";
import { NativeSetup } from "./NativeSetup";
import { Projects } from "./Projects";
import { displayName } from "./administration";
import { AdministrationPanel } from "./AdministrationPanel";
import { Inbox } from "./Inbox";
import { GitControls } from "./GitControls";
import { FileReview } from "./FileReview";
import { RegisterProject } from "./RegisterProject";
import { associate, histories, type Histories } from "./history";
import { HistoryList } from "./Histories";
import { Profiles } from "./ProfileEditor";
import { catalog, saveProfile, type Catalog } from "./profiles";
import { Room } from "./Room";
import { Drafts } from "./drafts";
import { reviewRoute } from "./reviewRoute";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { id, type Identity, Failure, IdentityChanged, current } from "./api";
import {
  library,
  workspaces,
  create,
  snapshot,
  type Library,
  type Snapshot,
} from "./sessions";

type Props = {
  links: HTMLDivElement | null;
  expired: () => void;
  user: Identity;
  t: Copy;
  busy: boolean;
};
type View =
  | {
      catalog: Library;
      registered?: string;
      spaces?: Catalog["spaces"];
      adding?: boolean;
      returnTo?: string | undefined;
      revoked?: boolean;
      project?: string;
      selected?: string;
      picking?: boolean;
      entries?: Histories;
      options?: Catalog;
      action?: "saved" | "probed";
    }
  | { room: Snapshot; openedFromAlert?: number; request?: boolean };

function slot(user: Identity) {
  return "yiwo.session." + user.serverId + "." + user.deviceId;
}
export function remember(user: Identity, sid?: string) {
  try {
    if (sid) sessionStorage.setItem(slot(user), sid);
    else sessionStorage.removeItem(slot(user));
  } catch {
    /* Storage is optional. */
  }
}
function previous(user: Identity) {
  try {
    if (
      performance.getEntriesByType("navigation")[0]?.toJSON().type === "reload"
    ) {
      return id(sessionStorage.getItem(slot(user)));
    }
  } catch {
    /* Discard missing or invalid hints. */
  }
}

function NewSession({
  options,
  t,
  submit,
}: {
  options: Catalog;
  t: Copy;
  submit: (space: string, profile: Catalog["profiles"][number]) => void;
}) {
  const [space, setSpace] = useState("");
  const [profile, setProfile] = useState("");
  const selected = options.profiles.find((p) => p.id === profile);
  // Offline sessions and synthetic history imports are default-only.
  const fixtureSpaces = options.spaces.filter((s) => !s.branch);
  if (!fixtureSpaces.some((s) => s.execute))
    return <p>{t("Read-only project", "项目仅可读取")}</p>;
  return (
    <>
      <label>
        {t("Workspace", "工作区")}
        <select value={space} onChange={(e) => setSpace(e.target.value)}>
          <option value="">{t("Choose a workspace", "选择工作区")}</option>
          {fixtureSpaces.map((w) => (
            <option value={w.id} key={w.id} disabled={!w.execute}>
              {w.id}
              {!w.execute && t(" · read only", " · 只读")}
            </option>
          ))}
        </select>
      </label>
      <label>
        {t("Profile and model", "配置与模型")}
        <select value={profile} onChange={(e) => setProfile(e.target.value)}>
          <option value="">{t("Choose a profile", "选择配置")}</option>
          {options.profiles.map((p) => (
            <option key={p.id} value={p.id} disabled={!p.model}>
              {p.name && p.name + " · "}
              {p.id} · {p.model ?? t("Unavailable", "不可用")}
            </option>
          ))}
        </select>
      </label>
      {options.profiles
        .filter((p) => p.remedy)
        .map((p) => (
          <p key={p.id}>
            {p.id} · {p.remedy} —{" "}
            {t("Contact your host administrator.", "请联系主机管理员。")}
          </p>
        ))}
      {!options.profiles.length && (
        <p>
          {t(
            "No permitted profiles. Contact your administrator.",
            "没有可用配置，请联系管理员。",
          )}
        </p>
      )}
      <button
        className="primary"
        disabled={!space || !selected?.model}
        onClick={() => selected && submit(space, selected)}
      >
        {t("Create private session", "创建私有会话")}
      </button>
    </>
  );
}

export function Desk(props: Props) {
  const [unread, showUnread] = useState("");
  return (
    <UnreadCount.Provider value={unread}>
      <Workspace {...props} badge={showUnread} />
    </UnreadCount.Provider>
  );
}

function Workspace({
  links,
  user,
  t,
  busy,
  expired,
  badge,
}: Props & { badge: (count: string) => void }) {
  const [catalogCollapsed, collapseCatalog] = useState(false);
  const [view, setView] = useState<View>();
  const [unavailableDirectory, setUnavailableDirectory] = useState(false);
  const [managing, setManaging] = useState<boolean | "history">(false);
  const [searching, search] = useState(false);
  const restoreSessions = useRef(false);
  const restoreAdd = useRef(false);
  const [pending, setPending] = useState(true);
  const [failed, setFailed] = useState<
    false | "conflict" | "error" | "restricted"
  >(false);
  const generation = useRef(0);
  const [drafts] = useState(() => new Drafts(user));
  const [seen] = useState(() => new Map<string, number>());
  const [hash, setHash] = useState(location.hash);
  const active = useRef<string | undefined>(undefined);
  const retain = useCallback(
    (items: Library["sessions"]) => {
      const visible = new Set(items.map((item) => item.id));
      drafts.retain(
        new Set(items.filter((item) => !item.shared).map((item) => item.id)),
      );
      for (const sid of seen.keys()) if (!visible.has(sid)) seen.delete(sid);
    },
    [drafts, seen],
  );
  const panel = useRef<HTMLDivElement>(null);
  function clearIdentity() {
    generation.current++;
    remember(user);
    drafts.clear();
    expired();
  }
  async function peerDenied(error: unknown, sid: string) {
    if (
      error instanceof IdentityChanged ||
      (error instanceof Failure && error.status === 401)
    ) {
      clearIdentity();
      return;
    }
    if (!(error instanceof Failure && [403, 404].includes(error.status)))
      return;
    const ticket = generation.current;
    drafts.delete(sid);
    seen.delete(sid);
    try {
      await current(user);
      const fresh = await library(user);
      if (ticket === generation.current) retain(fresh.sessions);
    } catch (reason) {
      if (
        ticket === generation.current &&
        (reason instanceof IdentityChanged ||
          (reason instanceof Failure && [401, 403].includes(reason.status)))
      )
        clearIdentity();
    }
  }
  async function show(load: () => Promise<View>, target?: string) {
    const ticket = ++generation.current;
    active.current = undefined;
    setPending(true);
    setFailed(false);
    try {
      const next = await load();
      if (ticket !== generation.current) return;
      if ("room" in next && next.room.native) {
        const { sid } = next.room;
        active.current = sid;
        const target = "#session/" + sid;
        if (
          location.hash !== target &&
          (next.openedFromAlert || reviewRoute(location.hash)?.sid !== sid)
        )
          history.pushState(null, "", target);
        setHash(location.hash);
      } else if (("room" in next || next.revoked) && location.hash)
        history.replaceState(null, "", location.pathname);
      setView(next);
      remember(user, "room" in next ? next.room.sid : undefined);
    } catch (error) {
      if (ticket !== generation.current) return;
      setView(undefined);
      if (
        error instanceof IdentityChanged ||
        (error instanceof Failure && error.status === 401)
      ) {
        clearIdentity();
        return;
      }
      remember(user);
      if (
        error instanceof Failure &&
        (error.status === 403 || (target && error.status === 404))
      ) {
        if (target) {
          drafts.delete(target);
          seen.delete(target);
        }
        try {
          await current(user);
          if (ticket !== generation.current) return;
          if (target) {
            // Purge inaccessible siblings before a later grant can revive them.
            const fresh = await library(user);
            if (ticket !== generation.current) return;
            retain(fresh.sessions);
            if (location.hash)
              history.replaceState(null, "", location.pathname);
            setFailed("restricted");
            return;
          }
        } catch (reason) {
          if (ticket !== generation.current) return;
          if (
            reason instanceof IdentityChanged ||
            (reason instanceof Failure && [401, 403].includes(reason.status))
          )
            clearIdentity();
          else setFailed("error");
          return;
        }
      }
      setFailed(
        error instanceof Failure && error.status === 409 ? "conflict" : "error",
      );
    } finally {
      if (ticket === generation.current) setPending(false);
    }
  }
  function home() {
    if (location.hash) history.pushState(null, "", location.pathname);
    void show(async () => ({ catalog: await library(user) }));
  }
  const open = (sid: string) =>
    show(async () => ({ room: await snapshot(user, sid) }), sid);
  function navigate(event?: HashChangeEvent) {
    const sid =
      /^#session\/([0-9a-f]{32})$/.exec(location.hash)?.[1] ??
      reviewRoute(location.hash)?.sid;
    // File, review and chat history share one live session and composer.
    if (sid && sid === active.current) {
      setHash(location.hash);
      return;
    }
    const route =
      /^#project\/([0-9a-f]{32})(?:\/(new|worktrees)\/([0-9a-f]{32}))?$/.exec(
        location.hash,
      );
    const project = route?.[1];
    const previous = event && new URL(event.oldURL).hash;
    setView(undefined);
    if (sid) {
      void open(sid);
      return;
    }
    void show(async () => {
      const fresh = await library(user);
      if (!project) return { catalog: fresh };
      if (!fresh.projects.some((item) => item.id === project))
        return { catalog: fresh, revoked: true };
      return {
        catalog: fresh,
        project,
        ...(route?.[3] && {
          selected: route[3],
          picking: route[2] === "worktrees",
          returnTo: previous?.startsWith("#session/") ? previous : undefined,
        }),
        spaces: await workspaces(user, project),
      };
    });
  }
  useEffect(() => {
    const sid = previous(user);
    if (sid && !location.hash) void open(sid);
    else navigate();
    window.addEventListener("hashchange", navigate);
    return () => {
      generation.current++;
      window.removeEventListener("hashchange", navigate);
    };
  }, [user.deviceId]);
  useEffect(() => {
    if (!pending) {
      if (view && ("room" in view ? view.room.native : view.picking)) return;
      if (restoreSessions.current && sessions.current) {
        restoreSessions.current = false;
        sessions.current.focus();
        return;
      }
      const host = panel.current;
      const projectSearch = host?.querySelector<HTMLInputElement>(
        '.project-list input[type="search"]',
      );
      if (projectSearch) {
        projectSearch.focus();
        return;
      }
      const target = restoreAdd.current
        ? "[data-add-project]"
        : "[data-after-save]";
      restoreAdd.current = false;
      const targetElement = host?.querySelector<HTMLElement>(target);
      if (targetElement && !targetElement.closest(".registered"))
        targetElement.focus();
      else {
        (targetElement ?? host)?.focus({ preventScroll: true });
        window.scrollTo(0, 0);
      }
    }
  }, [pending, view && "room" in view ? view.room.sid : undefined]);
  // Only a completed authorized listing can retire drafts across sessions.
  useEffect(() => {
    if (view && "catalog" in view) retain(view.catalog.sessions);
  }, [retain, view]);
  useEffect(() => {
    if (busy || pending || !view || !("catalog" in view)) return;
    function shortcut(event: KeyboardEvent) {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229 ||
        event.repeat ||
        event.shiftKey ||
        document.querySelector("dialog[open]")
      )
        return;
      const key = event.key.toLowerCase();
      const control = event.ctrlKey || event.metaKey;
      const selector =
        control && !event.altKey && key === "k"
          ? ".catalog-search"
          : !control && event.altKey && key === "n"
            ? ".new-chat"
            : undefined;
      if (!selector) return;
      const action = document.querySelector<HTMLElement>(
        ".desk > .session-nav " + selector,
      );
      if (action) {
        event.preventDefault();
        action.click();
      }
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, [busy, pending, view]);
  // Check visibility even when a shared project has no shared sessions.
  useEffect(() => {
    if (pending || !view || !("catalog" in view)) return;
    const ticket = generation.current;
    let live = true;
    const timer = window.setTimeout(
      async () => {
        try {
          const fresh = await library(user);
          if (!live || ticket !== generation.current) return;
          const current = view.project;
          if (current) {
            const target = fresh.projects.find((item) => item.id === current);
            if (!target) {
              history.replaceState(null, "", location.pathname);
              setView({ catalog: fresh, revoked: true });
              return;
            }
            const spaces = await workspaces(user, current);
            if (!live || ticket !== generation.current) return;
            if (
              JSON.stringify(spaces) !==
              JSON.stringify(view.spaces ?? view.options?.spaces)
            ) {
              const updated = { ...view, catalog: fresh, spaces };
              delete updated.options;
              delete updated.entries;
              setView(updated);
              return;
            }
          }
          setView({ ...view, catalog: fresh });
        } catch (error) {
          if (live && ticket === generation.current)
            void show(() => Promise.reject(error));
        }
      },
      view.project ||
        view.adding ||
        searching ||
        view.catalog.sessions.some((item) => item.shared)
        ? 2000
        : 6000,
    );
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [view, user, pending, searching]);
  const target =
    view && "catalog" in view
      ? view.catalog.projects.find((item) => item.id === view.project)
      : undefined;
  const spaces =
    view && "catalog" in view
      ? (view.spaces ?? view.options?.spaces)
      : undefined;
  const selected = view && "catalog" in view ? view.selected : undefined;
  const chosen = spaces?.find(
    (space) => space.id === (selected ?? target?.workspaceId),
  );
  const denied = (error: unknown) => void show(() => Promise.reject(error));
  function nativeDenied(error: unknown) {
    if (
      !target ||
      error instanceof IdentityChanged ||
      !(error instanceof Failure) ||
      ![403, 404].includes(error.status)
    )
      return denied(error);
    // Drop the previous projection immediately. Reconcile a downgrade using
    // reads only. Never retry the selection or save that was refused.
    setView(undefined);
    void show(async () => {
      await current(user);
      const catalog = await library(user);
      if (catalog.projects.some((item) => item.id === target.id)) {
        const spaces = await workspaces(user, target.id);
        const space = spaces.find(
          (item) => item.id === (selected ?? target.workspaceId),
        );
        if (!space || !space.execute)
          return {
            catalog,
            project: target.id,
            spaces,
            ...(selected && { selected }),
          };
      }
      return { catalog, revoked: true };
    });
  }
  const sessions = useRef<HTMLHeadingElement>(null);
  const refresh = (
    <button onClick={home}>{t("Refresh projects", "刷新项目")}</button>
  );
  return (
    <section
      className="desk"
      aria-busy={pending}
      data-catalog={!!view && "catalog" in view}
    >
      {view && "catalog" in view && (
        <Sidebar
          user={user}
          catalog={view.catalog}
          entries={navigation(view.catalog, seen)}
          current={undefined}
          t={t}
          collapsed={catalogCollapsed}
          add={() => {
            if (!view.adding)
              void show(async () => ({
                catalog: await library(user),
                adding: true,
              }));
          }}
          switcher={() => {
            search(true);
            home();
          }}
        />
      )}
      {links &&
        createPortal(
          <fieldset disabled={busy || pending}>
            <button
              id="site-projects"
              onClick={home}
              className={view && "catalog" in view ? "current" : ""}
            >
              {t("Projects", "项目")}
            </button>
            <button
              className={view && "room" in view ? "current" : ""}
              onClick={() => {
                if (view && "room" in view && view.room.native)
                  document
                    .querySelector<HTMLButtonElement>(".session-switch button")
                    ?.click();
                else if (
                  view &&
                  "catalog" in view &&
                  !view.adding &&
                  !view.picking
                )
                  sessions.current?.focus();
                else {
                  home();
                  restoreSessions.current = true;
                }
              }}
            >
              {t("Sessions", "会话")}
            </button>
            <AdministrationPanel user={user} t={t} expired={clearIdentity} />
            <Inbox
              badge={badge}
              expired={clearIdentity}
              user={user}
              t={t}
              open={(room, request) =>
                void show(
                  async () => ({
                    room,
                    request,
                    openedFromAlert: generation.current,
                  }),
                  room.sid,
                )
              }
            />
          </fieldset>,
          links,
        )}
      <fieldset disabled={busy || pending}>
        {view && "catalog" in view && (
          <div className="crumb">
            <button
              className="catalog-toggle"
              aria-label={
                catalogCollapsed
                  ? t("Expand sidebar", "展开侧栏")
                  : t("Collapse sidebar", "收起侧栏")
              }
              onClick={() => collapseCatalog(!catalogCollapsed)}
            >
              ☰
            </button>
            {target ? (
              <>
                <button onClick={home}>{t("Projects", "项目")}</button> ›{" "}
                <bdi>{displayName(target.name)}</bdi> ›{" "}
                <strong>
                  {view.picking
                    ? t("Worktrees and branches", "工作树与分支")
                    : managing === "history"
                      ? t("Restore native history", "恢复原生历史")
                      : managing
                        ? t("Agent and model", "Agent 与模型")
                        : t("New session", "新建会话")}
                </strong>
              </>
            ) : (
              <strong>
                {view.adding
                  ? unavailableDirectory
                    ? t("Directory unavailable", "目录不可用")
                    : t("Register project", "登记项目")
                  : view.catalog.projects.length
                    ? t("Projects", "项目")
                    : t("Add your first project", "添加第一个项目")}
              </strong>
            )}
            <span>● {t("Connected", "已连接")}</span>
          </div>
        )}
        <div tabIndex={-1} ref={panel}>
          {failed === "restricted" ? (
            <>
              <div className="crumb">
                <strong>{t("Access changed", "权限已变化")}</strong>
                <span>● {t("Connected", "已连接")}</span>
              </div>
              <section className="setup restricted">
                <span className="mark" aria-hidden="true">
                  <svg
                    viewBox="0 0 24 24"
                    width="24"
                    height="24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.8"
                    strokeLinejoin="round"
                    strokeLinecap="round"
                  >
                    <path d="M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 15v2" />
                  </svg>
                </span>
                <h2>
                  {t("This session is no longer available", "此会话已无法访问")}
                </h2>
                <p role="alert">
                  {t(
                    "Access changed. The session and its drafts have been removed from this view.",
                    "权限已变化，相关内容和草稿已从当前视图移除。",
                  )}
                </p>
                <div className="notice">
                  {t(
                    "Your device is still online. You can continue in other authorized projects.",
                    "当前设备仍在线。你可以继续使用其他已授权项目。",
                  )}
                </div>
                <div className="foot">
                  <button
                    onClick={() =>
                      void show(async () => {
                        await current(user);
                        return { catalog: await library(user) };
                      })
                    }
                  >
                    {t("Refresh access", "刷新权限")}
                  </button>
                  <button className="primary" onClick={home}>
                    {t("Back to available projects", "返回可用项目")}
                  </button>
                </div>
              </section>
            </>
          ) : (
            failed && (
              <>
                <p role="alert">
                  {failed === "conflict"
                    ? t(
                        "Conflict. Check the current state and any external use before retrying.",
                        "发生冲突。请先核对当前状态和外部占用情况。",
                      )
                    : t(
                        "Unable to confirm access or result. Refresh before trying again.",
                        "无法确认权限或结果。请刷新后再试。",
                      )}
                </p>
                {refresh}
              </>
            )
          )}
          {pending && <p role="status">{t("Loading…", "正在加载…")}</p>}
          {view &&
            ("room" in view ? (
              <Panes
                key={view.room.sid}
                user={user}
                room={view.room}
                t={t}
                denied={peerDenied}
                render={(room, secondary, close, peerHash) => (
                  <>
                    {!view.room.native && (
                      <>
                        <button onClick={home}>
                          {t("Back to projects", "返回项目")}
                        </button>
                        <code data-testid="session-id">{view.room.sid}</code>
                      </>
                    )}
                    <Room
                      fromAlert={!secondary && !!view.request}
                      key={JSON.stringify([
                        user.serverId,
                        user.deviceId,
                        room.sid,
                        room.bindingId,
                        view.openedFromAlert,
                      ])}
                      drafts={drafts}
                      hash={secondary ? peerHash : hash}
                      seen={seen}
                      retain={retain}
                      home={home}
                      add={() => {
                        const returnTo = hash;
                        history.pushState(null, "", location.pathname);
                        void show(async () => ({
                          catalog: await library(user),
                          returnTo,
                          adding: true,
                        }));
                      }}
                      user={user}
                      room={room}
                      t={t}
                      denied={(error) =>
                        secondary
                          ? (close(), void peerDenied(error, room.sid))
                          : void show(() => Promise.reject(error), room.sid)
                      }
                    />
                  </>
                )}
              />
            ) : view.adding ? (
              <RegisterProject
                unavailable={setUnavailableDirectory}
                t={t}
                user={user}
                denied={denied}
                cancel={() => {
                  if (view.returnTo) {
                    history.back();
                    return;
                  }
                  restoreAdd.current = true;
                  home();
                }}
                registered={(result) => {
                  if (view.returnTo)
                    history.replaceState(
                      null,
                      "",
                      "#project/" + result.project,
                    );
                  else
                    history.pushState(null, "", "#project/" + result.project);
                  void show(async () => ({
                    ...result,
                    returnTo: view.returnTo,
                    spaces: await workspaces(user, result.project),
                  }));
                }}
              />
            ) : (
              <>
                <div className="project-stage">
                  {view.revoked && (
                    <p role="alert">
                      {t(
                        "Project access changed. Choose an available project.",
                        "项目权限已变更，请选择获准项目。",
                      )}
                    </p>
                  )}
                  {view.registered && (
                    <div
                      role="status"
                      tabIndex={-1}
                      className="registered"
                      data-after-save
                    >
                      {t("Project registered", "项目已登记")}
                      {view.returnTo && (
                        <a
                          className="return-session"
                          href={view.returnTo}
                          rel="noopener"
                        >
                          {t("Return to session", "返回会话")}
                        </a>
                      )}
                      <details>
                        <summary>
                          {t("Default workspace", "默认工作区")}
                        </summary>
                        <code data-testid="registered-workspace">
                          {view.registered}
                        </code>
                      </details>
                    </div>
                  )}
                  {target && spaces && view.picking && selected ? (
                    <Worktrees
                      key={target.id}
                      user={user}
                      project={target}
                      sessions={view.catalog.sessions}
                      spaces={spaces}
                      initial={selected}
                      t={t}
                      cancel={() => {
                        if (view.returnTo) history.back();
                        else location.hash = "#project/" + target.id;
                      }}
                      refresh={() =>
                        void show(async () => ({
                          ...view,
                          catalog: await library(user),
                          spaces: await workspaces(user, target.id),
                        }))
                      }
                    />
                  ) : target && selected && !chosen ? (
                    <section className="setup">
                      <h2>{t("Worktree unavailable", "工作树不可用")}</h2>
                      <p role="alert">
                        {t(
                          "This worktree was removed or access changed. Choose an available worktree.",
                          "工作树已移除或权限已变更。请选择可用工作树。",
                        )}
                      </p>
                      <button
                        onClick={() => {
                          location.hash =
                            "#project/" + target.id + "/worktrees/" + selected;
                        }}
                      >
                        {t("Choose worktree", "选择工作树")}
                      </button>
                    </section>
                  ) : target && chosen?.execute ? (
                    <NativeSetup
                      managing={setManaging}
                      allowCreate={!view.options}
                      key={chosen.id}
                      target={{
                        ...target,
                        workspaceId: chosen.id,
                        managed: !!chosen.branch,
                      }}
                      branch={chosen.branch}
                      overlap={
                        chosen.overlap ||
                        chosen.busy ||
                        view.catalog.sessions.some(
                          (s) => s.workspaceId === chosen.id && !s.shared,
                        )
                      }
                      t={t}
                      user={user}
                      cancel={() => {
                        if (selected)
                          location.hash =
                            "#project/" + target.id + "/worktrees/" + selected;
                        else home();
                      }}
                      checkSessions={() => {
                        restoreSessions.current = true;
                        home();
                      }}
                      denied={nativeDenied}
                      opened={(room) => void show(async () => ({ room }))}
                    />
                  ) : (
                    target && (
                      <div className="setup">
                        <h2>{t("Read-only project", "项目仅可读取")}</h2>
                        <p>
                          {t(
                            "Ask the project owner for execution access to select a profile.",
                            "请联系项目所有者授予执行权限后再选择配置。",
                          )}
                        </p>
                        <div className="actions">
                          <button onClick={home}>
                            {t("Back to projects", "返回项目")}
                          </button>
                          <button onClick={() => navigate()}>
                            {t("Check access", "核对权限")}
                          </button>
                        </div>
                      </div>
                    )
                  )}
                  {!target && (
                    <Projects
                      projects={view.catalog.projects}
                      t={t}
                      searching={searching}
                      search={search}
                      refresh={home}
                      add={() => {
                        search(false);
                        void show(async () => ({
                          catalog: view.catalog,
                          adding: true,
                        }));
                      }}
                    />
                  )}
                </div>
                <div className="catalog" hidden={view.picking}>
                  <div>
                    {target && spaces?.some((space) => space.execute) && (
                      <button onClick={home}>
                        {t("Back to projects", "返回项目")}
                      </button>
                    )}
                    {target && <h3>{displayName(target.name)}</h3>}
                    {target &&
                      chosen &&
                      !chosen.branch &&
                      !view.options &&
                      spaces?.some((s) => s.execute) && (
                        <button
                          onClick={() =>
                            void show(async () => ({
                              catalog: view.catalog,
                              project: target.id,
                              options: await catalog(user, target.id),
                            }))
                          }
                        >
                          {t("Offline fixtures", "离线测试样例")}
                        </button>
                      )}
                    {target && chosen && (
                      <>
                        {chosen.branch && (
                          <p>
                            {t("Worktree", "工作树")} ·{" "}
                            <bdi>{chosen.branch}</bdi>
                          </p>
                        )}
                        <FileReview
                          key={"files-" + chosen.id}
                          user={user}
                          target={{
                            project: target.id,
                            workspace: chosen.id,
                          }}
                          t={t}
                        />
                        {chosen.branch ? (
                          <small>
                            {t(
                              "Open Changes in a session on this worktree to stage and commit. Its registered branch stays fixed.",
                              "在此工作树的会话中打开“变更”即可暂存和提交。工作树固定使用登记分支。",
                            )}
                          </small>
                        ) : (
                          chosen.gitWrite && (
                            <GitControls
                              key={"git-" + chosen.id}
                              user={user}
                              project={target.id}
                              workspace={chosen.id}
                              t={t}
                            />
                          )
                        )}
                      </>
                    )}
                    {view.options && view.project && (
                      <NewSession
                        key={
                          view.project +
                          ":" +
                          view.options.profiles
                            .map((p) => p.id + "@" + p.revision)
                            .join(",")
                        }
                        t={t}
                        options={view.options}
                        submit={(space, profile) =>
                          show(async () => ({
                            room: await snapshot(
                              user,
                              await create(user, space, profile),
                            ),
                          }))
                        }
                      />
                    )}
                  </div>
                  <div>
                    <h3 ref={sessions} tabIndex={-1}>
                      {t("Sessions", "会话")}
                    </h3>
                    {!view.catalog.sessions.length && (
                      <p>{t("No sessions", "暂无会话")}</p>
                    )}
                    {view.catalog.sessions.map((item) => (
                      <button key={item.id} onClick={() => open(item.id)}>
                        {item.title} · {item.id.slice(0, 10)}
                        <small>
                          {item.shared && t("View only · ", "仅可查看 · ")}
                          {item.profileId} · {item.model}
                        </small>
                      </button>
                    ))}
                    {refresh}
                  </div>
                  {view.project && view.options?.diagnostics && (
                    <HistoryList
                      key={"histories-" + view.project}
                      t={t}
                      entries={view.entries}
                      spaces={view.options.spaces.filter((s) => !s.branch)}
                      discover={() => {
                        const project = view.project;
                        if (!project) return;
                        void show(async () => ({
                          catalog: await library(user),
                          project,
                          options: await catalog(user, project),
                          entries: await histories(user, project),
                        }));
                      }}
                      submit={(target, entry) => {
                        const project = view.project;
                        if (!project) return;
                        void show(async () => ({
                          room: await snapshot(
                            user,
                            await associate(user, project, target, entry),
                          ),
                        }));
                      }}
                    />
                  )}
                  {view.options && view.project && (
                    <Profiles
                      key={view.project}
                      t={t}
                      options={view.options}
                      action={view.action}
                      reload={(change) => {
                        const project = view.project;
                        if (!project) return;
                        void show(async () => {
                          if (change) await saveProfile(user, project, change);
                          return {
                            catalog: view.catalog,
                            project,
                            options: await catalog(user, project),
                            action: change ? "saved" : "probed",
                          };
                        });
                      }}
                    />
                  )}
                </div>
              </>
            ))}
        </div>
        <p
          className="origin"
          hidden={
            failed === "restricted" ||
            (!!view &&
              ("room" in view
                ? !!view.room.native
                : view.adding || view.picking))
          }
        >
          {user.serverId}
        </p>
        <div
          className="scratch"
          hidden={
            failed === "restricted" ||
            (!!view && ("room" in view || view.adding || view.picking))
          }
        >
          <label>
            {t("Draft", "草稿")}
            <textarea rows={5} maxLength={8192} />
          </label>
          <label>
            {t("Local selection", "本地选择")}
            <input maxLength={255} />
          </label>
        </div>
      </fieldset>
    </section>
  );
}
