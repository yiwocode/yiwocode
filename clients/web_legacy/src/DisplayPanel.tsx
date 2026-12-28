import { useLayoutEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { composition, identity, type Display, type Reading } from "./display";

const storage = "yiwo.display.v1";
type Preferences = { hidden: string[]; order: string[] };
function preferences(): Preferences {
  try {
    const raw = localStorage.getItem(storage);
    if (raw && raw.length < 24000) {
      const { hidden, order } = JSON.parse(raw);
      if (
        [hidden, order].every(
          (list) =>
            Array.isArray(list) &&
            list.length <= 512 &&
            list.every(
              (k) => typeof k === "string" && /^[0-9a-f]{16}$/.test(k),
            ) &&
            new Set(list).size === list.length,
        )
      )
        return { hidden, order };
    }
  } catch {
    /* Storage is optional. */
  }
  return { hidden: [], order: [] };
}

// Non-secret layout fingerprints keep raw keys and turn IDs out of storage.
// Distinguish simultaneous turns by their occurrence in the snapshot.
function slot(key: string) {
  let a = 2166136261,
    b = 5381;
  for (const c of key) {
    a = Math.imul(a ^ c.charCodeAt(0), 16777619);
    b = Math.imul(b, 33) ^ c.charCodeAt(0);
  }
  return [a, b].map((n) => (n >>> 0).toString(16).padStart(8, "0")).join("");
}
function title(key: string, t: Copy) {
  const names = new Map([
    ["ext.rpi.status", t("RPi status", "RPi 状态")],
    ["ext.rpi.widget", t("RPi widget", "RPi 组件")],
    ["ext.rpi.title", t("RPi title", "RPi 标题")],
    ["ext.rpi.notification", t("RPi notice", "RPi 通知")],
    ["ext.rpi.editor.0", t("RPi draft suggestion", "RPi 草稿建议")],
    ["ext.pi.status", t("Pi status", "Pi 状态")],
    ["ext.pi.widget", t("Pi widget", "Pi 组件")],
    ["ext.pi.title", t("Pi title", "Pi 标题")],
    ["ext.pi.notification", t("Pi notice", "Pi 通知")],
    ["ext.pi.retry", t("Pi retry", "Pi 重试")],
    ["ext.pi.queue.steering", t("Pi steering", "Pi 引导")],
    ["ext.pi.queue.follow_up", t("Pi follow-up", "Pi 后续消息")],
    ["ext.pi.editor.0", t("Pi draft suggestion", "Pi 草稿建议")],
    ["ext.agy.step_index", t("AGY step", "AGY 步骤")],
    ["usage.reasoning", t("Reasoning", "推理")],
    ["usage.cache_read", t("Cache read", "缓存读取")],
    ["usage.cache_write", t("Cache write", "缓存写入")],
    ["usage.total", t("Total", "合计")],
    ["latency.ttft", t("First token", "首个令牌")],
    ["turn.duration", t("Duration", "耗时")],
    ["usage.output", t("Output", "输出")],
    ["usage.input", t("Input", "输入")],
    ["usage.cost", t("Cost", "费用")],
    ["rate.output", t("Speed", "速度")],
    ["rate.average", t("Average speed", "平均速度")],
    ["context.used", t("Context used", "上下文已用")],
    ["context.limit", t("Capacity", "上下文容量")],
    ["context.remaining", t("Remaining", "上下文剩余")],
    ["context.percent", t("Context share", "上下文占比")],
    ["context.part.tools", t("Context · Tools", "上下文 · 工具")],
    ["context.state", t("Context", "上下文")],
  ]);
  const slot = /^(ext\.r?pi\.(?:status|widget|title|notification))\.\d+$/u.exec(
    key,
  );
  return names.get(slot?.[1] ?? key) ?? key;
}
function scope(item: Reading, t: Copy, active?: string | null) {
  if (active !== undefined) {
    if (item.scope === "turn")
      return item.turnId === active
        ? t("Current turn", "当前轮次")
        : t("Previous turn", "先前轮次");
    if (item.scope === "binding" && item.key.startsWith("usage."))
      return t("Binding total", "当前绑定累计");
  }
  return item.scope === "turn"
    ? t("Turn", "轮次")
    : item.scope === "binding"
      ? t("Binding", "绑定")
      : t("Session", "会话");
}
function reading(item: Reading, t: Copy) {
  if (item.value === undefined)
    return item.key === "context.state"
      ? t("Compressing", "压缩中")
      : item.text;
  const source =
    item.source === "estimated"
      ? t("Estimated", "估算")
      : item.source === "native"
        ? t("Native", "原生")
        : t("Calculated", "计算");
  const value =
    item.key !== "context.percent"
      ? item.value
      : item.value > 0 && item.value < 0.0001
        ? "<0.0001"
        : Number(item.value.toFixed(4));
  return (
    source +
    " · " +
    value +
    " " +
    item.unit +
    (item.windowMs ? " · " + item.windowMs + " ms" : "")
  );
}
export function Usage({ items, t }: { items: Reading[]; t: Copy }) {
  return (
    <details>
      <summary>{t("Usage", "用量")}</summary>
      {items.map((item) => (
        <div key={identity(item)}>
          {title(item.key, t)} · {scope(item, t)} ·{" "}
          <bdi>{reading(item, t)}</bdi>
        </div>
      ))}
    </details>
  );
}

export function DisplayPanel({
  view,
  t,
  active,
  suggestion,
}: {
  suggestion?: { empty: boolean; copy: (draft: string) => void } | undefined;
  view: Display;
  t: Copy;
  active?: string | null;
}) {
  const [prefs, set] = useState(preferences);
  const focus = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    if (document.activeElement === document.body) focus.current?.focus();
    focus.current = null;
  }, [prefs]);
  const seen = new Map<string, number>();
  const rows = view.items
    .map((item) => {
      const key = item.key + "/" + item.scope;
      const occurrence = seen.get(key) ?? 0;
      seen.set(key, occurrence + 1);
      const id = slot(key + "/" + occurrence);
      const rank = prefs.order.indexOf(id);
      return {
        item,
        id,
        hidden: prefs.hidden.includes(id),
        rank: rank < 0 ? Infinity : rank,
      };
    })
    .sort((a, b) => a.rank - b.rank);
  const visible = rows.filter((r) => !r.hidden);
  const hasDraft =
    !!suggestion &&
    visible.find(
      ({ item }) =>
        item.kind === "widget" &&
        (item.key === "ext.pi.editor.0" || item.key === "ext.rpi.editor.0"),
    );
  const count = active !== undefined ? 1 : 3;
  const coverage = composition(
    visible.map((r) => r.item),
    rows.some((r) => r.hidden && r.item.key.startsWith("context.part."))
      ? "partial"
      : view.coverage,
  );
  function save(next: Preferences) {
    set(next);
    try {
      localStorage.setItem(storage, JSON.stringify(next));
    } catch {
      /* Keep this view usable with storage disabled. */
    }
  }
  function move(index: number, by: number, control: HTMLButtonElement) {
    const order = rows.map((r) => r.id);
    const from = order[index],
      to = order[index + by];
    if (!from || !to) return;
    focus.current = control;
    order[index] = to;
    order[index + by] = from;
    save({
      ...prefs,
      order: [
        ...order,
        ...prefs.order.filter((id) => !order.includes(id)),
      ].slice(0, 512),
    });
  }
  return (
    <details className="display-panel">
      <summary>
        {t("Run details", "运行详情")}
        {!visible.length && (
          <span>
            {rows.length
              ? t("All hidden", "全部隐藏")
              : t("Unknown · awaiting readings", "未知 · 等待读数")}
          </span>
        )}
        {hasDraft && <span>{title(hasDraft.item.key, t)}</span>}
        {!hasDraft &&
          visible.slice(0, count).map(({ item }) => (
            <span
              className={
                item.value === undefined ? "display-excerpt" : undefined
              }
              key={identity(item)}
            >
              {item.key === "ext.agy.step_index" &&
              item.source === "native" &&
              item.unit === "index" &&
              item.value !== undefined ? (
                <>
                  {title(item.key, t)} <bdi>{item.value}</bdi> ·{" "}
                  {scope(item, t, active)} · {t("Native", "原生")}
                </>
              ) : item.key.startsWith("ext.pi.") ||
                item.key.startsWith("ext.rpi.") ? (
                <>
                  {title(item.key, t)} · <bdi>{reading(item, t)}</bdi>
                </>
              ) : (
                <>
                  {scope(item, t, active)} · {title(item.key, t)} ·{" "}
                  <bdi>{reading(item, t)}</bdi>
                </>
              )}
            </span>
          ))}
        {visible.length > count && <span>+{visible.length - count}</span>}
      </summary>
      <p>
        {t(
          "Layout is local. Only supported readings available to you are shown.",
          "布局仅保存在本机。仅显示已支持且有权查看的读数。",
        )}
        {coverage && (
          <strong>
            {" "}
            ·{" "}
            {coverage === "complete"
              ? t("Complete composition", "完整组成")
              : t("Partial composition", "部分组成")}
          </strong>
        )}
      </p>
      <ul>
        {rows.map(({ item, id, hidden }, index) => {
          const caption = title(item.key, t) + " · " + scope(item, t, active);
          const name = caption + (item.turnId ? " " + item.turnId : "");
          const action = hidden ? t("Show", "显示") : t("Hide", "隐藏");
          return (
            <li key={identity(item)}>
              <div>
                <strong>{caption}</strong>
                {!hidden && (
                  <>
                    <bdi>{reading(item, t)}</bdi>
                    {suggestion &&
                      item.kind === "widget" &&
                      (item.key === "ext.pi.editor.0" ||
                        item.key === "ext.rpi.editor.0") &&
                      item.text &&
                      (suggestion.empty ? (
                        <button
                          type="button"
                          onClick={() => suggestion.copy(item.text)}
                        >
                          {item.text.trimStart().startsWith("/")
                            ? t("Copy as text (//)", "按原文复制 (//)")
                            : t("Copy to draft", "复制到草稿")}
                        </button>
                      ) : (
                        <small>
                          {t(
                            "Clear text, files and turn settings before copying.",
                            "请先清空文字、文件和本轮设置再复制。",
                          )}
                        </small>
                      ))}
                    <small>
                      {item.turnId && item.turnId + " · "}
                      {item.key.startsWith("ext.pi.") ||
                      item.key.startsWith("ext.rpi.")
                        ? t("Native", "原生")
                        : item.kind + " · " + item.key}
                      {item.value !== undefined && item.text
                        ? " · " + item.text
                        : ""}
                    </small>
                  </>
                )}
              </div>
              <div className="display-actions">
                <button
                  type="button"
                  aria-label={action + " " + name}
                  onClick={() =>
                    save({
                      ...prefs,
                      hidden: hidden
                        ? prefs.hidden.filter((k) => k !== id)
                        : [id, ...prefs.hidden].slice(0, 512),
                    })
                  }
                >
                  {action}
                </button>
                <button
                  type="button"
                  aria-disabled={index === 0}
                  aria-label={t("Move up", "上移") + " " + name}
                  onClick={(e) => move(index, -1, e.currentTarget)}
                >
                  ↑
                </button>
                <button
                  type="button"
                  aria-disabled={index === rows.length - 1}
                  aria-label={t("Move down", "下移") + " " + name}
                  onClick={(e) => move(index, 1, e.currentTarget)}
                >
                  ↓
                </button>
              </div>
            </li>
          );
        })}
      </ul>
    </details>
  );
}
