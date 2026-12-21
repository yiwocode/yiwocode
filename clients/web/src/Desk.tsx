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
import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { id, type Identity, Failure, IdentityChanged, current } from "./api";
import {
  library,
  registerProject,
  create,
  snapshot,
  type Library,
  type Snapshot,
} from "./sessions";

type Props = { expired: () => void; user: Identity; t: Copy; busy: boolean };
type View =
  | {
      catalog: Library;
      registered?: string;
      project?: string;
      entries?: Histories;
      options?: Catalog;
      action?: "saved" | "probed";
    }
  | { room: Snapshot; openedFromAlert?: number };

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
  if (!options.spaces.some((s) => s.execute))
    return <p>{t("Read-only project", "项目仅可读取")}</p>;
  return (
    <>
      <label>
        {t("Workspace", "工作区")}
        <select value={space} onChange={(e) => setSpace(e.target.value)}>
          <option value="">{t("Choose a workspace", "选择工作区")}</option>
          {options.spaces.map((w) => (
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

export function Desk({ user, t, busy, expired }: Props) {
  const [view, setView] = useState<View>();
  const [pending, setPending] = useState(true);
  const [failed, setFailed] = useState<false | "conflict" | "error">(false);
  const generation = useRef(0);
  const [drafts] = useState(() => new Map<string, string>());
  const panel = useRef<HTMLDivElement>(null);
  function clearIdentity() {
    generation.current++;
    remember(user);
    drafts.clear();
    expired();
  }
  async function show(load: () => Promise<View>, target?: string) {
    const ticket = ++generation.current;
    setPending(true);
    setFailed(false);
    try {
      const next = await load();
      if (ticket !== generation.current) return;
      setView(next);
      remember(user, "room" in next ? next.room.sid : undefined);
    } catch (error) {
      if (ticket !== generation.current) return;
      setView(undefined);
      const lost =
        error instanceof IdentityChanged ||
        (error instanceof Failure &&
          (error.status === 401 ||
            (error.status === 403 &&
              !(await current(user).catch(() => null)))));
      if (ticket !== generation.current) return;
      if (lost) {
        clearIdentity();
        return;
      }
      remember(user);
      if (
        target &&
        error instanceof Failure &&
        [403, 404].includes(error.status)
      )
        drafts.delete(target);
      setFailed(
        error instanceof Failure && error.status === 409 ? "conflict" : "error",
      );
    } finally {
      if (ticket === generation.current) setPending(false);
    }
  }
  const home = () => show(async () => ({ catalog: await library(user) }));
  const open = (sid: string) =>
    show(async () => ({ room: await snapshot(user, sid) }), sid);
  useEffect(() => {
    const sid = previous(user);
    if (sid) void open(sid);
    else void home();
    return () => {
      generation.current++;
    };
  }, [user.deviceId]);
  useEffect(() => {
    if (!pending) {
      const host = panel.current;
      (host?.querySelector<HTMLElement>("[data-after-save]") ?? host)?.focus();
    }
  }, [pending]);
  // A second tab may still be showing a revoked session title.
  useEffect(() => {
    if (
      pending ||
      !view ||
      !("catalog" in view) ||
      !view.catalog.sessions.some((item) => item.shared)
    )
      return;
    const ticket = generation.current;
    let live = true;
    const timer = window.setTimeout(() => {
      void library(user)
        .then((fresh) => {
          if (!live || ticket !== generation.current) return;
          const stillVisible = fresh.projects.some(
            (project) => project.id === view.project,
          );
          setView(
            stillVisible ? { ...view, catalog: fresh } : { catalog: fresh },
          );
        })
        .catch((error: unknown) => {
          if (live && ticket === generation.current)
            void show(() => Promise.reject(error));
        });
    }, 2000);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [view, user, pending]);
  const refresh = (
    <button onClick={home}>{t("Refresh projects", "刷新项目")}</button>
  );
  return (
    <section className="desk">
      <div className="eyebrow">{location.host}</div>
      <h2>
        <bdi>{displayName(user.username)}</bdi>
      </h2>
      <p className="origin">{user.serverId}</p>
      <fieldset disabled={busy || pending}>
        <AdministrationPanel user={user} t={t} expired={clearIdentity} />
        <Inbox
          expired={clearIdentity}
          user={user}
          t={t}
          open={(room) =>
            void show(
              async () => ({ room, openedFromAlert: generation.current }),
              room.sid,
            )
          }
        />
        <div tabIndex={-1} ref={panel}>
          {failed && (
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
          )}
          {pending && <p role="status">{t("Loading…", "正在加载…")}</p>}
          {view &&
            ("room" in view ? (
              <article>
                <button onClick={home}>
                  {t("Back to projects", "返回项目")}
                </button>
                <code data-testid="session-id">{view.room.sid}</code>
                <Room
                  key={JSON.stringify([
                    user.serverId,
                    user.deviceId,
                    view.room.sid,
                    view.room.bindingId,
                    view.openedFromAlert,
                  ])}
                  drafts={drafts}
                  user={user}
                  room={view.room}
                  t={t}
                  denied={(error) =>
                    void show(() => Promise.reject(error), view.room.sid)
                  }
                />
              </article>
            ) : (
              <div className="catalog">
                <div>
                  <h3>{t("Projects", "项目")}</h3>
                  <RegisterProject
                    t={t}
                    submit={(name, root) =>
                      void show(() => registerProject(user, name, root))
                    }
                  />
                  {view.registered && (
                    <p role="status" tabIndex={-1} data-after-save>
                      {t(
                        "Project registered. Default workspace",
                        "项目已登记，默认工作区",
                      )}{" "}
                      <code data-testid="registered-workspace">
                        {view.registered}
                      </code>
                    </p>
                  )}
                  {!view.catalog.projects.length && (
                    <p>
                      {t(
                        "Ask an administrator to register a project or grant you access.",
                        "请联系管理员登记项目或授予访问权限。",
                      )}
                    </p>
                  )}
                  {view.catalog.projects.map((project) => (
                    <button
                      key={project.id}
                      aria-pressed={view.project === project.id}
                      onClick={() =>
                        show(async () => ({
                          catalog: view.catalog,
                          project: project.id,
                          options: await catalog(user, project.id),
                        }))
                      }
                    >
                      {project.name} · {project.id.slice(0, 10)}
                      <small>
                        {t("Default workspace", "默认工作区")} ·{" "}
                        {project.workspaceId}
                      </small>
                    </button>
                  ))}
                  {view.project &&
                    view.options?.spaces.map((space) => (
                      <FileReview
                        key={space.id}
                        user={user}
                        target={{ project: view.project!, workspace: space.id }}
                        t={t}
                      />
                    ))}
                  {view.project &&
                    view.options?.spaces
                      .filter((space) => space.gitWrite)
                      .map((space) => (
                        <GitControls
                          key={space.id}
                          user={user}
                          project={view.project!}
                          workspace={space.id}
                          t={t}
                        />
                      ))}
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
                  <h3>{t("Sessions", "会话")}</h3>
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
                    spaces={view.options.spaces}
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
            ))}
        </div>
        <div hidden={!!view && "room" in view}>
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
