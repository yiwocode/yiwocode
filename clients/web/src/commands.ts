import { current, Failure, record, request, text, type Identity } from "./api";
import { check, sequence, type Snapshot } from "./sessions";
import type { TurnOptions } from "./profiles";

type Content = { content: { type: "text"; text: string }[] };
export type TurnPart =
  | { type: "text"; text: string }
  | { type: "file" | "image"; attachmentId: string }
  | { type: "file_reference"; path: string; version: string }
  | { type: "native_command"; name: "compact" };
export type Action =
  | {
      type: "dispatch.resolve";
      payload: {
        attemptId: string;
        decision: "closeWithoutRetry";
        acknowledgeRisk: true;
      };
    }
  | {
      type: "turn.start";
      payload: { content: TurnPart[]; overrides?: TurnOptions };
    }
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

function envelope(state: Snapshot, id: string, action: Action) {
  return {
    version: 1,
    kind: "command",
    id,
    sessionId: state.sid,
    expectedRevision: state.revision,
    ...action,
  };
}

export function fitsCommand(state: Snapshot, action: Action) {
  // The HTTP body includes the 36-byte UUID and JSON escapes.
  const body = envelope(state, "0".repeat(36), action);
  return new TextEncoder().encode(JSON.stringify(body)).byteLength <= 16 * 1024;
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
  if (state.native) {
    check(!state.shared && !state.archived);
    if (state.native.provider === "rpi")
      check(
        action.type === "turn.interrupt" ||
          (action.type === "turn.start" &&
            !action.payload.overrides &&
            action.payload.content.length === 1 &&
            action.payload.content[0]?.type === "text"),
      );
    if (action.type === "approval.respond")
      check(
        state.active?.state === "waiting_approval" &&
          state.controls.approval === action.payload.approvalId &&
          state.controls.detail &&
          (action.payload.decision === "deny" || state.controls.canAllow),
      );
    if (action.type === "turn.interrupt")
      check(action.payload.turnId === state.active?.turnId);
  }
  const route = "sessions/" + state.sid + "/commands";
  try {
    const reply = await request(route, user, envelope(state, id, action));
    return accepted(reply, state, id, action);
  } catch (error) {
    if (
      !state.native ||
      (error instanceof Failure && error.status >= 400 && error.status < 500)
    )
      throw error;
    // A lost acknowledgement must never cause a second dispatch. Read only
    // the receipt for this exact request, after confirming the device.
    await current(user);
    const receipt = await request(route + "/" + id, user).catch(
      (failure: unknown) => {
        if (failure instanceof Failure && failure.status === 404)
          throw new Failure(0);
        throw failure;
      },
    );
    check(receipt.operation === action.type);
    return accepted(record(receipt.ack), state, id, action);
  }
}

export async function readStartReceipt(
  user: Identity,
  sid: string,
  id: string,
  revision: number,
) {
  // Restored tab data must never supply an arbitrary request path.
  check(
    /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(
      id,
    ),
  );
  await current(user);
  const receipt = await request("sessions/" + sid + "/commands/" + id, user);
  check(receipt.operation === "turn.start");
  return accepted(record(receipt.ack), { revision, active: null }, id, {
    type: "turn.start",
  });
}

function accepted(
  reply: Record<string, unknown>,
  state: Pick<Snapshot, "revision" | "active">,
  id: string,
  action: Action | { type: "turn.start" },
) {
  check(
    reply.kind === "ack" &&
      reply.version === 1 &&
      reply.status === "accepted" &&
      reply.requestId === id,
  );
  let turnId: string | undefined;
  if (action.type.startsWith("queue.")) {
    const entry = text(reply.entryId);
    check(
      reply.turnId === undefined &&
        (!("payload" in action && "entryId" in action.payload) ||
          action.payload.entryId === entry),
    );
  } else {
    turnId = text(reply.turnId);
    check(
      reply.entryId === undefined &&
        (action.type === "turn.start" || turnId === state.active?.turnId),
    );
  }
  const revision = sequence(reply.revision);
  check(revision === state.revision + 1);
  return { revision, turnId };
}
