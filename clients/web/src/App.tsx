import { FactorSettings } from "./FactorSettings";
import { Settings } from "./SettingsEditor";
import { errorHint } from "./locale";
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
        onClick={() => {
          setTarget("");
          setError(false);
          dialog.current?.showModal();
        }}
      >
        {t("Switch service", "切换服务")}
      </button>
      <dialog ref={dialog} aria-labelledby="switch-title">
        <h2 id="switch-title">{t("Switch service", "切换服务")}</h2>
        {target ? (
          <>
            <p>{target}</p>
            <p>
              {t(
                "Leave this page and discard local drafts and selections?",
                "离开此页面并丢弃本地草稿和选择？",
              )}
            </p>
            <button
              className="primary"
              onClick={() => location.replace(target)}
            >
              {t("Confirm switch", "确认切换")}
            </button>
          </>
        ) : (
          <>
            <label>
              {t("Trusted loopback origin", "受信任的本机来源")}
              <input
                value={origin}
                placeholder="http://localhost:8080"
                onChange={(e) => setOrigin(e.target.value)}
              />
            </label>
            <p>
              {t(
                "Use a separate hostname for each service. Cookies are shared across ports.",
                "每个服务需使用不同的主机名。同一主机名的不同端口共享 Cookie。",
              )}
            </p>
            {error && (
              <p role="alert">
                {t("Invalid or shared origin", "来源无效或主机名相同")}
              </p>
            )}
            <button
              onClick={() => {
                const next = destination(origin, location.hostname);
                if (next) setTarget(next);
                else setError(true);
              }}
            >
              {t("Review address", "核对地址")}
            </button>
          </>
        )}
        <button onClick={() => dialog.current?.close()}>
          {t("Cancel", "取消")}
        </button>
      </dialog>
    </>
  );
}

type Presentation = { theme: string; zh: boolean };

export function App() {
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
  const [choices, setChoices] = useState(() => new Map<string, Presentation>());
  const { theme, zh } = choices.get(owner) ?? {
    theme: "system",
    zh: navigator.language.startsWith("zh"),
  };
  function choose(next: Presentation) {
    setChoices((previous) => {
      const result = new Map(previous);
      result.delete(owner);
      result.set(owner, next);
      if (result.size > 64) {
        const oldest = result.keys().next();
        if (!oldest.done) result.delete(oldest.value);
      }
      return result;
    });
  }
  const t: Copy = (en, cn) => (zh ? cn : en);
  const [blocked, setBlocked] = useState(false);
  function requireCleanup() {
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
      } else reset();
    };
    const show = (e: PageTransitionEvent) => {
      if (e.persisted) reset();
    };
    window.addEventListener("pageshow", show);
    restore()
      .then((data) => {
        if (active) setSession(data);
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
        setSession(undefined);
        setVersion((v) => v + 1);
        return;
      }
    }
    setBusy(false);
  }
  return (
    <>
      <header>
        <h1>
          <span className="brand" aria-hidden="true">
            Y
          </span>
          YiwoCode
        </h1>
        <nav>
          <button disabled={busy} onClick={() => choose({ theme, zh: !zh })}>
            {zh ? "English" : "中文"}
          </button>
          <select
            aria-label={t("Theme", "主题")}
            disabled={busy}
            value={theme}
            onChange={(e) => choose({ theme: e.target.value, zh })}
          >
            <option value="system">{t("System theme", "跟随系统")}</option>
            <option value="light">{t("Light", "浅色")}</option>
            <option value="dark">{t("Dark", "深色")}</option>
          </select>
          {!busy && !recovery.length && <Switch t={t} />}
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
            <Settings user={session} key={session.deviceId} t={t} />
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
            <Desk
              expired={() => {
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
          )
        ) : (
          <Access key={version} session={session} t={t} run={run} busy={busy} />
        )}
      </main>
    </>
  );
}
