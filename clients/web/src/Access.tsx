import { useRef, useState, type FormEvent } from "react";
import { record, request, text, type Login } from "./api";

export type Copy = (en: string, zh: string) => string;

function factor(raw: string) {
  return /^\d{6}$/.test(raw) ? { code: raw } : { recoveryCode: raw };
}

type AccessProps = {
  session: Login;
  t: Copy;
  run: (op: () => Promise<boolean>) => void;
  busy: boolean;
};
export function Access({ session, t, run, busy }: AccessProps) {
  const [enrollment, setEnrollment] = useState<{
    challengeId: string;
    secret: string;
  }>();
  const [codes, setCodes] = useState<string[]>([]);
  const guest = session.state === "guest";
  const challenge = session.state === "challenge";
  const password =
    session.state === "restricted" && session.next === "password";
  const title = guest
    ? t("Sign in", "登录")
    : challenge
      ? t("Verify your sign-in", "验证登录")
      : password
        ? t("Change password", "修改密码")
        : codes.length
          ? t("Save your recovery codes", "保存恢复码")
          : t("Set up two-factor authentication", "设置双因素验证");
  const composing = useRef(false);
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (composing.current) return;
    const form = event.currentTarget;
    const fields = new FormData(form);
    const get = (key: string) => text(fields.get(key));
    form.reset();
    run(async () => {
      if (guest) {
        const result = await request("auth/login", session, {
          username: get("username"),
          password: get("password"),
          clientKind: "web",
          ...(fields.has("enrollMfa") ? { enrollMfa: true } : {}),
        });
        if (
          !["authenticated", "restricted", "challenge"].includes(
            text(result.state),
          )
        )
          throw new Error("Unexpected login response");
      } else if (session.state === "challenge") {
        await request("auth/mfa", session, {
          challengeId: session.challengeId,
          ...factor(get("code")),
        });
      } else if (session.state === "restricted") {
        if (codes.length) return true;
        if (enrollment) {
          const data = await request("auth/mfa/verify", session, {
            challengeId: enrollment.challengeId,
            code: get("code"),
          });
          if (
            data.state !== "loginRequired" ||
            !Array.isArray(data.recoveryCodes) ||
            !data.recoveryCodes.length
          )
            throw new Error("Invalid recovery response");
          setCodes(data.recoveryCodes.map(text));
          setEnrollment(undefined);
          return false;
        }
        const code = fields.get("code");
        const proof = record(
          await request("auth/reauth", session, {
            action: session.next,
            password: get("password"),
            ...(code ? factor(text(code)) : {}),
          }),
        );
        const recentAuth = text(proof.recentAuth);
        if (password) {
          await request("auth/password", session, {
            recentAuth,
            newPassword: get("newPassword"),
          });
        } else {
          const data = await request("auth/mfa/enroll", session, {
            recentAuth,
          });
          const uri = new URL(text(data.provisioningUri));
          if (uri.protocol !== "otpauth:")
            throw new Error("Invalid enrollment");
          setEnrollment({
            secret: text(uri.searchParams.get("secret")),
            challengeId: text(data.challengeId),
          });
          return false;
        }
      }
      return true;
    });
  }
  return (
    <section className="access">
      <h2>
        {title} · {location.host}
      </h2>
      {guest && (
        <p>
          {t(
            "Use your YiwoCode account for this service.",
            "使用此服务的 YiwoCode 账号。",
          )}
        </p>
      )}
      <form
        onSubmit={submit}
        onCompositionStart={() => {
          composing.current = true;
        }}
        onCompositionEnd={() => {
          composing.current = false;
        }}
        onBlur={() => {
          composing.current = false;
        }}
        key={
          session.state +
          String(password) +
          Boolean(enrollment) +
          Boolean(codes.length)
        }
      >
        <fieldset disabled={busy}>
          {codes.length ? (
            <>
              <p>
                {t(
                  "Store these codes privately. Each works once.",
                  "请单独妥善保存，每个恢复码仅可使用一次。",
                )}
              </p>
              <pre>{codes.join("\n")}</pre>
            </>
          ) : enrollment ? (
            <>
              <p>
                {t(
                  "Enter this key in your authenticator.",
                  "将此密钥输入身份验证器。",
                )}
              </p>
              <code data-testid="secret">{enrollment.secret}</code>
            </>
          ) : (
            <>
              {guest && (
                <label>
                  {t("Username", "用户名")}
                  <input name="username" autoComplete="username" required />
                </label>
              )}
              {!challenge && (
                <label>
                  {guest
                    ? t("Password", "密码")
                    : t("Current password", "当前密码")}
                  <input
                    type="password"
                    name="password"
                    autoComplete="current-password"
                    required
                  />
                </label>
              )}
              {password && (
                <label>
                  {t("New password", "新密码")}
                  <input
                    type="password"
                    name="newPassword"
                    autoComplete="new-password"
                    required
                  />
                </label>
              )}
            </>
          )}
          {session.state === "guest" && session.canEnrollMfa && (
            <label className="opt-in">
              <input type="checkbox" name="enrollMfa" />
              {t("Set up two-factor authentication", "设置双因素验证")}
            </label>
          )}
          {(challenge || (password && session.hasFactor) || enrollment) &&
            !codes.length && (
              <label>
                {enrollment
                  ? t("Authenticator code", "动态验证码")
                  : challenge
                    ? t("Authenticator or recovery code", "动态验证码或恢复码")
                    : t(
                        "Second factor, if enabled",
                        "如已启用，请输入二次验证凭据",
                      )}
                <input
                  name="code"
                  type="password"
                  required={
                    challenge || !!enrollment || (password && session.hasFactor)
                  }
                  autoComplete="one-time-code"
                />
              </label>
            )}
          {guest && (
            <small>
              {t(
                "Stay signed in on this browser. You can revoke access from your device settings.",
                "在此浏览器保持登录。可从设备设置中撤销。",
              )}
            </small>
          )}
          <div className="foot">
            <button className="primary">
              {guest
                ? t("Sign in", "登录")
                : codes.length
                  ? t("I have saved the codes", "已保存恢复码")
                  : t("Continue", "继续")}
            </button>
            {!guest && !codes.length && (
              <button
                type="button"
                onClick={() =>
                  run(async () => {
                    await request("auth/logout", session, null);
                    return true;
                  })
                }
              >
                {t("Cancel sign-in", "取消登录")}
              </button>
            )}
          </div>
        </fieldset>
      </form>
    </section>
  );
}
