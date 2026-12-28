import type { Timeline } from "./replay";
import type { Copy } from "./Access";
export function result(event: Stream, t: Copy, agent: string) {
  if (
    event.permissionDenied &&
    agent === "AGY" &&
    event.type === "turn.completed"
  )
    return t(
      "AGY denied an operation. Check host permissions and review changes before continuing.",
      "AGY 已拒绝操作。继续前请检查主机权限并核对变更。",
    );
  if (event.permissionDenied && (agent === "Pi" || agent === "RPi"))
    return t("Command denied. Nothing ran.", "已拒绝，命令未执行。");
  if (event.permissionDenied && agent === "Grok")
    return event.type === "turn.interrupted"
      ? t(
          "Grok stopped without approval. Review changes and host permissions, then start a new session.",
          "Grok 未获得审批，已停止。请核对变更和主机权限，再新建会话。",
        )
      : t(
          "Grok denied an operation. Check host permissions and review changes before continuing.",
          "Grok 已拒绝操作。继续前请检查主机权限并核对变更。",
        );
  if (event.permissionDenied && agent === "ACP") {
    if (event.type === "turn.completed")
      return t(
        "Completed · ACP permission request denied",
        "已完成 · 已拒绝 ACP 权限请求",
      );
    if (event.type === "turn.interrupted")
      return t(
        "Interrupted · ACP permission request denied",
        "已中断 · 已拒绝 ACP 权限请求",
      );
    if (event.type === "turn.failed")
      return t(
        "Failed · ACP permission request denied. Check the host.",
        "失败 · 已拒绝 ACP 权限请求，请核对主机。",
      );
  }
  switch (event.type) {
    case "dispatch.unknown":
      if (agent === "Grok" && event.rateLimited)
        return t(
          "Grok reported a usage limit. Check history and changes. Wait for access before new work.",
          "Grok 已达到用量限制。请核对历史和变更，等待恢复后再开始新任务。",
        );
      return;
    case "turn.cancelling":
      if (event.unsupportedQuestion && agent === "Pi")
        return t(
          "Pi extension question unavailable. No answer sent.",
          "Pi 扩展问题不可用。未发送回答。",
        );
      if (event.unsupportedQuestion && agent === "Claude Code")
        return t(
          "Claude Code asked an unsupported question. No answer sent. Ask for a simpler question.",
          "Claude Code 的问题格式不受支持。未发送回答，请要求简化问题。",
        );
      if (event.unsupportedQuestion)
        return t(
          "Codex asked a question without a reply ID. No answer sent.",
          "Codex 提问时未提供答复 ID，未发送答复。",
        );
      return;
    case "turn.interrupted":
      if (event.refusedRequest)
        return t("Cancelled before dispatch.", "已在发送给智能体之前取消。");
      if (agent === "Grok")
        return t(
          "Grok interrupted. Review partial changes and start a new session for new work.",
          "Grok 已中断。请核对已产生的变更，新任务请新建会话。",
        );
      if (agent === "Pi")
        return t(
          "Turn interrupted. Check for partial changes.",
          "轮次已中断。请检查已产生的变更。",
        );
      if (agent === "RPi") return t("Turn interrupted.", "轮次已中断。");
      return t(
        "Turn interrupted. Check for partial changes.",
        "轮次已中断。请检查已产生的变更。",
      );
    case "turn.failed":
      if (agent === "Pi" && event.contextOverflow)
        return t(
          "Pi context full. Check changes. Shorten input or start a new session.",
          "Pi 上下文已满。请核对变更，缩短输入或新建会话。",
        );
      if (agent === "Pi" && event.rateLimited)
        return t(
          "Pi reached the provider rate limit. Review changes and wait before sending again.",
          "Pi 已达到提供方的请求频率限制。请检查变更，稍后再发送。",
        );
      if (agent === "ACP")
        return event.refusedRequest
          ? t(
              "Not sent. Check the ACP host. To reconnect, archive the session and verify its history in Manage session.",
              "未发送。请检查 ACP 主机。要重新连接，请在管理会话中归档并核对历史。",
            )
          : t(
              "ACP stopped without completing. Check the reply and host.",
              "ACP 未完成任务，请核对回复和主机状态。",
            );
      if (agent === "Grok")
        return event.refusedRequest
          ? t(
              "Not sent to Grok. Check login and history. If the source changed, fork again from the source.",
              "未发送给 Grok。请检查登录和历史。原会话有变化时请从原会话重新建分支。",
            )
          : t(
              "Grok stopped. Check the host and any partial reply.",
              "Grok 已停止，请核对主机与部分回答。",
            );
      if (agent === "AGY")
        return event.refusedRequest
          ? t(
              "Not sent to AGY. Check the original host account, model and conversation, then recheck /status.",
              "未发送给 AGY。请核对原主机账号、模型和会话，再用 /status 复查。",
            )
          : t(
              "AGY failed. Check the host and the partial reply.",
              "AGY 执行失败，请核对主机与部分回答。",
            );
      if (agent === "Claude Code")
        return event.refusedRequest
          ? t(
              "Not sent to Claude Code. Check host access. After a server restart, create a new session.",
              "未发送给 Claude Code。请核对主机访问权限。服务重启后请新建会话。",
            )
          : t(
              "Turn failed. Check Claude Code on the host and inspect any changes.",
              "轮次失败。请检查主机上的 Claude Code 和已产生的变更。",
            );
      if (event.refusedRequest && agent === "Codex")
        return t(
          "Not sent to Codex. Check the host launch settings, then the model, files and readers before retrying.",
          "未发送给 Codex。请检查主机上的 Codex 启动配置，再核对模型、文件和查看者后重试。",
        );
      if (event.refusedRequest)
        return t(
          `Message not sent to ${agent}. Check the model and session history on the host before sending again.`,
          `消息未发送给 ${agent}。请在主机上核对模型和会话历史后再发送。`,
        );
      if (agent === "Pi")
        return t(
          "Turn failed. Check any command output, host login and model.",
          "轮次失败。请检查命令输出、主机登录和模型。",
        );
      if (agent === "RPi")
        return t(
          `Turn failed. Check the ${agent} model and access on the host before continuing.`,
          `轮次失败。请核对主机上的 ${agent} 模型和访问权限后再继续。`,
        );
      return t(
        "Turn failed. Check Codex on the host and inspect any changes.",
        "轮次失败。请检查主机上的 Codex 和已产生的变更。",
      );
    case "turn.completed":
      return t("Completed", "已完成");
    case "approval.expired":
      return t("Approval expired", "审批已过期");
    case "input.expired":
      return t("Question expired", "问题已过期");
    case "input.invalidated":
    case "approval.invalidated":
      return t("Request no longer active", "请求已失效");
    case "approval.resolved":
    case "input.resolved":
      return (
        (event.type === "approval.resolved"
          ? t("Decision received", "已收到决定")
          : t("Reply received", "已收到答复")) +
        " · " +
        event.source.split(" · ")[0]!.split("/")[1]
      );
    case "queue.dispatched":
      return t("Queued message dispatched", "已派发排队消息");
    case "queue.cancelled":
      return t("Queued message withdrawn", "排队消息已撤回");
    case "queue.blocked":
      return t(
        "Queued message blocked. Check the session queue.",
        "排队消息已阻止。请查看会话队列。",
      );
  }
}
type Stream = Timeline["activity"][number];
type Message = Timeline["messages"][number];
type Tool = {
  start: Stream;
  output: string;
  finish?: Stream;
  interrupted?: boolean;
  omitted?: boolean;
};
type Row = { seq: number; timestamp: string } & (
  { message: Message } | { tool: Tool } | { agent: Stream } | { event: Stream }
);

// Outside recentItems a complete, consistently attributed event sequence
// is the only source of an older message. Never reuse a snapshot from a
// previous connection to fill a hole in the newly authorized history.
function bodies(messages: Message[], activity: Stream[]) {
  const all = new Map(messages.map((m) => [m.itemId, m]));
  const pending = new Map<string, Message>();
  for (const e of activity) {
    const { itemId, turnId, source } = e;
    if (all.has(itemId) || !e.type.startsWith("message.")) continue;
    if (e.type === "message.started") {
      pending.set(itemId, {
        turnModel: e.turnModel,
        itemId,
        turnId,
        source,
        text: "",
        role: e.detail,
        open: false,
      });
      continue;
    }
    const m = pending.get(itemId);
    if (
      !m ||
      m.source !== source ||
      m.turnModel !== e.turnModel ||
      m.turnId !== turnId ||
      e.length !== e.fragment.length
    ) {
      pending.delete(itemId);
      continue;
    }
    if (e.type === "message.delta") m.text += e.fragment;
    else all.set(itemId, m);
  }
  return all;
}

// Split text only around visible activity. A cancellation or the start of
// the first available page in the middle of a line is not a new answer.
export function transcript(messages: Message[], activity: Stream[]) {
  const remaining = bodies(messages, activity);
  const rows: Row[] = [];
  function prepend(message: Message, seq: number, timestamp: string) {
    if (!message.text) return;
    const prior = rows.at(-1);
    if (
      prior &&
      "message" in prior &&
      prior.message.itemId === message.itemId
    ) {
      prior.message = { ...message, text: message.text + prior.message.text };
      prior.seq = seq;
      prior.timestamp = timestamp;
    } else rows.push({ message, seq, timestamp });
  }
  for (const event of activity.toReversed()) {
    const { seq, itemId, length, timestamp } = event;
    if (!length) {
      if (event.type !== "turn.cancelling" || event.unsupportedQuestion)
        rows.push({ event, seq, timestamp });
      continue;
    }
    const item = remaining.get(itemId);
    if (!item || item.turnId !== event.turnId) continue;
    prepend({ ...item, text: item.text.slice(-length) }, seq, timestamp);
    remaining.set(itemId, { ...item, text: item.text.slice(0, -length) });
  }
  for (const message of [...remaining.values()].reverse())
    prepend(message, 0, "");
  const output: Row[] = [];
  const tools = new Map<string, Tool>();
  const agents = new Map<string, { agent: Stream }>();
  for (const row of rows.reverse()) {
    if (!("event" in row)) {
      output.push(row);
      continue;
    }
    const { event: e, seq, timestamp } = row;
    if (e.type.startsWith("tool.")) {
      const id = JSON.stringify([e.turnId, e.itemId]);
      let tool = tools.get(id);
      if (!tool || e.type === "tool.started") {
        tool = { start: e, output: "" };
        output.push({ seq, timestamp, tool });
        tools.set(id, tool);
      }
      if (e.type === "tool.delta") {
        if (e.omitted) tool.omitted = true;
        // Legacy unstructured results are standalone records.
        if (e.itemId === e.turnId + "-tool" && tool.output) tool.output += "\n";
        tool.output += e.detail;
      }
      if (e.type === "tool.completed" || e.type === "tool.failed") {
        tool.finish = e;
        tools.delete(id);
      }
    } else if (e.agentId) {
      const id = JSON.stringify([e.turnId, e.agentId]);
      const prior = agents.get(id);
      if (prior && e.type === "agent.completed") {
        prior.agent = e;
        agents.delete(id);
      } else {
        const entry = { seq, timestamp, agent: e };
        output.push(entry);
        agents.set(id, entry);
      }
    } else {
      if (e.type === "turn.interrupted") {
        for (const [key, tool] of tools) {
          if (tool.start.turnId !== e.turnId) continue;
          if (tool.start.detail === "Command") tool.interrupted = true;
          tools.delete(key);
        }
      }
      output.push(row);
    }
  }
  return output;
}
