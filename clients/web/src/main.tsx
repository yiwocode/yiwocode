import { createRoot } from "react-dom/client";
import { useState, useEffect, useRef } from "react";
import {
  restore,
  request,
  current,
  IdentityChanged,
  Failure,
  signOutLocally,
  type Login,
} from "./api";
import { useAccess } from "./Access";
import { clearDrafts } from "./drafts";
import { errorHint } from "./locale";
import {
  usePresentation,
  ThinkingPreference,
  ChangeThinking,
} from "./presentation";
import { Appearance, Locale, useText, useHints, useLook, useMedia } from "./UI";
import { logo } from "./Symbols";
import { Studio } from "./Studio";
import "./design.css";
import "./application.css";

type Operation = () => Promise<boolean>;
function SignIn({
  session,
  run,
  busy,
}: {
  session: Login;
  run: (op: Operation) => void;
  busy: boolean;
}) {
  const t = useText(),
    look = useLook();
  const {
    guest,
    password,
    challenge,
    title,
    submit,
    enrollment,
    codes,
    composing,
  } = useAccess({ session, t, run, busy });
  const factor = session.state === "restricted" && session.hasFactor;
  return (
    <form
      className="stack login"
      onSubmit={submit}
      onCompositionStart={() => (composing.current = true)}
      onCompositionEnd={() => (composing.current = false)}
    >
      <div className="row brand">
        {logo}YiwoCode
        <span className="grow" />
        <button
          type="button"
          className="mute"
          onClick={() => look.choose({ ...look.value, zh: !look.value.zh })}
        >
          {t("中文", "English")}
        </button>
      </div>
      <h2>{title}</h2>
      <small>{location.host}</small>
      {codes.length ? (
        <pre className="terminal">{codes.join("\n")}</pre>
      ) : (
        <>
          {guest && (
            <label>
              {t("Username", "用户名")}
              <input
                className="field"
                autoComplete="username"
                name="username"
                required
                autoFocus
              />
            </label>
          )}
          {!challenge && !enrollment && (
            <label>
              {t("Password", "密码")}
              <input
                type="password"
                className="field"
                autoComplete="current-password"
                name="password"
                required
              />
            </label>
          )}
          {password && (
            <label>
              {t("New password", "新密码")}
              <input
                type="password"
                className="field"
                autoComplete="new-password"
                name="newPassword"
                required
              />
            </label>
          )}
          {session.state === "guest" && session.canEnrollMfa && (
            <label className="row">
              <input type="checkbox" name="enrollMfa" />
              {t("Set up two-factor authentication", "设置双因素验证")}
            </label>
          )}
          {enrollment && (
            <p>
              {t("Add this key to your authenticator", "将此密钥添加到验证器")}
              <code>{enrollment.secret}</code>
            </p>
          )}
          {(challenge || factor || enrollment) && (
            <label>
              {enrollment
                ? t("Verification code", "验证码")
                : t("Verification or recovery code", "验证码或恢复码")}
              <input
                name="code"
                autoComplete="one-time-code"
                required
                className="field"
              />
            </label>
          )}
        </>
      )}
      <button className="primary" disabled={busy}>
        {codes.length
          ? t("I saved my codes", "已保存恢复码")
          : guest
            ? title
            : t("Continue", "继续")}
      </button>
      {!guest && (
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run(async () => {
              await request("auth/logout", session, null);
              return true;
            })
          }
        >
          {t("Cancel", "取消")}
        </button>
      )}
    </form>
  );
}

function Application() {
  const [codes, recovery] = useState<string[] | null>();
  const [session, set] = useState<Login>(),
    [busy, wait] = useState(true),
    [version, reload] = useState(0),
    [error, fail] = useState<string>(),
    [blocked, block] = useState(false);
  const channel = useRef<BroadcastChannel | null>(null);
  const owner =
    session?.state === "authenticated"
      ? JSON.stringify([session.serverId, session.username])
      : "";
  const look = usePresentation(owner),
    { zh, theme, thinking } = look.value,
    dark = useMedia("(prefers-color-scheme: dark)");
  const t = (en: string, cn: string) => (zh ? cn : en);
  useHints();
  useEffect(() => {
    document.documentElement.classList.toggle("still", !!look.value.still);
    document.documentElement.style.setProperty(
      "--chatSize",
      (look.value.size ?? 15) + "px",
    );
  }, [look.value.size, look.value.still]);
  useEffect(() => {
    const root = document.documentElement;
    root.lang = zh ? "zh-CN" : "en";
    root.classList.toggle(
      "dark",
      theme === "dark" || (theme === "system" && dark),
    );
  }, [theme, dark, zh]);
  function reset() {
    set(undefined);
    wait(true);
    reload((v) => v + 1);
  }
  function expire() {
    clearDrafts();
    reset();
  }
  useEffect(() => {
    if (blocked) return;
    const bus = new BroadcastChannel("yiwo-auth");
    channel.current = bus;
    bus.onmessage = (e) => {
      if (e.data === "clear-site-data") {
        clearDrafts();
        block(true);
        set(undefined);
      } else expire();
    };
    function show(e: PageTransitionEvent) {
      if (e.persisted) reset();
    }
    window.addEventListener("pageshow", show);
    restore()
      .then((value) => {
        if (channel.current !== bus) return;
        if (value.state !== "authenticated") clearDrafts();
        set(value);
      })
      .catch(() => {
        if (channel.current === bus) fail("");
      })
      .finally(() => {
        if (channel.current === bus) wait(false);
      });
    return () => {
      channel.current = null;
      bus.close();
      window.removeEventListener("pageshow", show);
    };
  }, [version, blocked]);
  async function run(op: Operation) {
    if (busy) return;
    const bus = channel.current;
    wait(true);
    fail(undefined);
    try {
      const changed = await op();
      if (bus !== channel.current) return;
      if (changed) {
        bus?.postMessage("changed");
        expire();
        return;
      }
    } catch (e) {
      if (bus !== channel.current) return;
      if (e instanceof IdentityChanged) {
        expire();
        return;
      }
      fail(e instanceof Failure ? e.code : "");
      if (session?.state === "guest") {
        reset();
        return;
      }
    }
    wait(false);
  }
  function logout() {
    if (session?.state !== "authenticated") return;
    void run(async () => {
      try {
        await current(session);
        await request("auth/logout", session, null);
      } catch (e) {
        if (e instanceof Failure) throw e;
        if (!signOutLocally(session)) {
          clearDrafts();
          channel.current?.postMessage("clear-site-data");
          block(true);
          set(undefined);
          return false;
        }
      }
      return true;
    });
  }
  return (
    <Locale.Provider value={t}>
      <Appearance.Provider value={look}>
        <ThinkingPreference.Provider value={thinking}>
          <ChangeThinking.Provider
            value={(mode) => look.save({ ...look.value, thinking: mode })}
          >
            {codes !== undefined ? (
              <main className="stack grow empty">
                {codes === null ? (
                  <p role="status">{t("Verifying…", "正在验证…")}</p>
                ) : (
                  <>
                    <p>
                      {t(
                        "Save your recovery codes before signing in again.",
                        "请保存恢复码再重新登录。",
                      )}
                    </p>
                    <pre className="terminal">{codes.join("\n")}</pre>
                    <button
                      className="primary"
                      onClick={() => {
                        recovery(undefined);
                        expire();
                      }}
                    >
                      {t("Saved, sign in", "已保存，重新登录")}
                    </button>
                  </>
                )}
              </main>
            ) : blocked ? (
              <main className="empty stack grow">
                {t(
                  "Clear this site's data before continuing.",
                  "请清除此站点的数据后再继续。",
                )}
              </main>
            ) : session?.state === "authenticated" && look.ready ? (
              <Studio
                key={session.deviceId}
                user={session}
                logout={logout}
                recovery={recovery}
                expire={expire}
              />
            ) : (
              <main className="stack grow empty">
                {session && session.state !== "authenticated" ? (
                  <SignIn session={session} run={run} busy={busy} />
                ) : busy || session ? (
                  <i className="spin" />
                ) : (
                  <button
                    onClick={() => {
                      fail(undefined);
                      reset();
                    }}
                  >
                    {t("Reconnect", "重新连接")}
                  </button>
                )}
              </main>
            )}
            {error !== undefined && (
              <button
                className="error-note"
                role="alert"
                onClick={() => fail(undefined)}
              >
                {errorHint(error, t) ||
                  t(
                    "Check your connection and sign-in details.",
                    "请检查连接和登录信息。",
                  )}
              </button>
            )}
          </ChangeThinking.Provider>
        </ThinkingPreference.Provider>
      </Appearance.Provider>
    </Locale.Provider>
  );
}
createRoot(document.getElementById("desk")!).render(<Application />);
