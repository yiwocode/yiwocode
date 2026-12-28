import { createContext, useContext, useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";

export type ThinkingMode = "compact" | "fixed" | "status";
export const ChangeThinking = createContext<(mode: ThinkingMode) => void>(
  () => {},
);
export const ThinkingPreference = createContext<ThinkingMode>("compact");
type Presentation = {
  theme: string;
  zh: boolean;
  enter: boolean;
  thinking: ThinkingMode;
};
export const EnterSends = createContext(false);
export function EnterHelp({ t }: { t: Copy }) {
  return useContext(EnterSends)
    ? t(
        "Enter sends idle text · Shift + Enter inserts a new line. Use buttons for files or running work.",
        "空闲时 Enter 发送文本，Shift + Enter 换行。附件或运行中的操作请使用按钮。",
      )
    : t("Enter inserts a new line", "Enter 换行");
}

async function storageKey(owner: string) {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(owner),
  );
  return (
    "yiwo.appearance." +
    Array.from(new Uint8Array(digest), (b) =>
      b.toString(16).padStart(2, "0"),
    ).join("")
  );
}
function load(key: string): Presentation | undefined {
  let data;
  try {
    data = JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return undefined;
  }
  if (
    data &&
    ["dark", "light", "system"].includes(data.theme) &&
    typeof data.zh === "boolean" &&
    typeof data.enter === "boolean"
  )
    return {
      theme: data.theme,
      zh: data.zh,
      enter: data.enter,
      thinking:
        data.thinking === "fixed" || data.thinking === "status"
          ? data.thinking
          : "compact",
    };
}

export function usePresentation(owner: string) {
  const [choices, setChoices] = useState(() => new Map<string, Presentation>());
  const [unavailable, setUnavailable] = useState<string>();
  const [stored, setStored] = useState<{
    owner: string;
    key: string;
    value: Presentation | undefined;
  }>();
  useEffect(() => {
    if (!owner) return;
    let current = true;
    void storageKey(owner)
      .then((key) => {
        if (current) setStored({ owner, key, value: load(key) });
      })
      .catch(() => {
        if (current) {
          setStored(undefined);
          setUnavailable(owner);
        }
      });
    return () => {
      current = false;
    };
  }, [owner]);
  const saved = stored?.owner === owner ? stored : undefined;
  const value = choices.get(owner) ??
    saved?.value ?? {
      theme: "system",
      zh: navigator.language.startsWith("zh"),
      enter: false,
      thinking: "compact" as const,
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
  function save(next: Presentation) {
    if (!saved) return false;
    try {
      localStorage.setItem(saved.key, JSON.stringify(next));
    } catch {
      return false;
    }
    choose(next);
    return true;
  }
  return {
    value,
    choose,
    save,
    ready: !!saved || unavailable === owner || choices.has(owner),
  };
}

function editor() {
  return document.querySelector<HTMLTextAreaElement>(
    '.panes[data-focused="second"] [data-secondary="true"] .composer textarea, .panes:not([data-focused="second"]) .conversation .composer textarea',
  );
}

export function openManagement(id: string) {
  const field = editor();
  const opener = document.activeElement;
  const selection =
    field &&
    ([
      field.selectionStart,
      field.selectionEnd,
      field.selectionDirection,
    ] as const);
  if (id === "session-profiles")
    field
      ?.closest("article")
      ?.querySelector<HTMLElement>('[data-action="session-profiles"]')
      ?.click();
  else document.getElementById(id)?.click();
  // Restoring a textarea through two modal transitions can leave DOM focus
  // without an editing selection. Resume the original editor after close.
  const destination = document.querySelector<HTMLDialogElement>("dialog:modal");
  if (!destination || !field || !selection) return;
  destination.addEventListener(
    "close",
    () => {
      if (
        !field.isConnected ||
        field.disabled ||
        document.querySelector("dialog:modal")
      )
        return;
      const current = document.activeElement;
      // After a layout change the opener can be hidden. Focus then stays
      // inside the closing dialog until the browser moves it to the body.
      if (
        current !== opener &&
        current !== document.body &&
        current !== field &&
        !destination.contains(current)
      )
        return;
      if (current === field) field.blur();
      field.focus({ preventScroll: true });
      field.setSelectionRange(...selection);
    },
    { once: true },
  );
}

export function Preferences({
  t,
  value,
  save,
}: {
  t: Copy;
  value: Presentation;
  save: (next: Presentation) => boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [open, show] = useState(false);
  const [editing, set] = useState(value);
  const [failed, warn] = useState(false);
  const [shortcuts, help] = useState(false);
  const [profiles, showProfiles] = useState(false);
  function dismiss() {
    dialog.current?.close();
    editor()?.focus({ preventScroll: true });
  }
  function go(id: string) {
    dialog.current?.close();
    openManagement(id);
  }
  return (
    <>
      <button
        id="workbench-settings"
        aria-haspopup="dialog"
        onClick={() => {
          set(value);
          help(false);
          show(true);
          warn(false);
          showProfiles(
            !!editor()
              ?.closest("article")
              ?.querySelector('[data-action="session-profiles"]'),
          );
          dialog.current?.showModal();
        }}
      >
        {t("Preferences", "偏好设置")}
      </button>
      <dialog
        className="policy preferences"
        data-theme={editing.theme}
        ref={dialog}
        aria-labelledby="preferences-title"
        onCancel={(e) => {
          e.preventDefault();
          dismiss();
        }}
        onClose={() => {
          if (!dialog.current?.open) show(false);
        }}
      >
        {open && (
          <>
            <button
              className="close-preferences"
              aria-label={t("Close settings", "关闭设置")}
              onClick={() => dismiss()}
            >
              ×
            </button>
            <nav className="manage-links" aria-label={t("Settings", "设置")}>
              <button onClick={dismiss}>
                {t("Back to workbench", "返回工作台")}
              </button>
              <button
                aria-current={!shortcuts ? "page" : undefined}
                onClick={() => help(false)}
              >
                {t("Appearance and input", "外观与输入")}
              </button>
              <button
                aria-current={shortcuts ? "page" : undefined}
                onClick={() => help(true)}
              >
                {t("Keyboard shortcuts", "键盘快捷键")}
              </button>
              <button onClick={() => go("switch-service")}>
                {t("Switch service", "切换服务")}
              </button>
              <button onClick={() => go("site-projects")}>
                {t("Projects", "项目")}
              </button>
              {profiles && (
                <button onClick={() => go("session-profiles")}>
                  {t("Agent and model profiles", "Agent 与模型配置")}
                </button>
              )}
              <button onClick={() => go("site-inbox")}>
                {t("Notifications", "通知与待办")}
              </button>
              <button onClick={() => go("site-admin")}>
                {t("Devices, members and audit", "设备、成员与审计")}
              </button>
              <button onClick={() => go("server-settings")}>
                {t("Server policy", "服务端策略")}
              </button>
            </nav>
            <h2 id="preferences-title">
              {shortcuts
                ? t("Keyboard shortcuts", "键盘快捷键")
                : t("Appearance and input", "外观与输入")}
            </h2>
            {shortcuts && (
              <>
                <p>
                  {t(
                    "Use ⌘ in place of Ctrl on macOS.",
                    "在 macOS 上使用 ⌘ 代替 Ctrl。",
                  )}
                </p>
                <dl className="shortcut-list">
                  <dt>Ctrl+K</dt>
                  <dd>
                    {t(
                      "Search projects. In a conversation, also search sessions and actions.",
                      "搜索项目。在会话中还可搜索会话与操作。",
                    )}
                  </dd>
                  <dt>Shift+Enter</dt>
                  <dd>
                    {t(
                      "Open a session search result in split view",
                      "将搜索到的会话在分栏打开",
                    )}
                  </dd>
                  <dt>Ctrl+Shift+M</dt>
                  <dd>{t("Choose model and effort", "选择模型与思考强度")}</dd>
                  <dt>Ctrl+Shift+↑ / ↓</dt>
                  <dd>
                    {t(
                      "Switch eligible Agents in the model picker",
                      "在模型面板切换可用 Agent",
                    )}
                  </dd>
                  <dt>Alt+N</dt>
                  <dd>{t("New session", "新建会话")}</dd>
                  <dt>Enter</dt>
                  <dd>
                    <EnterHelp t={t} />
                  </dd>
                  <dt>Esc</dt>
                  <dd>{t("Dismiss a menu", "收起菜单")}</dd>
                </dl>
              </>
            )}
            <section hidden={shortcuts}>
              <p>
                {t(
                  "Saved in this browser for this account.",
                  "仅为此账号保存在本浏览器中。",
                )}
              </p>
              <div
                className="theme-choices"
                role="group"
                aria-label={t("Appearance", "外观")}
              >
                {(["system", "light", "dark"] as const).map((key, index) => (
                  <button
                    key={key}
                    data-theme={key}
                    className="appearance-preview"
                    aria-pressed={editing.theme === key}
                    onClick={() => set({ ...editing, theme: key })}
                  >
                    <span aria-hidden="true">
                      <i />
                      <i />
                    </span>
                    {
                      [
                        t("System", "跟随系统"),
                        t("Light", "浅色"),
                        t("Dark", "深色"),
                      ][index]
                    }
                  </button>
                ))}
              </div>
              <label className="policy-row">
                {t("Language", "语言")}
                <select
                  value={editing.zh ? "zh" : "en"}
                  onChange={(e) =>
                    set({ ...editing, zh: e.target.value === "zh" })
                  }
                >
                  <option value="en">English</option>
                  <option value="zh">中文</option>
                </select>
              </label>
              <label className="policy-row">
                {t("Thinking display", "思考显示")}
                <select
                  value={editing.thinking}
                  onChange={(e) =>
                    set({
                      ...editing,
                      thinking: e.target.value as ThinkingMode,
                    })
                  }
                >
                  <option value="compact">
                    {t("Compact · Expand to read", "精简 · 可展开")}
                  </option>
                  <option value="fixed">
                    {t("Full · Scroll to read", "完整 · 可滚动")}
                  </option>
                  <option value="status">
                    {t("Status only", "只显示状态")}
                  </option>
                </select>
              </label>
              <label className="policy-row">
                {t("Enter in a new text turn", "新文本轮次的 Enter 键")}
                <select
                  value={editing.enter ? "send" : "newline"}
                  onChange={(e) =>
                    set({ ...editing, enter: e.target.value === "send" })
                  }
                >
                  <option value="newline">
                    {t("Insert a new line", "换行")}
                  </option>
                  <option value="send">
                    {t(
                      "Send · Shift + Enter for new line",
                      "发送 · Shift + Enter 换行",
                    )}
                  </option>
                </select>
              </label>
              {failed && (
                <p role="alert">
                  {t(
                    "Cannot save. Check browser storage and try again.",
                    "无法保存，请检查浏览器存储后重试。",
                  )}
                </p>
              )}
              <div className="foot">
                <button onClick={() => dismiss()}>{t("Cancel", "取消")}</button>

                <button
                  className="primary"
                  onClick={() => {
                    if (save(editing)) dismiss();
                    else warn(true);
                  }}
                >
                  {t("Save preferences", "保存偏好")}
                </button>
              </div>
            </section>
          </>
        )}
      </dialog>
    </>
  );
}
