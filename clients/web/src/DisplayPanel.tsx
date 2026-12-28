import type { Copy } from "./Access";
import { identity, type Reading } from "./display";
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
    <div className="card">
      {items.map((item) => (
        <div className="row" key={identity(item)}>
          <span className="grow">
            {title(item.key, t)} <small>{scope(item, t)}</small>
          </span>
          <bdi>{reading(item, t)}</bdi>
        </div>
      ))}
    </div>
  );
}
