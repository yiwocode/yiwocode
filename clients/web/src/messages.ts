import { msg, type Copy } from "./i18n";
import type { Timeline } from "./replay";
export function result(event: Stream, t: Copy, agent: string) {
  if (
    event.permissionDenied &&
    agent === "AGY" &&
    event.type === "turn.completed"
  )
    return msg(t, "messages.agyDeniedAnOperationCheckHostPermissions");
  if (event.permissionDenied && (agent === "Pi" || agent === "RPi"))
    return msg(t, "messages.commandDeniedNothingRan");
  if (event.permissionDenied && agent === "Grok")
    return event.type === "turn.interrupted"
      ? msg(t, "messages.grokStoppedWithoutApprovalReviewChangesAnd")
      : msg(t, "messages.grokDeniedAnOperationCheckHostPermissions");
  if (event.permissionDenied && agent === "ACP") {
    if (event.type === "turn.completed")
      return msg(t, "messages.completedACPPermissionRequestDenied");
    if (event.type === "turn.interrupted")
      return msg(t, "messages.interruptedACPPermissionRequestDenied");
    if (event.type === "turn.failed")
      return msg(t, "messages.failedACPPermissionRequestDeniedCheckThe");
  }
  switch (event.type) {
    case "dispatch.unknown":
      if (agent === "Grok" && event.rateLimited)
        return msg(t, "messages.grokReportedAUsageLimitCheckHistory");
      return;
    case "turn.cancelling":
      if (event.unsupportedQuestion && agent === "Pi")
        return msg(t, "messages.piExtensionQuestionUnavailableNoAnswerSent");
      if (event.unsupportedQuestion && agent === "Claude Code")
        return msg(t, "messages.claudeCodeAskedAnUnsupportedQuestionNo");
      if (event.unsupportedQuestion)
        return msg(t, "messages.codexAskedAQuestionWithoutAReply");
      return;
    case "turn.interrupted":
      if (event.refusedRequest)
        return msg(t, "messages.cancelledBeforeDispatch");
      if (agent === "Grok")
        return msg(t, "messages.grokInterruptedReviewPartialChangesAndStart");
      if (agent === "Pi")
        return msg(t, "messages.turnInterruptedCheckForPartialChanges");
      if (agent === "RPi") return msg(t, "messages.turnInterrupted");
      return msg(t, "messages.turnInterruptedCheckForPartialChanges");
    case "turn.failed":
      if (agent === "Pi" && event.contextOverflow)
        return msg(t, "messages.piContextFullCheckChangesShortenInput");
      if (agent === "Pi" && event.rateLimited)
        return msg(t, "messages.piReachedTheProviderRateLimitReview");
      if (agent === "ACP")
        return event.refusedRequest
          ? msg(t, "messages.notSentCheckTheACPHostTo")
          : msg(t, "messages.acpStoppedWithoutCompletingCheckTheReply");
      if (agent === "Grok")
        return event.refusedRequest
          ? msg(t, "messages.notSentToGrokCheckLoginAnd")
          : msg(t, "messages.grokStoppedCheckTheHostAndAny");
      if (agent === "AGY")
        return event.refusedRequest
          ? msg(t, "messages.notSentToAGYCheckTheOriginal")
          : msg(t, "messages.agyFailedCheckTheHostAndThe");
      if (agent === "Claude Code")
        return event.refusedRequest
          ? msg(t, "messages.notSentToClaudeCodeCheckHost")
          : msg(t, "messages.turnFailedCheckClaudeCodeOnThe");
      if (event.refusedRequest && agent === "Codex")
        return msg(t, "messages.notSentToCodexCheckTheHost");
      if (event.refusedRequest)
        return msg(t, "messages.Messagenotsenttoagent", { agent: agent });
      if (agent === "Pi")
        return msg(t, "messages.turnFailedCheckAnyCommandOutputHost");
      if (agent === "RPi")
        return msg(t, "messages.TurnfailedChecktheagent", { agent: agent });
      return msg(t, "messages.turnFailedCheckCodexOnTheHost");
    case "turn.completed":
      return msg(t, "actions.completed");
    case "approval.expired":
      return msg(t, "messages.approvalExpired");
    case "input.expired":
      return msg(t, "messages.questionExpired");
    case "input.invalidated":
    case "approval.invalidated":
      return msg(t, "messages.requestNoLongerActive");
    case "approval.resolved":
    case "input.resolved":
      return (
        (event.type === "approval.resolved"
          ? msg(t, "messages.decisionReceived")
          : msg(t, "messages.replyReceived")) +
        " · " +
        event.source.split(" · ")[0]!.split("/")[1]
      );
    case "queue.dispatched":
      return msg(t, "messages.queuedMessageDispatched");
    case "queue.cancelled":
      return msg(t, "messages.queuedMessageWithdrawn");
    case "queue.blocked":
      return msg(t, "messages.queuedMessageBlockedCheckTheSessionQueue");
  }
}
type Stream = Timeline["activity"][number];
type Message = Timeline["messages"][number];
export type Tool = {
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
export function transcript(
  messages: Message[],
  activity: Stream[],
  phases?: readonly { afterSeq: number }[],
) {
  const remaining = bodies(messages, activity);
  const rows: Row[] = [];
  function prepend(message: Message, seq: number, timestamp: string) {
    if (!message.text) return;
    const prior = rows.at(-1);
    if (
      prior &&
      "message" in prior &&
      prior.message.itemId === message.itemId &&
      !phases?.some((b) => seq <= b.afterSeq && b.afterSeq < prior.seq)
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
    const chunk = item.text.slice(-length);
    let end = chunk.length;
    if (event.deltaEnds && phases) {
      for (let i = phases.length - 1; i >= 0; i--) {
        const after = phases[i]!.afterSeq;
        if (after < seq) break;
        const cut = event.deltaEnds[after - seq];
        if (cut === undefined || cut >= end) continue;
        prepend({ ...item, text: chunk.slice(cut, end) }, after + 1, timestamp);
        end = cut;
      }
    }
    prepend({ ...item, text: chunk.slice(0, end) }, seq, timestamp);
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
      if (
        ["turn.interrupted", "turn.failed", "turn.completed"].includes(e.type)
      ) {
        for (const [key, tool] of tools) {
          if (tool.start.turnId !== e.turnId) continue;
          tool.interrupted = true;
          tools.delete(key);
        }
      }
      output.push(row);
    }
  }
  return output;
}
