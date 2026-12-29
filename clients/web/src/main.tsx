import { msg } from "./i18n";
import { languages, preference, translator, resolveLanguage } from "./i18n";
import { connect, returnOrigin } from "./servers";
import { destination } from "./api";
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

returnOrigin();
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
  const [server, address] = useState("");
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
        <select
          aria-label={msg(t, "settings.language")}
          value={look.value.language}
          onChange={(e) =>
            look.choose({ ...look.value, language: preference(e.target.value) })
          }
        >
          <option value="system">{msg(t, "settings.system")}</option>
          {languages.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
      </div>
      <h2>{title}</h2>
      <small>{location.host}</small>
      {guest && (
        <details>
          <summary>{msg(t, "studio.switchServer")}</summary>
          {returnOrigin() && (
            <button type="button" onClick={() => connect(returnOrigin()!, t)}>
              {msg(t, "studio.returnTo")} · {returnOrigin()}
            </button>
          )}
          <input
            className="field"
            type="text"
            aria-label={msg(t, "settings.serverAddress")}
            placeholder="https://…"
            value={server}
            onChange={(e) => address(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                connect(server, t);
              }
            }}
          />
          <button
            type="button"
            disabled={!destination(server, location.href)}
            onClick={() => connect(server, t)}
          >
            {msg(t, "settings.connect")}
          </button>
        </details>
      )}
      {codes.length ? (
        <pre className="terminal">{codes.join("\n")}</pre>
      ) : (
        <>
          {guest && (
            <label>
              {msg(t, "main.username")}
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
              {msg(t, "main.password")}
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
              {msg(t, "main.newPassword")}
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
              {msg(t, "access.setUpTwoFactorAuthentication")}
            </label>
          )}
          {enrollment && (
            <p>
              {msg(t, "main.addThisKeyToYourAuthenticator")}
              <a className="accent" rel="noreferrer" href={enrollment.uri}>
                {msg(t, "access.openAuthenticator")}
              </a>
              <code>{enrollment.secret}</code>
            </p>
          )}
          {(challenge || factor || enrollment) && (
            <label>
              {enrollment
                ? msg(t, "settings.verificationCode")
                : msg(t, "main.verificationOrRecoveryCode")}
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
          ? msg(t, "main.iSavedMyCodes")
          : guest
            ? title
            : msg(t, "settings.continue2")}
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
          {msg(t, "actions.cancel")}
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
    { language, theme, thinking } = look.value,
    dark = useMedia("(prefers-color-scheme: dark)");
  const [locales, updateLocales] = useState(navigator.languages);
  useEffect(() => {
    const update = () => updateLocales(navigator.languages);
    window.addEventListener("languagechange", update);
    return () => window.removeEventListener("languagechange", update);
  }, []);
  const resolved = resolveLanguage(language, locales);
  const t = translator(resolved);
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
    root.lang = resolved.locale;
    root.dir = resolved.dir;
    root.classList.toggle(
      "dark",
      theme === "dark" || (theme === "system" && dark),
    );
  }, [theme, dark, resolved.locale, resolved.dir]);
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
                  <p role="status">{msg(t, "main.verifying")}</p>
                ) : (
                  <>
                    <p>{msg(t, "main.saveYourRecoveryCodesBeforeSigningIn")}</p>
                    <pre className="terminal">{codes.join("\n")}</pre>
                    <button
                      className="primary"
                      onClick={() => {
                        recovery(undefined);
                        expire();
                      }}
                    >
                      {msg(t, "main.savedSignIn")}
                    </button>
                  </>
                )}
              </main>
            ) : blocked ? (
              <main className="empty stack grow">
                {msg(t, "main.clearThisSiteSDataBeforeContinuing")}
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
                    {msg(t, "inspector.reconnect")}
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
                  msg(t, "main.checkYourConnectionAndSignInDetails")}
              </button>
            )}
          </ChangeThinking.Provider>
        </ThinkingPreference.Provider>
      </Appearance.Provider>
    </Locale.Provider>
  );
}
createRoot(document.getElementById("desk")!).render(<Application />);
