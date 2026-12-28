import {
  ThinkingPreference,
  ChangeThinking,
  EnterSends,
  Preferences,
  usePresentation,
} from "./Preferences";
import { displayName } from "./administration";
import { FactorSettings } from "./FactorSettings";
import { Settings } from "./SettingsEditor";
import { errorHint } from "./locale";
import { clearDrafts } from "./drafts";
import { Desk, remember } from "./Desk";
import { useEffect, useRef, useState } from "react";
import { Access, type Copy } from "./Access";
import {
  Failure,
  current,
  IdentityChanged,
  destination,
  request,
  restore,
  signOutLocally,
  type Login,
} from "./api";

function Switch({ t }: { t: Copy }) {
  const [origin, setOrigin] = useState("");
  const [target, setTarget] = useState("");
  const [error, setError] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  return (
    <>
      <button
        id="switch-service"
        className="site-host"
        aria-label={t("Switch service", "切换服务")}
        onClick={() => {
          setTarget("");
          setError(false);
          dialog.current?.showModal();
        }}
      >
        {location.host} ⌄
      </button>
      <dialog className="switch" ref={dialog} aria-labelledby="switch-title">
        <div className="switch-site">
          <strong>YiwoCode</strong> · {location.host}
        </div>
        <Welcome t={t} />
        <div className="access">
          <h2 id="switch-title">{t("Switch service", "切换服务")}</h2>
          {target ? (
            <>
              <p>{target}</p>
              <p>
                {t(
                  "Leave this service? Drafts stay here. Select local files again when you return.",
                  "离开当前服务？会话草稿保留在本站，返回时请重新选择本机文件。",
                )}
              </p>
            </>
          ) : (
            <>
              <label>
                {t(
                  "Trusted HTTPS or loopback origin",
                  "受信任的 HTTPS 或本机来源",
                )}
                <input
                  value={origin}
                  placeholder="http://localhost:8080"
                  onChange={(e) => setOrigin(e.target.value)}
                />
              </label>
              <p>
                {t(
                  "Only use trusted services. Ports on the same host share a browser cookie store.",
                  "仅访问可信服务。同一主机名的不同端口共用浏览器 Cookie 存储。",
                )}
              </p>
              {error && (
                <p role="alert">
                  {t("Invalid or current origin", "来源无效或与当前服务相同")}
                </p>
              )}
            </>
          )}
          <div className="foot">
            <button onClick={() => dialog.current?.close()}>
              {t("Cancel", "取消")}
            </button>
            {target ? (
              <button
                className="primary"
                onClick={() => {
                  location.replace(target);
                }}
              >
                {t("Confirm switch", "确认切换")}
              </button>
            ) : (
              <button
                className="primary"
                onClick={() => {
                  const next = destination(origin, location.origin);
                  if (next) setTarget(next);
                  else setError(true);
                }}
              >
                {t("Review address", "核对地址")}
              </button>
            )}
          </div>
        </div>
      </dialog>
    </>
  );
}

function Welcome({ t }: { t: Copy }) {
  return (
    <div className="welcome">
      <span className="mark" aria-hidden="true">
        &lt;/&gt;
      </span>
      <h2>{t("Continue in your browser", "在浏览器里继续工作")}</h2>
      <p>
        {t(
          "Projects, agents and Git stay on the development host. Open the service to pick up where you left off.",
          "开发主机上的项目、Agent 和 Git 都留在原处。打开服务地址，就可以继续上次的会话。",
        )}
      </p>
      <small>
        {t(
          "Files on this device are sent only when you choose to upload them.",
          "只在选择并确认上传时，才会传送这台设备上的文件。",
        )}
      </small>
    </div>
  );
}

export function App() {
  const [links, setLinks] = useState<HTMLDivElement | null>(null);
  const [expanded, setExpanded] = useState(false);
  const menu = useRef<HTMLButtonElement>(null);
  // Revocation can reach a polling view before the one-time recovery response.
  const factorChange = useRef<{ expired: boolean } | null>(null);
  const [hideDesk, setHideDesk] = useState(false);
  const [recovery, setRecovery] = useState<string[]>([]);
  const [session, setSession] = useState<Login>();
  // Use only the verified identity, never a username typed into the form.
  const owner =
    session?.state === "authenticated"
      ? JSON.stringify([session.serverId, session.username])
      : "";
  const { value, choose, save, ready } = usePresentation(owner);
  const { zh, theme } = value;
  const t: Copy = (en, cn) => (zh ? cn : en);
  const [blocked, setBlocked] = useState(false);
  function requireCleanup() {
    clearDrafts();
    factorChange.current = null;
    listener.current = null;
    setBlocked(true);
    setBusy(false);
    setSession(undefined);
    setRecovery([]);
    setFailed("CLEAR_SITE_DATA");
  }
  const [busy, setBusy] = useState(true);
  const [failed, setFailed] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const listener = useRef<BroadcastChannel | null>(null);
  useEffect(() => {
    if (!expanded) return;
    const trigger = document.querySelector<HTMLElement>(".rail-account");
    if (trigger?.offsetWidth && document.activeElement === trigger)
      document.querySelector<HTMLElement>("#menu button:enabled")?.focus();
    const away = (event: PointerEvent) => {
      if (
        event.target instanceof Element &&
        !event.target.closest(".site,.rail-account")
      )
        setExpanded(false);
    };
    window.addEventListener("pointerdown", away);
    return () => window.removeEventListener("pointerdown", away);
  }, [expanded]);
  const main = useRef<HTMLElement>(null);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);
  useEffect(() => {
    document.documentElement.lang = zh ? "zh-CN" : "en";
  }, [zh]);
  useEffect(() => {
    if (!busy && document.activeElement === document.body)
      main.current?.focus();
  }, [busy]);
  useEffect(() => {
    if (blocked) return;
    let active = true;
    function reset() {
      if (active) {
        factorChange.current = null;
        setHideDesk(false);
        setRecovery([]);
        listener.current = null;
        setSession(undefined);
        setBusy(true);
        setVersion((v) => v + 1);
      }
    }
    const channel = new BroadcastChannel("yiwo-auth");
    listener.current = channel;
    channel.onmessage = (event) => {
      if (event.data === "clear-site-data") {
        active = false;
        requireCleanup();
      } else {
        clearDrafts();
        reset();
      }
    };
    const show = (e: PageTransitionEvent) => {
      if (e.persisted) reset();
    };
    window.addEventListener("pageshow", show);
    restore()
      .then((data) => {
        if (active) {
          if (data.state !== "authenticated") clearDrafts();
          setSession(data);
        }
      })
      .catch(() => {
        if (active) setFailed((prior) => prior ?? "");
      })
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
      channel.close();
      window.removeEventListener("pageshow", show);
    };
  }, [version, blocked]);
  async function run(op: () => Promise<boolean>) {
    if (busy) return;
    setBusy(true);
    setFailed(null);
    const channel = listener.current;
    try {
      const changed = await op();
      if (channel !== listener.current) return;
      if (changed) {
        clearDrafts();
        listener.current?.postMessage("changed");
        setSession(undefined);
        setVersion((v) => v + 1);
        return;
      }
    } catch (error) {
      if (channel !== listener.current) return;
      if (
        session?.state === "authenticated" &&
        !(error instanceof IdentityChanged)
      ) {
        const confirmed = await current(session).catch(() => null);
        if (channel !== listener.current) return;
        if (confirmed) {
          setSession(confirmed);
          setFailed(error instanceof Failure ? error.code : "");
          setBusy(false);
          return;
        }
      }
      setFailed(error instanceof Failure ? error.code : "");
      if (session?.state === "guest" || session?.state === "authenticated") {
        clearDrafts();
        setSession(undefined);
        setVersion((v) => v + 1);
        return;
      }
    }
    setBusy(false);
  }
  return (
    <>
      <header className="site" data-workbench={!!owner}>
        <div className="site-title">
          <h1>
            <svg width="28" viewBox="0 0 32 32" aria-hidden="true">
              <path fill="#ff8644" d="M5 3h22v2h2v20h-2v2H5v-2H3V5h2z" />
              <path
                fill="#242729"
                d="M7 8h4v3h3v3h3v4h-3v3h-3v3H7v-5h3v-2h2v-2h-2v-2H7zm10 12h8v4h-8z"
              />
            </svg>
            YiwoCode
          </h1>
          {!busy && !recovery.length && <Switch t={t} />}
          <div id="session-menu" />
          <button
            ref={menu}
            id="account-trigger"
            className="site-menu"
            aria-label={owner ? undefined : t("Menu", "菜单")}
            aria-expanded={expanded}
            aria-controls="menu"
            onClick={() => setExpanded(!expanded)}
          >
            <span className="general-menu">{t("Menu", "菜单")}</span>
            <span
              className="account-menu"
              aria-label={t("Site and account", "站点和账号")}
            >
              {session?.state === "authenticated"
                ? Array.from(session.username)[0]
                : "⋯"}
            </span>
          </button>
        </div>
        <nav
          id="menu"
          data-expanded={expanded}
          onKeyDown={(e) => {
            if (
              e.key === "Escape" &&
              expanded &&
              !(e.target instanceof Element && e.target.closest("dialog"))
            ) {
              setExpanded(false);
              const rail = document.querySelector<HTMLElement>(".rail-account");
              (rail?.offsetWidth ? rail : menu.current)?.focus();
            }
          }}
        >
          <div ref={setLinks} className="site-links" />
          <button disabled={busy} onClick={() => choose({ ...value, zh: !zh })}>
            {zh ? "English" : "中文"}
          </button>
          <select
            aria-label={t("Theme", "主题")}
            disabled={busy}
            value={theme}
            onChange={(e) => choose({ ...value, theme: e.target.value })}
          >
            <option value="system">{t("System theme", "跟随系统")}</option>
            <option value="light">{t("Light", "浅色")}</option>
            <option value="dark">{t("Dark", "深色")}</option>
          </select>

          {!busy && session?.state === "authenticated" && (
            <FactorSettings
              user={session}
              t={t}
              key={"factor-" + session.deviceId}
              begin={() => {
                const channel = listener.current;
                const change = { expired: false };
                factorChange.current = change;
                return (codes) => {
                  if (
                    !channel ||
                    channel !== listener.current ||
                    factorChange.current !== change
                  )
                    return;
                  factorChange.current = null;
                  setHideDesk(false);
                  if (codes) {
                    remember(session);
                    setRecovery(codes);
                    void run(async () => true);
                  } else if (change.expired) {
                    setSession(undefined);
                    setFailed("");
                  }
                };
              }}
            />
          )}
          {!busy && session?.state === "authenticated" && (
            <>
              <EnterSends.Provider value={value.enter}>
                <Preferences
                  key={session.deviceId}
                  value={value}
                  t={t}
                  save={save}
                />
              </EnterSends.Provider>
              <Settings user={session} key={session.deviceId} t={t} />
            </>
          )}
          {session?.state === "authenticated" && (
            <button
              disabled={busy}
              onClick={() =>
                run(async () => {
                  try {
                    await request("auth/logout", session, null);
                  } catch (error) {
                    if (error instanceof Failure) throw error;
                    if (!signOutLocally(session)) {
                      remember(session);
                      listener.current?.postMessage("clear-site-data");
                      requireCleanup();
                      return false;
                    }
                    setFailed("OFFLINE_LOGOUT");
                  }
                  remember(session);
                  return true;
                })
              }
            >
              {t("Sign out", "退出登录")}
            </button>
          )}
          {session?.state === "authenticated" && (
            <bdi className="avatar">{displayName(session.username)}</bdi>
          )}
        </nav>
      </header>
      <main ref={main} tabIndex={-1}>
        {failed !== null && (
          <div role="alert">
            {failed === "CLEAR_SITE_DATA"
              ? t(
                  "Unable to save local sign-out. Clear site data on this device. Remote revocation is unconfirmed.",
                  "无法保存本机退出状态，请清除此设备的站点数据。尚未确认远端撤销。",
                )
              : failed === "OFFLINE_LOGOUT"
                ? t(
                    "Signed out locally. Remote revocation is unconfirmed. Reconnect and revoke the device from another sign-in.",
                    "已在本机退出，尚未确认远端撤销。请联网后从其他登录撤销该设备。",
                  )
                : errorHint(failed, t) ||
                  t(
                    "Request failed. Check your sign-in and service before retrying.",
                    "请求失败，请核对登录状态及服务后再试。",
                  )}{" "}
            {!blocked && (
              <button disabled={busy} onClick={() => location.reload()}>
                {t("Reload", "刷新")}
              </button>
            )}
          </div>
        )}
        {recovery.length && session?.state !== "authenticated" ? (
          <section className="access">
            <h2>{t("Save your recovery codes", "保存恢复码")}</h2>
            <p>
              {t(
                "Store these codes privately. Each works once.",
                "请单独妥善保存，每个恢复码仅可使用一次。",
              )}
            </p>
            <pre>{recovery.join("\n")}</pre>
            <button onClick={() => setRecovery([])}>
              {t("I have saved the codes", "已保存恢复码")}
            </button>
          </section>
        ) : !session ? (
          busy && <p role="status">{t("Connecting…", "正在连接…")}</p>
        ) : session.state === "authenticated" ? (
          !hideDesk && (
            <ChangeThinking.Provider
              value={(thinking) => choose({ ...value, thinking })}
            >
              <ThinkingPreference.Provider
                value={ready ? value.thinking : "status"}
              >
                <EnterSends.Provider value={value.enter}>
                  <Desk
                    links={links}
                    expired={() => {
                      clearDrafts();
                      if (factorChange.current) {
                        factorChange.current.expired = true;
                        setHideDesk(true);
                        return;
                      }
                      listener.current = null;
                      setSession(undefined);
                      setBusy(false);
                      setFailed("");
                    }}
                    key={session.deviceId}
                    user={session}
                    t={t}
                    busy={busy}
                  />
                </EnterSends.Provider>
              </ThinkingPreference.Provider>
            </ChangeThinking.Provider>
          )
        ) : (
          <div className="signin">
            <Welcome t={t} />
            <Access
              key={version}
              session={session}
              t={t}
              run={run}
              busy={busy}
            />
          </div>
        )}
      </main>
    </>
  );
}
