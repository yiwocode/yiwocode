import {
  useEffect,
  useContext,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { destinations, type Snapshot } from "./sessions";
import type { Target } from "./transfer";
import type { Identity } from "./api";
import type { Copy } from "./Access";
import { ChangeThinking, ThinkingPreference } from "./Preferences";
import { Icon } from "./Workbench";

export type Model = { id: string; efforts: string[]; defaultEffort?: string };
export function ThinkingModes({
  t,
  compact = false,
}: {
  t: Copy;
  compact?: boolean;
}) {
  const current = useContext(ThinkingPreference);
  const change = useContext(ChangeThinking);
  const modes = [
    ["compact", t("Compact", "精简")],
    ["fixed", t("Full", "完整")],
    ["status", t("Status only", "只显示状态")],
  ] as const;
  if (compact)
    return (
      <select
        className="thinking-mode"
        aria-label={t("Thinking display", "思考显示")}
        value={current}
        onChange={(event) => {
          const picked = modes.find(([value]) => value === event.target.value);
          if (picked) change(picked[0]);
        }}
      >
        {modes.map(([value, label]) => (
          <option key={value} value={value}>
            {label}
          </option>
        ))}
      </select>
    );
  return (
    <div
      className="segments"
      role="group"
      aria-label={t("Thinking display", "思考显示")}
    >
      {modes.map(([value, label]) => (
        <button
          key={value}
          type="button"
          aria-pressed={current === value}
          onClick={() => change(value)}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

function level(effort: string, t: Copy) {
  switch (effort) {
    case "low":
      return t("Low", "低");
    case "medium":
      return t("Medium", "中");
    case "high":
      return t("High", "高");
    case "xhigh":
      return t("Extra high", "极高");
    case "default":
      return t("Default", "默认");
    default:
      return effort;
  }
}

export function ModelPicker({
  models,
  model,
  effort,
  agent,
  once,
  t,
  select,
  cancel,
  transfer,
}: {
  models: Model[];
  model: string;
  effort: string;
  agent: string;
  once: boolean;
  t: Copy;
  select: (id: string, effort: string) => void;
  cancel: () => void;
  transfer:
    | { user: Identity; state: Snapshot; choose: (target: Target) => boolean }
    | undefined;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [query, search] = useState("");
  const [highlight, move] = useState(model);
  const [pending, choose] = useState<string>();
  const [alternate, offer] = useState<Target | null>();
  const [other, switchGroup] = useState(false);
  const [failed, fail] = useState(false);
  const searchField = useRef<HTMLInputElement>(null);
  const source = transfer?.state.bindingId;
  useEffect(() => {
    if (!transfer) return;
    const controller = new AbortController();
    // Native handoff discovery exposes one negotiated counterpart. The
    // current model list stays usable if that host is offline.
    void destinations(transfer.user, transfer.state, controller.signal)
      .then((options) => {
        if (!controller.signal.aborted) offer(options[0] ?? null);
      })
      .catch(() => {
        if (!controller.signal.aborted) {
          offer(null);
          fail(true);
        }
      });
    return () => controller.abort();
  }, [source]);
  const term = query.trim().toLowerCase();
  const results = models.filter(
    (m) =>
      m.id.toLowerCase().includes(term) || agent.toLowerCase().includes(term),
  );
  const destination =
    alternate?.model &&
    (other ||
      (!results.length &&
        ((alternate.name ?? alternate.id).toLowerCase().includes(term) ||
          alternate.model.toLowerCase().includes(term))))
      ? alternate
      : undefined;
  const remote = !!destination;
  const levels = remote ? [] : [...new Set(models.flatMap((m) => m.efforts))];
  const matches = destination
    ? [{ id: destination.model!, efforts: [] }]
    : pending
      ? results.filter((m) => m.efforts.includes(pending))
      : results;
  function changeGroup(toOther: boolean) {
    switchGroup(toOther);
    search("");
    move(model);
    searchField.current?.focus();
  }
  const active = matches.find((m) => m.id === highlight) ?? matches[0];
  function preferred(m: Model) {
    return (
      pending ??
      (m.efforts.includes(effort) ? effort : (m.defaultEffort ?? m.efforts[0]))
    );
  }
  const selected = destination
    ? destination.effort
    : (pending ?? (active && preferred(active)));
  const item = useRef<HTMLButtonElement>(null);
  const intensity = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const node = dialog.current!;
    node.showModal();
    // The dialog is in the top layer. Keep it over the originating composer
    // even when a sibling pane is resized or the sidebar is collapsed.
    const anchor = node.closest("article")?.querySelector(".composer");
    const place = () => {
      if (!anchor || window.innerWidth <= 900) {
        node.style.removeProperty("left");
        return;
      }
      const box = anchor.getBoundingClientRect();
      node.style.left =
        Math.max(
          8,
          Math.min(box.left, window.innerWidth - node.offsetWidth - 8),
        ) + "px";
    };
    const observer = new ResizeObserver(place);
    if (anchor) observer.observe(anchor);
    window.addEventListener("resize", place);
    place();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
      node.close();
    };
  }, []);
  useLayoutEffect(() => {
    item.current?.scrollIntoView({ block: "nearest" });
  }, [active?.id, remote]);
  function apply(m: Model) {
    if (destination) {
      if (!transfer?.choose(destination)) fail(true);
      return;
    }
    const value = preferred(m);
    if (value && m.efforts.includes(value)) select(m.id, value);
  }
  return (
    <dialog
      ref={dialog}
      className="models"
      aria-label={
        once
          ? t("Turn settings", "本轮参数")
          : t("Model and effort", "模型与思考强度")
      }
      onKeyDownCapture={(e) => {
        if (
          !e.nativeEvent.isComposing &&
          !e.altKey &&
          (e.ctrlKey || e.metaKey) &&
          e.shiftKey &&
          ["ArrowUp", "ArrowDown"].includes(e.key)
        ) {
          e.preventDefault();
          e.stopPropagation();
          if (transfer && alternate?.model) changeGroup(!remote);
        }
      }}
      onCancel={(e) => {
        e.preventDefault();
        cancel();
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) cancel();
      }}
    >
      <div>
        <div className="model-search">
          <Icon name="search" />
          <input
            ref={searchField}
            type="search"
            autoComplete="off"
            aria-label={t("Search models", "搜索模型")}
            placeholder={
              transfer
                ? t("Search models or Agents", "搜索模型或 Agent")
                : t("Search models", "搜索模型")
            }
            value={query}
            onChange={(e) => {
              switchGroup(false);
              search(e.target.value);
            }}
            onKeyDown={(e) => {
              if (
                e.nativeEvent.isComposing ||
                e.nativeEvent.keyCode === 229 ||
                !active
              )
                return;
              if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                e.preventDefault();
                move(
                  matches[
                    (matches.indexOf(active) +
                      (e.key === "ArrowDown" ? 1 : -1) +
                      matches.length) %
                      matches.length
                  ]!.id,
                );
              } else if (
                e.key === "ArrowRight" &&
                e.currentTarget.selectionEnd === query.length
              ) {
                e.preventDefault();
                intensity.current?.focus();
              } else if (e.key === "Enter") {
                e.preventDefault();
                apply(active);
              }
            }}
          />
          <button
            aria-label={t("Close model picker", "关闭模型选择")}
            onClick={cancel}
          >
            <Icon name="close" />
          </button>
        </div>
        <div className="model-grid">
          <div>
            <small>Agent</small>
            {alternate?.model ? (
              <>
                <button
                  className="model-agent"
                  aria-pressed={!remote}
                  onClick={() => changeGroup(false)}
                >
                  {agent}
                </button>
                <button
                  className="model-agent"
                  aria-pressed={remote}
                  onClick={() => changeGroup(true)}
                >
                  {alternate.name ?? alternate.id}
                </button>
              </>
            ) : (
              <strong>{agent}</strong>
            )}
            {transfer && alternate === undefined && (
              <small>{t("Checking…", "核对中…")}</small>
            )}
            {failed && (
              <small role="alert">
                {t(
                  "Check transfer availability and reopen.",
                  "请核对交接可用性并重试。",
                )}
              </small>
            )}
          </div>
          <div>
            <small>
              {once ? t("This turn only", "仅本轮") : t("Model", "模型")}
            </small>
            <div className="model-list">
              {!active && <p>{t("No matching model", "没有匹配的模型")}</p>}
              {!remote && pending && matches.length < results.length && (
                <button onClick={() => choose(undefined)}>
                  {t("Show all efforts", "清除强度筛选")}
                </button>
              )}
              {matches.map((m) => (
                <button
                  key={m.id}
                  ref={active === m ? item : undefined}
                  aria-pressed={!remote && m.id === model}
                  data-highlight={active === m}
                  onFocus={() => move(m.id)}
                  onClick={() => apply(m)}
                >
                  {m.id}
                  {!remote && m.id === model && (
                    <span aria-hidden="true">✓</span>
                  )}
                </button>
              ))}
            </div>
            {levels.length > 0 && (
              <>
                <small>{t("Thinking effort", "思考强度")}</small>
                <div
                  className="segments"
                  role="group"
                  aria-label={t("Thinking effort", "思考强度")}
                  onKeyDown={(e) => {
                    if (
                      e.nativeEvent.isComposing ||
                      e.nativeEvent.keyCode === 229
                    )
                      return;
                    const buttons = Array.from(
                      e.currentTarget.querySelectorAll("button"),
                    );
                    const index = buttons.findIndex((b) => b === e.target);
                    const focused = levels[index];
                    if (!focused) return;
                    if (e.key === "Enter") {
                      e.preventDefault();
                      if (active?.efforts.includes(focused))
                        select(active.id, focused);
                      else choose(focused);
                      return;
                    }
                    if (
                      ![
                        "ArrowRight",
                        "ArrowDown",
                        "ArrowUp",
                        "ArrowLeft",
                      ].includes(e.key)
                    )
                      return;
                    e.preventDefault();
                    const next =
                      buttons[
                        (index +
                          (["ArrowRight", "ArrowDown"].includes(e.key)
                            ? 1
                            : -1) +
                          buttons.length) %
                          buttons.length
                      ];
                    next?.click();
                    next?.focus();
                  }}
                >
                  {levels.map((e) => (
                    <button
                      key={e}
                      ref={selected === e ? intensity : undefined}
                      aria-pressed={selected === e}
                      onClick={() => choose(e)}
                    >
                      {level(e, t)}
                    </button>
                  ))}
                </div>
              </>
            )}
            <small>
              {t("Thinking display · This tab", "思考显示 · 当前标签页")}
            </small>
            <ThinkingModes t={t} />
          </div>
        </div>
        <p aria-live="polite">
          {remote
            ? t("Choose to preview Summary", "点选模型预览摘要交接")
            : t("Choose a model to apply", "点选模型生效")}{" "}
          · {active?.id} {selected && level(selected, t)}
          <br />
          {remote
            ? t(
                "Nothing is sent until you confirm the transfer.",
                "确认交接后才会发送。",
              )
            : t(
                "On send, the selected model receives the current conversation. Running and queued messages keep their targets.",
                "发送时所选模型可读取当前会话。运行中和已排队的消息保留原目标。",
              )}
        </p>
      </div>
    </dialog>
  );
}
