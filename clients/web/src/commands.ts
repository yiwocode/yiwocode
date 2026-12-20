import { request, text, type Identity } from "./api";
import { check, sequence, type Snapshot } from "./sessions";
import type { TurnOptions } from "./profiles";

type Content = { content: { type: "text"; text: string }[] };
export type Action =
  | {
      type: "dispatch.resolve";
      payload: {
        attemptId: string;
        decision: "closeWithoutRetry";
        acknowledgeRisk: true;
      };
    }
  | { type: "turn.start"; payload: Content & { overrides?: TurnOptions } }
  | { type: "turn.interrupt"; payload: { turnId: string } }
  | {
      type: "turn.steer" | "turn.follow_up";
      payload: Content & { turnId: string };
    }
  | { type: "queue.add"; payload: Content & { bindingId: string } }
  | { type: "queue.update"; payload: Content & { entryId: string } }
  | { type: "queue.cancel"; payload: { entryId: string } }
  | { type: "input.respond"; payload: { inputId: string; value: string } }
  | {
      type: "approval.respond";
      payload: { approvalId: string; decision: "allow" | "deny" };
    };

export function content(value: string): Content {
  return { content: [{ type: "text", text: value }] };
}

export async function sendCommand(
  user: Identity,
  state: Snapshot,
  id: string,
  action: Action,
) {
  if (action.type === "dispatch.resolve") {
    check(
      !state.shared &&
        !state.archived &&
        state.active?.state === "unknown" &&
        action.payload.attemptId === state.controls.resolution?.attemptId,
    );
  }
  const reply = await request("sessions/" + state.sid + "/commands", user, {
    version: 1,
    kind: "command",
    id,
    sessionId: state.sid,
    expectedRevision: state.revision,
    ...action,
  });
  check(
    reply.kind === "ack" &&
      reply.version === 1 &&
      reply.status === "accepted" &&
      reply.requestId === id,
  );
  if (action.type.startsWith("queue.")) {
    const entry = text(reply.entryId);
    check(
      reply.turnId === undefined &&
        (!("entryId" in action.payload) || action.payload.entryId === entry),
    );
  } else {
    const turn = text(reply.turnId);
    check(
      reply.entryId === undefined &&
        (action.type === "turn.start" || turn === state.active?.turnId),
    );
  }
  const revision = sequence(reply.revision);
  check(revision === state.revision + 1);
  return revision;
}
