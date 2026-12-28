import { NativeHistories } from "./NativeHistories";
import { useEffect, useRef, useState } from "react";
import { displayName } from "./administration";
import type { Copy } from "./Access";
import type { Snapshot } from "./sessions";
import { WriterWarning } from "./Worktrees";
import { Failure, IdentityChanged, type Identity } from "./api";
import {
  agentNames,
  available,
  createNative,
  discover,
  matching,
  type Choice,
  type Native,
  type Profile,
  type Provider,
  type Target,
} from "./native";

function defaults(native: Native): Profile | undefined {
  const model = native.models[0];
  if (model && native.status === "ready")
    return {
      slot: 0,
      revision:
        native.provider === "codex"
          ? 0
          : (model.serviceRevision ?? native.revision),
      serviceRevision:
        native.provider === "codex" ? model.serviceRevision : undefined,
      name: agentNames[native.provider],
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
  const changed =
    model &&
    (native.provider === "codex"
      ? model.serviceRevision !== profile.serviceRevision
      : model.serviceRevision !== undefined &&
        model.serviceRevision !== profile.revision);
  return (
    <div className="model-fields">
      {native.agyRoleCheckFailed && (
        <p role="status">
          {t(
            "Cannot verify AGY roles. Check agy agent on the host, then check again.",
            "无法核实角色。请在主机检查 agy agent 后复查。",
          )}
        </p>
      )}
      {native.provider === "agy" &&
        (native.agyAgents.length > 0 || profile.revision !== 0) && (
          <label>
            {t("AGY agent", "AGY 角色")}
            <select
              value={profile.revision}
              onChange={(e) =>
                change({ ...profile, revision: Number(e.target.value) })
              }
            >
              <option value={0}>{t("Default agent", "默认角色")}</option>
              {profile.revision !== 0 &&
                !native.agyAgents.some(
                  (a) => a.revision === profile.revision,
                ) && (
                  <option disabled value={profile.revision}>
                    {t("Agent unavailable", "原角色不可用")}
                  </option>
                )}
              {native.agyAgents.map((a) => (
                <option key={a.revision} value={a.revision}>
                  {a.name}
                </option>
              ))}
            </select>
          </label>
        )}
      <label>
        {t("Model", "模型")}
        <select
          value={changed ? "" : profile.model}
          onChange={(e) => {
            const next = native.models.find((m) => m.id === e.target.value);
            if (next)
              change({
                ...profile,
                model: next.id,
                revision:
                  native.provider === "codex"
                    ? profile.revision
                    : (next.serviceRevision ?? profile.revision),
                serviceRevision:
                  native.provider === "codex"
                    ? next.serviceRevision
                    : undefined,
                effort: next.defaultEffort,
              });
          }}
        >
          {changed && (
            <option disabled value="">
              {t(
                "Service changed. Select a model again.",
                "服务已变更，请重新选择模型。",
              )}
            </option>
          )}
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
        {native.provider === "pi" || native.provider === "rpi"
          ? t("Thinking level", "思考等级")
          : t("Reasoning effort", "推理强度")}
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
  profilesOnly,
  user,
  target,
  t,
  cancel,
  checkSessions,
  denied,
  managing,
  opened,
  allowCreate,
  branch,
  overlap,
}: {
  profilesOnly?: Provider;
  branch: string | null;
  overlap: boolean;
  user: Identity;
  target: Target;
  t: Copy;
  cancel: () => void;
  checkSessions: () => void;
  managing: (value: boolean | "history") => void;
  denied: (error: unknown) => void;
  opened: (room: Snapshot) => void;
  allowCreate: boolean;
}) {
  const [provider, setProvider] = useState<Provider>(profilesOnly ?? "codex");
  const [choosing, chooseProfile] = useState(!!profilesOnly);
  const createAllowed = allowCreate && !choosing;
  const [title, setTitle] = useState("");
  const rpi = provider === "rpi" || provider === "pi";
  const fixed = provider !== "codex";
  const name = agentNames[provider];
  const agents: Provider[] = [
    "codex",
    "rpi",
    "pi",
    "claude",
    "agy",
    "grok",
    "acp",
  ];
  const [native, setNative] = useState<Native>();
  const [profile, setProfile] = useState<Profile>();
  const [editing, setEditing] = useState<Profile>();
  const [notice, setNotice] = useState<Notice>();
  const [busy, setBusy] = useState<false | "create" | "check">("check");
  const active = useRef<AbortController>(null);
  const [history, showHistory] = useState(false);
  const [manage, setManage] = useState(false);
  useEffect(() => {
    managing(history ? "history" : manage);
    return () => managing(false);
  }, [history, manage, managing]);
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
  const selectedAgent = useRef<HTMLButtonElement>(null);
  const recheck = useRef<HTMLButtonElement>(null);
  const restoreAgent = useRef(false);

  function select(next: Profile) {
    if (fixed && notice === "creationUnknown") return;
    setNotice(undefined);
    setProfile(next);
    setEditing(undefined);
  }
  async function createSession() {
    if (busy || !native || !profile || !createAllowed || !canChoose) return;
    const controller = new AbortController();
    active.current = controller;
    setBusy("create");
    let creating = false;
    try {
      const verified =
        fixed || notice === "verified"
          ? native
          : await discover(user, target, controller.signal, provider, {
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
      const room = await createNative(
        user,
        target,
        verified,
        profile,
        controller.signal,
        title,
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
  async function run(change?: Choice, agent = provider) {
    active.current?.abort();
    restoreAgent.current = !change && (agent !== provider || !!native);
    const controller = new AbortController();
    active.current = controller;
    setBusy("check");
    setNotice(undefined);
    if (agent !== provider) {
      setProvider(agent);
      setNative(undefined);
      setProfile(undefined);
      setEditing(undefined);
    }
    try {
      const next = await discover(
        user,
        target,
        controller.signal,
        agent,
        change,
      );
      if (controller.signal.aborted) return;
      setNative(next);
      setEditing(undefined);
      if (
        (agent === "pi" || agent === "rpi" || agent === "agy") &&
        agent === provider &&
        profile
      ) {
        if (!available(next, profile)) setNotice("stale");
        return;
      }
      if (agent !== "codex" || agent !== provider) {
        setProfile(defaults(next));
        return;
      }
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
        if (change.action === "select") {
          setManage(false);
          chooseProfile(false);
        }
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
    else if (restoreAgent.current && document.activeElement === document.body)
      (selectedAgent.current ?? recheck.current)?.focus();
    restoreAgent.current = false;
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
    startupFailed: rpi
      ? t(
          `Could not start ${name}. Check its model and access on the host, then recheck.`,
          `无法启动 ${name}。请核对主机上的模型和访问权限后重新检测。`,
        )
      : t(
          `Could not start ${name}. Check the host login and recheck this profile.`,
          `无法启动 ${name}。请核对主机登录状态并重新检测配置。`,
        ),
    stale:
      provider === "acp"
        ? t(
            "Check the current ACP profile and available slots. Archive a finished ACP session to release its slot, then recheck.",
            "请核对 ACP 配置和可用名额。可归档已结束的 ACP 会话释放名额，再重新检测。",
          )
        : t(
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
  const loginHelp =
    provider === "acp"
      ? t(
          "Check the peer and its model on the host and recheck.",
          "请检查主机上的 ACP 对端与模型，再重新检测。",
        )
      : provider === "grok"
        ? t(
            "Run grok login on the service host, then recheck. Keep credentials on the host.",
            "请在服务主机运行 grok login 登录后重新检测。凭据留在主机上。",
          )
        : provider === "agy"
          ? t(
              "Sign in with agy login on the service host, then recheck. Keep credentials on the host.",
              "请在服务主机运行 agy login 登录后重新检测。凭据留在主机上。",
            )
          : provider === "claude"
            ? t(
                "Ask the service administrator to configure a Claude Code token or API key on the host, then recheck. Keep credentials on the host.",
                "请让服务管理员在主机上配置 Claude Code 令牌或 API 密钥，再重新检测。凭据留在主机上。",
              )
            : t(
                "Configure the model service or run codex login as the service account on the execution host, then select Recheck. Keep credentials on that host.",
                "请以服务账号在执行主机配置模型服务或运行 codex login，然后回到此处点击“重新检测”。凭据留在主机上。",
              );
  const status = {
    ready:
      rpi || provider === "codex" || provider === "grok" || provider === "acp"
        ? t("Ready", "就绪")
        : t("Signed in", "已登录"),
    missingModel: t(
      `No model available. Configure a model for ${name} on the execution host as the service account, then select Recheck.`,
      `没有可用模型。请以服务账号在执行主机上为 ${name} 配置模型，然后点击“重新检测”。`,
    ),
    missing:
      provider === "acp"
        ? t(
            "Ask the host administrator to configure an ACP program, peer and model, then recheck.",
            "请让主机管理员配置 ACP 程序、对端和模型，再重新检测。",
          )
        : t(
            `${name} is missing. Ask the host administrator to install it for the service account.`,
            `未找到 ${name}，请主机管理员为服务账号安装。`,
          ),
    signedOut: t(`${name} is signed out. `, `${name} 尚未登录。`) + loginHelp,
    unsupportedLogin:
      t(
        `This ${name} login method is unsupported. `,
        `不支持当前的 ${name} 登录方式。`,
      ) + loginHelp,
    unsupported:
      provider === "codex"
        ? t(
            "Check the Codex provider on the host. Use native sign-in or host credential storage. The service cannot inherit custom environment keys. Then recheck.",
            "请在主机上核对 Codex 服务，使用原生登录或主机凭据存储。服务无法继承自定义环境密钥。请修复后重新检测。",
          )
        : t(
            `This ${name} configuration is unsupported. Ask the host administrator to check the launch settings.`,
            `此 ${name} 配置不受支持。请主机管理员检查启动设置。`,
          ),
    unavailable: rpi
      ? t(
          `${name} is unavailable. Check the model and host connection, then recheck.`,
          `${name} 不可用，请检查模型和主机连接后重新检测。`,
        )
      : t(
          `${name} could not report its models. Check the host connection and recheck.`,
          `无法获取 ${name} 模型，请检查主机连接后重新检测。`,
        ),
  };
  const config = provider === "grok" ? native?.grokHost : undefined;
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
  if (history)
    return (
      <NativeHistories
        t={t}
        user={user}
        target={target}
        cancel={() => showHistory(false)}
        opened={opened}
        denied={denied}
      />
    );
  return (
    <section
      className="setup native-setup"
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          if (!busy && !event.nativeEvent.isComposing) back();
        }
      }}
    >
      <h2 ref={heading} tabIndex={-1}>
        {manage || choosing
          ? t("Agent and model", "Agent 与模型")
          : t("New session in ", "新建会话 · ")}
        {!manage && !choosing && <bdi>{displayName(target.name)}</bdi>}
      </h2>
      <p>
        {manage || choosing ? (
          <>
            {displayName(target.name)} ·{" "}
            {t("For new sessions only", "只对新会话生效")}
          </>
        ) : (
          t("Private session · Only you", "私有会话 · 仅自己可见")
        )}
      </p>
      {allowCreate &&
        !profilesOnly &&
        !manage &&
        !target.managed &&
        !editing && (
          <button disabled={!!busy} onClick={() => showHistory(true)}>
            {t("Restore native history", "恢复原生历史")}
          </button>
        )}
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
          {busy === "create"
            ? t("Creating a private session…", "正在创建私有会话…")
            : t(
                `Checking the execution host and available ${name} models…`,
                `正在核对执行主机和可用的 ${name} 模型…`,
              )}
        </p>
      )}
      <fieldset disabled={busy && !!native}>
        {native && (
          <>
            <div className="caption">
              {t("Execution host · Workspace", "执行主机 · 工作区")}
            </div>
            <div className="line">
              <bdi>{native.host}</bdi> / <code>{native.root}</code>
              <small>
                {branch ??
                  (native.git
                    ? t("Git repository", "Git 仓库")
                    : t("Directory", "普通目录"))}
              </small>
              {allowCreate &&
                !profilesOnly &&
                !manage &&
                (native.git || branch) && (
                  <button
                    onClick={() => {
                      location.hash =
                        "#project/" +
                        target.id +
                        "/worktrees/" +
                        target.workspaceId;
                    }}
                  >
                    {t("Choose worktree", "选择工作树")}{" "}
                    <span aria-hidden="true">▾</span>
                  </button>
                )}
            </div>
            {overlap && !manage && !choosing && <WriterWarning t={t} />}
          </>
        )}
        <div className="caption">{t("Agent and profile", "Agent 与配置")}</div>
        <div className="rows agent-choices">
          {[provider, ...agents.filter((agent) => agent !== provider)].map(
            (agent) => {
              if (agent !== provider)
                return (
                  !manage &&
                  (allowCreate || profilesOnly) && (
                    <button
                      key={agent}
                      className="agent-option"
                      aria-pressed={false}
                      onClick={() => void run(undefined, agent)}
                    >
                      {agentNames[agent]}
                      <span>{t("Check models", "检测模型")}</span>
                    </button>
                  )
                );
              return defaultChoice ? (
                <button
                  key={agent}
                  ref={selectedAgent}
                  aria-pressed={selected === 0}
                  disabled={fixed && !canChoose}
                  onClick={() => select(defaultChoice)}
                >
                  {agentNames[agent]} {native?.version}
                  <span>
                    {status.ready}
                    {selected === 0 && <span aria-hidden="true"> ✓</span>}
                  </span>
                </button>
              ) : (
                <div key={agent} className="line">
                  {agentNames[agent]} {native?.version}
                  {native && <span role="status">{status[native.status]}</span>}
                </div>
              );
            },
          )}
          {native?.profiles.map((p) => (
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
        {config && (
          <details className="notice">
            <summary>{t("Grok host configuration", "Grok 主机配置")}</summary>
            <p>
              {config.projectTrusted
                ? t("Project trusted by Grok", "Grok 已信任此项目")
                : t("Project not trusted by Grok", "Grok 未信任此项目")}
            </p>
            <p>
              {t("Instructions", "指令")} {config.instructions} ·{" "}
              {t("Agents", "Agent")} {config.agents} · {t("Plugins", "插件")}{" "}
              {config.plugins} · MCP {config.mcp} · {t("Skills", "技能")}{" "}
              {config.skills} · {t("Hooks", "钩子")} {config.hooks}
            </p>
            <p>
              {t(
                "These counts describe configuration only. Run grok inspect in this directory on the host, then recheck here.",
                "计数只反映配置。请在主机的该目录运行 grok inspect，然后在此重新检测。",
              )}
            </p>
          </details>
        )}
        <div className="actions">
          <button
            ref={recheck}
            disabled={!!busy || (fixed && notice === "creationUnknown")}
            onClick={() => void run()}
          >
            {t("Recheck", "重新检测")}
          </button>
          {ready && provider === "acp" && profile && (
            <span className="peer-model">
              <bdi>{profile.model}</bdi> · {profile.effort}
            </span>
          )}
          {ready && !fixed && !manage && (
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
        {native && ready && provider !== "acp" && (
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
              (profile.slot === 0 &&
              (!fixed ||
                provider === "agy" ||
                provider === "grok" ||
                rpi ||
                (provider === "claude" &&
                  selectedModel &&
                  selectedModel.efforts.length > 1)) ? (
                <Models
                  native={native}
                  profile={profile}
                  t={t}
                  change={select}
                />
              ) : (
                <div className="notice">
                  {t("Effective model", "生效模型")} · {profile.model} ·{" "}
                  {rpi && t("Thinking level · ", "思考等级 · ")}
                  {profile.effort}
                </div>
              ))
            )}
          </>
        )}
        {ready && selectedModel && (
          <p
            className={
              provider === "acp"
                ? "capabilities peer-capabilities"
                : "capabilities"
            }
          >
            <strong>
              {provider === "acp"
                ? t("Text only", "仅文本")
                : t("Model inputs", "模型输入") +
                  " · " +
                  selectedModel.inputs
                    .map((i) => inputNames[i])
                    .join(t(", ", "、"))}
            </strong>{" "}
            {provider === "rpi" && !native?.workspaceTools
              ? t(
                  "Chat only. Check the RPi permission hook on Linux and recheck the host.",
                  "仅对话。请检查 Linux 主机的 RPi 审批扩展后重新检测。",
                )
              : rpi && !native?.workspaceTools
                ? t(
                    "Chat only on this host. Check Linux user namespaces, bubblewrap, Python 3, Bash and Node, then recheck the host.",
                    "此主机目前仅可对话。请检查 Linux 用户命名空间、bubblewrap、Python 3、Bash 和 Node 后重新检测。",
                  )
                : provider === "acp"
                  ? t(
                      "Permission requests denied. The host checks the model setting at creation. Without history loading, start a new session after disconnecting.",
                      "自动拒绝权限请求。创建时核对主机模型配置。对端不支持加载历史时，断开后请新建会话。",
                    )
                  : provider === "pi"
                    ? t(
                        "Pi SDK · Steer and Follow-up are available during a turn. Workspace tools require approval.",
                        "Pi SDK · 运行期间可引导或追加后续输入。工作区工具需经审批。",
                      )
                    : provider === "grok"
                      ? t(
                          "Check /status for tools. Host rules may allow edits, commands, other files or network access. Operations needing approval stop. If login or history changes, start a new session.",
                          "用 /status 查看工具支持。主机规则可能允许编辑、运行命令、访问其他文件或网络。需要审批时操作会停止。登录或历史发生变化后请新建会话。",
                        )
                      : provider === "agy"
                        ? t(
                            "Check /status for tool support. Host rules may allow edits, commands, other files or network access. Requests needing approval are denied. Resume with the same host account.",
                            "用 /status 查看工具支持。主机规则可能允许编辑、运行命令、访问其他文件或网络。需要审批时会被拒绝。请用同一主机账号接续会话。",
                          )
                        : provider === "claude"
                          ? t(
                              "Review file operations and answer questions here. Check /status for shell availability. Start a new session after a server restart.",
                              "可审批文件操作、回答问题。用 /status 查看命令执行能力。服务重启后请新建会话。",
                            )
                          : rpi
                            ? t(
                                `${name} tools need approval. Host commands and MCP can reach other files and the network.`,
                                `${name} 工具需经审批。主机命令和 MCP 可访问其他文件和网络。`,
                              )
                            : t(
                                "Setup sends no message and grants no file or tool access.",
                                "设置不会发送消息，也不会授予文件或工具访问权限。",
                              )}
          </p>
        )}
        {ready && createAllowed && !manage && !editing && (
          <label className="session-name">
            {t("Session title (optional)", "会话标题（可选）")}
            <input
              value={title}
              maxLength={128}
              autoComplete="off"
              onChange={(event) =>
                setTitle(
                  event.target.value.replace(/[\p{Cc}\p{Bidi_Control}]/gu, ""),
                )
              }
            />
          </label>
        )}
        <div className="foot">
          <button onClick={back}>{t("Cancel", "取消")}</button>
          {notice === "creationUnknown" && (
            <button onClick={checkSessions}>
              {t("Check sessions", "核对会话")}
            </button>
          )}
          {choosing && fixed && ready && (
            <button
              className="primary"
              disabled={!canChoose}
              onClick={() => chooseProfile(false)}
            >
              {t("Use profile", "选用配置")}
            </button>
          )}
          {native &&
            ready &&
            !fixed &&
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
                  className={manage || !createAllowed ? "primary" : undefined}
                  disabled={!canChoose}
                  onClick={() =>
                    profile && void run({ action: "select", profile })
                  }
                >
                  {t("Use profile", "选用配置")}
                </button>
              )
            ))}
          {ready && createAllowed && !manage && !editing && (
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
