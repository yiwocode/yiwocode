import { useEffect, useRef, useState } from "react";
import { displayName } from "./administration";
import type { Copy } from "./Access";
import type { Snapshot } from "./sessions";
import { Failure, IdentityChanged, type Identity } from "./api";
import {
  available,
  createCodex,
  discover,
  matching,
  type Choice,
  type Native,
  type Profile,
  type Target,
} from "./native";

function defaults(native: Native): Profile | undefined {
  const model = native.models[0];
  if (model && native.status === "ready")
    return {
      slot: 0,
      revision: 0,
      name: "Codex",
      model: model.id,
      effort: model.defaultEffort,
    };
}

function Models({
  native,
  profile,
  t,
  change,
}: {
  native: Native;
  profile: Profile;
  t: Copy;
  change: (p: Profile) => void;
}) {
  const model = native.models.find((m) => m.id === profile.model);
  return (
    <div className="model-fields">
      <label>
        {t("Model", "模型")}
        <select
          value={profile.model}
          onChange={(e) => {
            const next = native.models.find((m) => m.id === e.target.value);
            if (next)
              change({
                ...profile,
                model: next.id,
                effort: next.defaultEffort,
              });
          }}
        >
          {!model && (
            <option disabled value={profile.model}>
              {profile.model} · {t("Unavailable", "不可用")}
            </option>
          )}
          {native.models.map((m) => (
            <option key={m.id}>{m.id}</option>
          ))}
        </select>
      </label>
      <label>
        {t("Reasoning effort", "推理强度")}
        <select
          disabled={!model}
          value={profile.effort}
          onChange={(e) => change({ ...profile, effort: e.target.value })}
        >
          {!model?.efforts.includes(profile.effort) && (
            <option disabled value={profile.effort}>
              {profile.effort} · {t("Unavailable", "不可用")}
            </option>
          )}
          {model?.efforts.map((e) => (
            <option key={e}>{e}</option>
          ))}
        </select>
      </label>
    </div>
  );
}

type Notice =
  | "verified"
  | "saved"
  | "stale"
  | "uncertain"
  | "unavailable"
  | "invalid"
  | "creationUnknown"
  | "startupFailed";

export function NativeSetup({
  user,
  target,
  t,
  cancel,
  denied,
  managing,
  opened,
  allowCreate,
}: {
  user: Identity;
  target: Target;
  t: Copy;
  cancel: () => void;
  managing: (value: boolean) => void;
  denied: (error: unknown) => void;
  opened: (room: Snapshot) => void;
  allowCreate: boolean;
}) {
  const [native, setNative] = useState<Native>();
  const [profile, setProfile] = useState<Profile>();
  const [editing, setEditing] = useState<Profile>();
  const [notice, setNotice] = useState<Notice>();
  const [busy, setBusy] = useState(true);
  const active = useRef<AbortController>(null);
  const [manage, setManage] = useState(false);
  useEffect(() => {
    managing(manage);
    return () => managing(false);
  }, [manage, managing]);
  const trigger = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const returning = useRef(false);
  useEffect(() => {
    if (manage) heading.current?.focus();
    else if (returning.current) {
      trigger.current?.focus();
      returning.current = false;
    }
  }, [manage]);
  const nameInput = useRef<HTMLInputElement>(null);
  const summary = useRef<HTMLParagraphElement>(null);

  function select(next: Profile) {
    setNotice(undefined);
    setProfile(next);
    setEditing(undefined);
  }
  async function createSession() {
    if (busy || !native || !profile || !allowCreate) return;
    const controller = new AbortController();
    active.current = controller;
    setBusy(true);
    let creating = false;
    try {
      const verified =
        notice === "verified"
          ? native
          : await discover(user, target, controller.signal, {
              action: "select",
              profile,
            });
      if (controller.signal.aborted) return;
      setNative(verified);
      if (
        verified.status !== "ready" ||
        verified.host !== native.host ||
        verified.root !== native.root
      ) {
        setProfile(undefined);
        setNotice("stale");
        return;
      }
      creating = true;
      const room = await createCodex(
        user,
        target,
        verified,
        profile,
        controller.signal,
      );
      if (!controller.signal.aborted) opened(room);
    } catch (error) {
      if (controller.signal.aborted) return;
      if (error instanceof Failure && [401, 403, 404].includes(error.status)) {
        setNative(undefined);
        denied(error);
        return;
      }
      const status = error instanceof Failure ? error.status : 0;
      setNotice(
        status === 409
          ? "stale"
          : !creating
            ? "unavailable"
            : [400, 422, 429, 502].includes(status)
              ? "startupFailed"
              : "creationUnknown",
      );
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  async function run(change?: Choice) {
    active.current?.abort();
    const controller = new AbortController();
    active.current = controller;
    setBusy(true);
    setNotice(undefined);
    try {
      const next = await discover(user, target, controller.signal, change);
      if (controller.signal.aborted) return;
      setNative(next);
      setEditing(undefined);
      if (next.status !== "ready") return;
      if (change) {
        if (!native || next.host !== native.host || next.root !== native.root) {
          setProfile(undefined);
          setNotice("stale");
          return;
        }
        setProfile(
          change.action === "save"
            ? matching(next, change.profile)
            : change.profile,
        );
        setNotice(change.action === "save" ? "saved" : "verified");
        if (change.action === "select") setManage(false);
      } else if (profile) {
        if (
          !available(next, profile) ||
          (profile.slot &&
            matching(next, profile)?.revision !== profile.revision)
        ) {
          setNotice("stale");
          setProfile(undefined);
        }
      } else setProfile(defaults(next));
    } catch (error) {
      if (controller.signal.aborted) return;
      if (
        error instanceof IdentityChanged ||
        (error instanceof Failure && [401, 403, 404].includes(error.status))
      ) {
        setNative(undefined);
        denied(error);
        return;
      }
      if (
        error instanceof Failure &&
        error.status === 400 &&
        change?.action === "save"
      ) {
        setNotice("invalid");
        return;
      }
      setNative(undefined);
      setEditing(undefined);
      setNotice(
        error instanceof Failure && error.status === 409
          ? "stale"
          : change?.action === "save"
            ? "uncertain"
            : "unavailable",
      );
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  useEffect(() => {
    void run();
    return () => active.current?.abort();
  }, [target.id, user.deviceId]);
  useEffect(() => {
    if (busy) return;
    if (notice) summary.current?.focus();
    else if (editing) nameInput.current?.focus();
  }, [busy, notice, editing?.slot]);
  function back() {
    if (manage) {
      setEditing(undefined);
      setManage(false);
      returning.current = true;
    } else cancel();
  }
  const messages = {
    creationUnknown: t(
      "Session creation is unconfirmed. Check Sessions before creating another. No message was sent.",
      "会话创建结果未知，请先查看会话列表。未发送消息。",
    ),
    startupFailed: t(
      "Could not start Codex. Check the host login and recheck this profile.",
      "无法启动 Codex。请核对主机登录状态并重新检测配置。",
    ),
    stale: t(
      "The profile or workspace changed. Recheck and choose the current settings.",
      "配置或工作区已变化，请重新检测后再选择。",
    ),
    uncertain: t(
      "Save result unknown. Recheck the profiles before making another change.",
      "无法确认保存结果。请重新检测配置后再修改。",
    ),
    unavailable: t(
      "Could not verify the host or profile. Check the service and retry.",
      "无法核对主机或配置，请检查服务后重试。",
    ),
    invalid: t(
      "Check the profile name and supported settings, then save again.",
      "请核对配置名称和支持的参数后重新保存。",
    ),
    saved: t(
      "Profile saved. Existing sessions are unchanged.",
      "配置已保存，已有会话保持不变。",
    ),
    verified: t(
      "Selection verified. No session was created. No execution permission was granted or message sent.",
      "已核实选择。未创建会话、授予执行权限或发送消息。",
    ),
  };
  const loginHelp = t(
    "Run codex login on the execution host as the service account, sign in with ChatGPT, then select Recheck here. Keep credentials on that host.",
    "请以服务账号在执行主机运行 codex login，选择使用 ChatGPT 登录，然后回到此处点击“重新检测”。凭据留在主机上。",
  );
  const status = {
    ready: t("Signed in", "已登录"),
    missing: t(
      "Codex is missing. Ask the host administrator to install it for the service account.",
      "未找到 Codex，请主机管理员为服务账号安装。",
    ),
    signedOut: t("Codex is signed out. ", "Codex 尚未登录。") + loginHelp,
    unsupportedLogin:
      t(
        "This Codex login method is unsupported. ",
        "不支持当前的 Codex 登录方式。",
      ) + loginHelp,
    unsupported: t(
      "This Codex configuration is unsupported. Ask the host administrator to check the version and launch settings.",
      "此 Codex 配置不受支持。请主机管理员检查版本和启动设置。",
    ),
    unavailable: t(
      "Codex could not report its models. Check the host connection and recheck.",
      "无法获取 Codex 模型，请检查主机连接后重新检测。",
    ),
  };
  const ready = native?.status === "ready";
  const defaultChoice = native && defaults(native);
  const selectedModel = native?.models.find(
    (model) => model.id === (editing ?? profile)?.model,
  );
  const inputNames = {
    text: t("Text", "文本"),
    image: t("Image", "图片"),
    audio: t("Audio", "音频"),
  };
  const selected =
    native && profile && available(native, profile) ? profile.slot : undefined;
  const canChoose =
    selected !== undefined &&
    notice !== "creationUnknown" &&
    notice !== "stale";
  return (
    <section
      className="setup native-setup"
      onKeyDown={(event) => {
        if (!busy && event.key === "Escape" && !event.nativeEvent.isComposing)
          back();
      }}
    >
      <h2 ref={heading} tabIndex={-1}>
        {manage
          ? t("Agent and model", "Agent 与模型")
          : t("New session in ", "新建会话 · ")}
        {!manage && <bdi>{displayName(target.name)}</bdi>}
      </h2>
      <p>
        {manage ? (
          <>
            {displayName(target.name)} ·{" "}
            {t("For new sessions only", "只对新会话生效")}
          </>
        ) : (
          t("Private session · Only you", "私有会话 · 仅自己可见")
        )}
      </p>
      {notice && (
        <p
          ref={summary}
          tabIndex={-1}
          className="notice"
          role={
            notice === "verified" || notice === "saved" ? "status" : "alert"
          }
        >
          {messages[notice]}
        </p>
      )}
      {busy && (
        <p role="status">
          {notice === "verified"
            ? t("Creating a private session…", "正在创建私有会话…")
            : t(
                "Checking the execution host, Codex login and available models…",
                "正在核对执行主机、Codex 登录和可用模型…",
              )}
        </p>
      )}
      <fieldset disabled={busy}>
        {native && (
          <>
            <div className="caption">
              {t("Execution host · Workspace", "执行主机 · 工作区")}
            </div>
            <div className="line">
              <bdi>{native.host}</bdi> / <code>{native.root}</code>
              <small>
                {native.git
                  ? t("Git repository", "Git 仓库")
                  : t("Directory", "普通目录")}
              </small>
            </div>
            <div className="caption">
              {t("Agent and profile", "Agent 与配置")}
            </div>
            <div className="rows">
              {defaultChoice ? (
                <button
                  aria-pressed={selected === 0}
                  onClick={() => select(defaultChoice)}
                >
                  Codex {native.version}
                  <span>
                    {status.ready}
                    {selected === 0 && <span aria-hidden="true"> ✓</span>}
                  </span>
                </button>
              ) : (
                <div className="line">
                  Codex {native.version}
                  <span role="status">{status[native.status]}</span>
                </div>
              )}
              {native.profiles.map((p) => (
                <button
                  disabled={!available(native, p)}
                  key={p.slot}
                  aria-pressed={selected === p.slot}
                  onClick={() => select(p)}
                >
                  <bdi>Codex · {p.name}</bdi>{" "}
                  <span>
                    {p.model} · {p.effort}
                    {!available(native, p) && t(" · Unavailable", " · 不可用")}
                    {selected === p.slot && <span aria-hidden="true"> ✓</span>}
                  </span>
                </button>
              ))}
            </div>
          </>
        )}
        <div className="actions">
          <button onClick={() => void run()}>{t("Recheck", "重新检测")}</button>
          {ready && !manage && (
            <button
              ref={trigger}
              onClick={() => {
                setManage(true);
                setNotice(undefined);
              }}
            >
              {native.canManage
                ? t("Manage Codex profiles", "管理 Codex 配置")
                : t("Agent and model", "Agent 与模型")}
            </button>
          )}
          {ready &&
            manage &&
            native.canManage &&
            [1, 2].map((slot) => {
              const saved = native.profiles.find((p) => p.slot === slot);
              return (
                <button
                  key={slot}
                  onClick={() => {
                    const base = saved ?? profile ?? defaultChoice;
                    if (base)
                      setEditing({
                        ...base,
                        slot,
                        revision: saved?.revision ?? 0,
                        name: saved?.name ?? "",
                      });
                    setNotice(undefined);
                  }}
                >
                  {saved
                    ? t("Edit ", "编辑 ") + saved.name
                    : t("Add profile ", "添加配置 ") + slot}
                </button>
              );
            })}
        </div>
        {native && ready && (
          <>
            {editing ? (
              <>
                <label>
                  {t("Profile name", "配置名称")}
                  <input
                    ref={nameInput}
                    value={editing.name}
                    maxLength={256}
                    onChange={(e) =>
                      setEditing({ ...editing, name: e.target.value })
                    }
                  />
                </label>
                <Models
                  native={native}
                  profile={editing}
                  t={t}
                  change={setEditing}
                />
              </>
            ) : (
              profile &&
              (profile.slot === 0 ? (
                <Models
                  native={native}
                  profile={profile}
                  t={t}
                  change={select}
                />
              ) : (
                <div className="notice">
                  {t("Effective model", "生效模型")} · {profile.model} ·{" "}
                  {profile.effort}
                </div>
              ))
            )}
          </>
        )}
        {ready && selectedModel && (
          <p className="capabilities">
            <strong>
              {t("Model inputs", "模型输入")} ·{" "}
              {selectedModel.inputs
                .map((i) => inputNames[i])
                .join(t(", ", "、"))}
            </strong>{" "}
            {t(
              "Setup sends no message and grants no file or tool access.",
              "设置不会发送消息，也不会授予文件或工具访问权限。",
            )}
          </p>
        )}
        <div className="foot">
          <button onClick={back}>{t("Cancel", "取消")}</button>
          {notice === "creationUnknown" && (
            <button onClick={cancel}>{t("Check sessions", "核对会话")}</button>
          )}
          {native &&
            ready &&
            (editing ? (
              <button
                className="primary"
                disabled={
                  !editing.name.trim() ||
                  /[\p{Cc}\p{Bidi_Control}]/u.test(editing.name) ||
                  Array.from(editing.name.trim()).length > 128 ||
                  !available(native, editing)
                }
                onClick={() =>
                  void run({
                    action: "save",
                    profile: { ...editing, name: editing.name.trim() },
                  })
                }
              >
                {t("Save Codex profile", "保存 Codex 配置")}
              </button>
            ) : (
              notice !== "verified" && (
                <button
                  className={manage || !allowCreate ? "primary" : undefined}
                  disabled={!canChoose}
                  onClick={() =>
                    profile && void run({ action: "select", profile })
                  }
                >
                  {t("Use profile", "选用配置")}
                </button>
              )
            ))}
          {ready && allowCreate && !manage && !editing && (
            <button
              className="primary"
              disabled={!canChoose}
              onClick={() => void createSession()}
            >
              {t("Create private session", "创建私有会话")}
            </button>
          )}
        </div>
      </fieldset>
    </section>
  );
}
