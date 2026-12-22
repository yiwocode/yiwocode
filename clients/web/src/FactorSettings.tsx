import { useRef, useState, type FormEvent } from "react";
import { type Identity, request, text } from "./api";
import type { Copy } from "./Access";

type Pending = { challengeId: string; secret: string };
type Props = {
  user: Identity;
  t: Copy;
  begin: () => (codes?: string[]) => void;
};
export function FactorSettings({ user, t, begin }: Props) {
  const composing = useRef(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const [enabled, setEnabled] = useState<boolean>();
  const [available, setAvailable] = useState(false);
  const [pending, setPending] = useState<Pending>();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  async function open() {
    dialog.current?.showModal();
    setFailed(false);
    setBusy(true);
    setEnabled(undefined);
    try {
      const status = await request("auth/factor", user);
      if (
        typeof status.enabled !== "boolean" ||
        typeof status.available !== "boolean"
      )
        throw new Error("Invalid factor state");
      setEnabled(status.enabled);
      setAvailable(status.available);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  }
  async function cancel() {
    if (busy) return;
    composing.current = false;
    dialog.current?.querySelector("form")?.reset();
    if (pending) {
      setBusy(true);
      try {
        await request("auth/factor", user, {
          action: "cancel",
          challengeId: pending.challengeId,
        });
      } catch {
        setFailed(true);
        return;
      } finally {
        setBusy(false);
        setPending(undefined);
      }
    }
    setEnabled(undefined);
    dialog.current?.close();
  }
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || composing.current || enabled === undefined || !available)
      return;
    const form = event.currentTarget,
      fields = new FormData(form);
    if (enabled && !fields.has("confirm")) return;
    const finish = pending || enabled ? begin() : undefined;
    form.reset();
    setBusy(true);
    setFailed(false);
    try {
      const body = pending
        ? {
            action: "verify",
            challengeId: pending.challengeId,
            code: text(fields.get("code")),
          }
        : enabled
          ? {
              action: "disable",
              password: text(fields.get("password")),
              code: text(fields.get("code")),
            }
          : { action: "enroll", password: text(fields.get("password")) };
      const data = await request("auth/factor", user, body);
      if (!finish && !dialog.current?.open) return;
      if (!pending && !enabled) {
        const uri = new URL(text(data.provisioningUri));
        if (uri.protocol !== "otpauth:" || uri.hostname !== "totp")
          throw new Error("Invalid provisioning URI");
        setPending({
          challengeId: text(data.challengeId),
          secret: text(uri.searchParams.get("secret")),
        });
        return;
      }
      if (data.state !== "loginRequired")
        throw new Error("Invalid sign-in state");
      if (enabled) finish?.([]);
      else {
        if (
          !Array.isArray(data.recoveryCodes) ||
          data.recoveryCodes.length !== 8
        )
          throw new Error("Invalid recovery codes");
        finish?.(data.recoveryCodes.map(text));
      }
    } catch {
      finish?.();
      setFailed(true);
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <button onClick={open}>{t("Account security", "账号安全")}</button>
      <dialog
        ref={dialog}
        aria-labelledby="factor-title"
        onCancel={(e) => {
          e.preventDefault();
          void cancel();
        }}
      >
        <h2 id="factor-title">
          {t("Two-factor authentication", "双因素验证")}
        </h2>
        <p>
          {user.username} · {location.host}
        </p>
        {failed && (
          <p role="alert">
            {t(
              "Check the account and sign-in state before trying again.",
              "请先检查账号和登录状态，再决定是否重试。",
            )}
          </p>
        )}
        {enabled !== undefined &&
          (!available ? (
            <p>
              {t(
                "Ask the server owner to configure a factor protection key.",
                "请联系服务管理员配置因子保护密钥。",
              )}
            </p>
          ) : (
            <form
              onSubmit={submit}
              key={String(!!pending)}
              onCompositionStart={() => {
                composing.current = true;
              }}
              onCompositionEnd={() => {
                composing.current = false;
              }}
              onBlur={() => {
                composing.current = false;
              }}
            >
              <p>
                {enabled ? t("On", "已开启") : t("Off", "未开启")} ·{" "}
                {t(
                  "Changes sign out all devices. Save your work first.",
                  "更改后所有设备都会退出登录，请先保存工作。",
                )}
              </p>
              <fieldset disabled={busy}>
                {pending ? (
                  <>
                    <p>
                      {t(
                        "Enter this key in your authenticator.",
                        "将此密钥输入身份验证器。",
                      )}
                    </p>
                    <code data-testid="factor-secret">{pending.secret}</code>
                  </>
                ) : (
                  <label>
                    {t("Current password", "当前密码")}
                    <input
                      name="password"
                      type="password"
                      autoComplete="current-password"
                      required
                    />
                  </label>
                )}
                {(pending || enabled) && (
                  <label>
                    {enabled
                      ? t(
                          "New authenticator or recovery code",
                          "新的动态验证码或恢复码",
                        )
                      : t("Authenticator code", "动态验证码")}
                    <input
                      name="code"
                      type="password"
                      autoComplete="one-time-code"
                      required
                    />
                  </label>
                )}
                {enabled && (
                  <label className="opt-in">
                    <input required type="checkbox" name="confirm" />
                    {t(
                      "Confirm removal and sign out all devices",
                      "确认关闭并注销所有设备",
                    )}
                  </label>
                )}
                <button className="primary">
                  {pending
                    ? t("Verify and enable", "验证并开启")
                    : enabled
                      ? t("Disable two-factor authentication", "关闭双因素验证")
                      : t("Set up two-factor authentication", "设置双因素验证")}
                </button>
              </fieldset>
            </form>
          ))}
        <button disabled={busy} onClick={cancel}>
          {t("Cancel", "取消")}
        </button>
      </dialog>
    </>
  );
}
