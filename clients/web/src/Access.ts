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
export function useAccess({ session, t, run, busy }: AccessProps) {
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
  return {
    guest,
    challenge,
    password,
    enrollment,
    codes,
    composing,
    title,
    submit,
    busy,
  };
}
