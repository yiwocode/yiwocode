import { useEffect, useRef, useState, type FormEvent } from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import {
  authorize,
  changes,
  loadSettings,
  projectedLimit,
  saveSettings,
  type Draft,
  type Key,
  type Field,
  type Changes,
  type SettingsView,
} from "./settings";

function labels(t: Copy) {
  return {
    activeTurns: t("Active turns", "并行轮次"),
    residentAgents: t("Resident agents", "常驻实例"),
    idleMinutes: t("Idle minutes", "空闲分钟数"),
    disconnect: t("Last controller leaves", "最后一个控制端离开"),
    disconnectGraceSeconds: t("Grace seconds", "宽限秒数"),
    approval: t("Approval policy", "审批策略"),
    approvalTimeoutMinutes: t("Approval timeout in minutes", "审批超时分钟数"),
    restart: t("Restart policy", "重启策略"),
    history: t("History retention", "历史保留"),
    nextAdmission: t("Next admission", "下次调度"),
    nextIdleCheck: t("Next idle check", "下次空闲检查"),
    lastDisconnect: t("Last disconnect", "最后一个控制端断开时"),
    nextApproval: t("Next approval", "下次发出审批时"),
    nextRestart: t("Next restart", "下次重启"),
    fixed: t("Read only", "只读"),
  };
}
function display(value: string | number | null, t: Copy) {
  if (value === null) return t("Inactive", "未启用");
  if (typeof value === "number") return value;
  const names: Record<string, string> = {
    continue: t("Continue", "继续运行"),
    interrupt: t("Interrupt after grace", "宽限期后中断"),
    wait: t("Keep waiting", "保持等待"),
    deny: t("Deny on timeout", "超时拒绝"),
    resumeRecoverable: t("Resume recoverable work", "恢复可恢复的工作"),
    historyOnly: t("History only", "仅恢复历史"),
    longTerm: t("Long term", "长期"),
  };
  return names[value];
}
function impact(key: Key, value: number | string, t: Copy) {
  switch (key) {
    case "activeTurns":
    case "residentAgents":
      return t(
        "Host limits still apply. Lower limits can delay new turns. Running turns keep their slots.",
        "仍受主机上限约束。降低上限可能让新轮次等待，不会中断运行中的轮次。",
      );
    case "idleMinutes":
      return t(
        "Already idle, recoverable agents may be reclaimed at the next check.",
        "下次检查可能回收已经空闲且可恢复的实例。",
      );
    case "disconnect":
    case "disconnectGraceSeconds":
      return t(
        "With interrupt enabled, losing the last controlling subscription can stop a running turn after grace. HTTP polling alone does not count.",
        "启用中断后，最后一个控制订阅离开且宽限期结束，运行中的轮次可能被中断。仅 HTTP 轮询不算在线。",
      );
    case "approval":
    case "approvalTimeoutMinutes":
      return t(
        "Timeouts only apply to new approvals in deny mode. An expired request can interrupt its turn.",
        "超时仅适用于拒绝模式下的新审批。过期请求可能导致轮次中断。",
      );
    case "restart":
      return value === "historyOnly"
        ? t(
            "Pending work will stay paused after restart. Unknown attempts are never retried.",
            "重启后旧的待派发工作将暂停。不会重试结果未知的操作。",
          )
        : t(
            "Previously paused work may run after restart. Check the queue first. Unknown attempts are never retried.",
            "重启后可能运行之前暂停的工作。请先核对队列。不会重试结果未知的操作。",
          );
    case "history":
      return "";
  }
}
function Setting({
  item,
  draft,
  change,
  t,
}: {
  item: Field;
  draft: Draft;
  change: (v: string | null | undefined) => void;
  t: Copy;
}) {
  const { key, value, initial, effective, limits, activation } = item;
  const label = labels(t)[key],
    input = draft[key];
  const selected = input === null ? initial : (input ?? value);
  const hint = "policy-" + key;
  return (
    <div className="policy-row">
      <div>
        <strong>{label}</strong>
        <div id={hint}>
          <span>
            {t("Default", "默认")} {display(initial, t)}
            {"min" in limits && (
              <>
                {" "}
                · {t("Range", "范围")} {limits.min}–{limits.max}
                {limits.host !== null && (
                  <>
                    {" "}
                    · {t("Host limit", "主机上限")} {limits.host}
                  </>
                )}
              </>
            )}
          </span>
          <span>{labels(t)[activation]}</span>
          <span>
            {t("Saved", "已保存")} · {display(value, t)}
          </span>
          <span>
            {t("Effective", "已生效")} · {display(effective, t)}
          </span>
        </div>
      </div>
      {item.editable && (
        <div>
          {"choices" in limits ? (
            <select
              aria-label={label}
              aria-describedby={hint}
              value={selected}
              onChange={(e) => change(e.target.value)}
            >
              {limits.choices.map((c) => (
                <option key={c} value={c}>
                  {display(c, t)}
                </option>
              ))}
            </select>
          ) : (
            <input
              aria-label={label}
              aria-describedby={hint}
              type="number"
              required
              min={limits.min}
              max={limits.max}
              step={1}
              value={selected}
              onChange={(e) => change(e.target.value)}
            />
          )}
          {"host" in limits &&
            limits.host !== null &&
            typeof initial === "number" &&
            limits.host > initial &&
            !item.overridden && (
              <button
                type="button"
                aria-label={
                  t("Use default as limit · ", "固定为默认上限 · ") + label
                }
                aria-pressed={input === String(initial)}
                onClick={() => change(String(initial))}
              >
                {t("Use default as limit", "固定为默认上限")} · {initial}
              </button>
            )}
          {input === null ? (
            <button type="button" onClick={() => change(undefined)}>
              {t("Undo reset", "撤销重置")}
            </button>
          ) : (
            <button
              type="button"
              aria-label={t("Reset ", "重置") + label}
              disabled={!item.overridden && input === undefined}
              onClick={() => change(item.overridden ? null : undefined)}
            >
              {t("Reset", "重置")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
type Notice =
  | "denied"
  | "conflict"
  | "unknown"
  | "credentials"
  | "saved"
  | "refreshed"
  | "invalid"
  | "failed";
function notice(name: Notice, t: Copy) {
  return {
    denied: t(
      "Administrator access required. Check your sign-in.",
      "需要管理员权限。请检查登录状态。",
    ),
    conflict: t(
      "Conflict. Your draft is here. Compare it with the latest saved and effective values before reviewing again.",
      "设置冲突。已保留草稿，请对照最新保存值和生效值重新复核。",
    ),
    unknown: t(
      "Save outcome unknown. Reload settings and verify the saved values before editing. No automatic retry.",
      "保存结果未知。请重新读取设置并核对保存值，再继续编辑。不会自动重试。",
    ),
    credentials: t(
      "Verification failed. Check your sign-in and credentials.",
      "验证失败。请检查登录状态和凭据。",
    ),
    refreshed: t(
      "Draft retained. Check the saved values before reviewing.",
      "已保留草稿，请先核对保存值。",
    ),
    saved: t("Settings saved", "设置已保存"),
    invalid: t(
      "Check the changed values and their limits.",
      "请检查修改值及允许范围。",
    ),
    failed: t(
      "Cannot verify settings. Reload to continue.",
      "无法核实设置，请重新读取。",
    ),
  }[name];
}

export function Settings({ user, t }: { user: Identity; t: Copy }) {
  const composing = useRef(false);
  const modal = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const reviewButton = useRef<HTMLButtonElement>(null);
  const operation = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false);
  const [view, setView] = useState<SettingsView>();
  const [draft, setDraft] = useState<Draft>({});
  const [plan, setPlan] = useState<Changes>();
  const [status, setStatus] = useState<Notice>();
  useEffect(() => () => operation.current?.abort(), []);
  function focus() {
    requestAnimationFrame(() => heading.current?.focus());
  }
  function change(key: Key, value: string | null | undefined) {
    const next = { ...draft };
    if (value === undefined) delete next[key];
    else next[key] = value;
    setDraft(next);
    setStatus(undefined);
  }
  function review(e: FormEvent) {
    e.preventDefault();
    if (!view || composing.current) return;
    try {
      const next = changes(view.fields, draft);
      if (!Object.keys(next).length) {
        setStatus("invalid");
        focus();
        return;
      }
      setStatus(undefined);
      setPlan(next);
    } catch {
      setStatus("invalid");
    }
    focus();
  }
  async function run(credentials?: FormData) {
    if (operation.current) return;
    const controller = new AbortController();
    const { signal } = controller;
    operation.current = controller;
    setBusy(true);
    setStatus(undefined);
    let writing = false;
    let verifying = Boolean(credentials);
    try {
      if (credentials && view && plan) {
        const token = await authorize(user, credentials, signal);
        signal.throwIfAborted();
        verifying = false;
        // A restart may change host limits without advancing the saved
        // revision. Other writers are still guarded by If-Match.
        const fresh = await loadSettings(user, signal);
        if (signal.aborted) return;
        if (
          fresh.revision === view.revision &&
          JSON.stringify(fresh.fields) !== JSON.stringify(view.fields)
        ) {
          setView(fresh);
          setStatus("conflict");
          return;
        }
        writing = true;
        const result = await saveSettings(
          user,
          view.revision,
          plan,
          token,
          signal,
        );
        if (signal.aborted) return;
        setView(result);
        setDraft({});
        setStatus("saved");
      } else {
        const fresh = await loadSettings(user, signal);
        if (signal.aborted) return;
        setView(fresh);
        if (Object.keys(draft).length)
          setStatus(
            view && fresh.revision !== view.revision ? "conflict" : "refreshed",
          );
      }
    } catch (error) {
      if (signal.aborted) return;
      const code = error instanceof Failure ? error.status : 0;
      if (writing && code === 409) {
        try {
          const latest = await loadSettings(user, signal);
          if (signal.aborted) return;
          setView(latest);
          setStatus("conflict");
        } catch {
          if (!signal.aborted) {
            setView(undefined);
            setStatus("failed");
          }
        }
      } else {
        setView(undefined);
        if (code === 403 || code === 401) {
          setDraft({});
          setStatus(verifying ? "credentials" : "denied");
        } else
          setStatus(writing ? "unknown" : verifying ? "credentials" : "failed");
      }
    } finally {
      if (operation.current === controller) {
        operation.current = null;
        setBusy(false);
        setPlan(undefined);
        focus();
      }
    }
  }
  function confirm(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (composing.current) return;
    const credentials = new FormData(e.currentTarget);
    e.currentTarget.reset();
    void run(credentials);
  }
  const title = t("Server settings", "服务器设置");
  return (
    <>
      <button
        id="server-settings"
        onClick={() => {
          modal.current?.showModal();
          void run();
        }}
      >
        {title}
      </button>
      <dialog
        className="policy"
        aria-labelledby="policy-title"
        ref={modal}
        onCancel={(e) => {
          if (busy) e.preventDefault();
        }}
        onCompositionStart={() => {
          composing.current = true;
        }}
        onCompositionEnd={() => {
          composing.current = false;
        }}
        onBlur={() => {
          composing.current = false;
        }}
        onClose={() => {
          composing.current = false;
          setView(undefined);
          setDraft({});
          setPlan(undefined);
          setStatus(undefined);
        }}
      >
        <h2 id="policy-title" tabIndex={-1} ref={heading}>
          {plan ? t("Review impact", "复核影响") : title}
        </h2>
        <p>
          {user.username} · {location.host} · {user.serverId}
        </p>
        {view && (
          <strong>
            {t("Server · Revision ", "服务级 · 版本 ")}
            {view.revision}
          </strong>
        )}
        {view && !plan && (
          <p>
            {t(
              "Last successful settings check · Service ready · Browser connection",
              "上次成功读取设置时 · 服务就绪 · 浏览器连接",
            )}{" "}
            {location.protocol === "https:" ? "HTTPS" : "HTTP"}
          </p>
        )}
        {status && (
          <p role={status === "saved" ? "status" : "alert"}>
            {notice(status, t)}
          </p>
        )}
        {busy && <p role="status">{t("Checking…", "正在核对…")}</p>}
        <fieldset disabled={busy}>
          {view && plan ? (
            <form onSubmit={confirm}>
              {view.fields.map((field) => {
                const next = plan[field.key];
                if (next === undefined) return null;
                const value = next ?? field.initial;
                const limit = projectedLimit(field, next);
                return (
                  <section key={field.key}>
                    <h3>
                      {labels(t)[field.key]} · {labels(t)[field.activation]}
                    </h3>
                    <strong>
                      {display(field.value, t)} → {display(value, t)}{" "}
                      {next === null && t("(reset)", "（重置）")}
                    </strong>
                    {limit !== undefined && (
                      <p>
                        {t("Current limit", "当前上限")} · {field.effective} →{" "}
                        <strong>
                          {t("Projected limit", "预计上限")} · {limit}
                        </strong>
                      </p>
                    )}
                    <p>{impact(field.key, value, t)}</p>
                  </section>
                );
              })}
              <label>
                {t("Current password", "当前密码")}
                <input
                  name="password"
                  type="password"
                  autoComplete="current-password"
                  required
                  maxLength={512}
                />
              </label>
              <label>
                {t(
                  "If enabled, enter a verification or recovery code",
                  "已启用双因素时请输入验证码或恢复码",
                )}
                <input
                  type="password"
                  name="factor"
                  autoComplete="one-time-code"
                  maxLength={128}
                />
              </label>
              <button
                type="button"
                onClick={() => {
                  setPlan(undefined);
                  requestAnimationFrame(() => reviewButton.current?.focus());
                }}
              >
                {t("Edit draft", "返回编辑")}
              </button>
              <button className="primary">
                {t("Confirm and save", "确认并保存")}
              </button>
            </form>
          ) : (
            <>
              {view && (
                <form onSubmit={review}>
                  {view.fields.map((item) => (
                    <Setting
                      key={item.key}
                      item={item}
                      draft={draft}
                      change={(v) => change(item.key, v)}
                      t={t}
                    />
                  ))}
                  <button
                    className="primary"
                    disabled={!Object.keys(draft).length}
                    ref={reviewButton}
                  >
                    {t("Review changes", "复核更改")}
                  </button>
                </form>
              )}
              <button onClick={() => void run()}>
                {t("Reload settings", "重新读取设置")}
              </button>
              {Object.keys(draft).length > 0 && (
                <button
                  onClick={() => {
                    setDraft({});
                    setStatus(undefined);
                  }}
                >
                  {t("Discard draft", "丢弃草稿")}
                </button>
              )}
            </>
          )}
          <button onClick={() => modal.current?.close()}>
            {t("Close settings", "关闭设置")}
          </button>
        </fieldset>
      </dialog>
    </>
  );
}
