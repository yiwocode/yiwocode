import {
  validLocal,
  type LocalPart,
  validChoice,
  grokTool,
  type Choice,
} from "./structured";
import { matchesResource, type PromptResource } from "./promptResource";
import { resolveSlash } from "./slash";
import { current, Failure, record, request, text, type Identity } from "./api";
import {
  check,
  draftScope,
  sequence,
  snapshot,
  type Snapshot,
  type ReplyFormat,
} from "./sessions";
import type { TurnOptions } from "./profiles";

type Content = { content: { type: "text"; text: string }[] };
export type TurnPart =
  | { type: "text"; text: string }
  | { type: "file" | "image"; attachmentId: string }
  | { type: "file_reference"; path: string; version: string }
  | {
      type: "line_reference";
      path: string;
      version: string;
      startLine: number;
      endLine: number;
    }
  | LocalPart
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
      payload: {
        content: TurnPart[];
        overrides?:
          | TurnOptions
          | { modelForTurn: string; reasoning: string }
          | { resource: PromptResource }
          | { subagent: true }
          | Choice;
      };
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

export type Delivery = {
  type: "queue.add" | "turn.steer" | "turn.follow_up";
  turnId: string;
};

export function available(state: Snapshot, choice: Delivery) {
  if (state.archived || state.shared || state.active?.turnId !== choice.turnId)
    return false;
  switch (choice.type) {
    case "queue.add":
      return (
        state.controls.platformQueue &&
        state.controls.queue.length < 64 &&
        [
          "running",
          "waiting_approval",
          "waiting_input",
          "accepted",
          "dispatched",
        ].includes(state.active.state)
      );
    case "turn.steer":
      return state.controls.steer;
    case "turn.follow_up":
      return state.controls.followUp;
  }
}

export function plainMessage(value: string, literal = true, bang = true) {
  if (!bang && value.trimStart().startsWith("!")) return false;
  const route = resolveSlash(value, []);
  return (
    !!value.trim() &&
    (route.kind === "text" || (route.kind === "literal" && literal)) &&
    !value.includes("\0") &&
    new TextEncoder().encode(value).length <= 4096
  );
}

export function validAnswer(
  value: string,
  count: number,
  format?: ReplyFormat,
) {
  if (format) {
    if (
      count !== 1 ||
      !value.trim() ||
      value.includes("\r") ||
      value.includes("\0") ||
      new TextEncoder().encode(value).length > 4096
    )
      return false;
    if (format.kind === "select") return format.options.includes(value);
    if (format.kind === "confirm") return value === "yes" || value === "no";
    return format.kind === "editor" || !value.includes("\n");
  }
  const lines = value.split("\n");
  if (lines.at(-1) === "") lines.pop();
  return (
    lines.length === count &&
    lines.every(
      (line) => line.trim() && !line.includes("\r") && !line.includes("\0"),
    ) &&
    new TextEncoder().encode(value).length <= 4096
  );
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

export function validateCommand(state: Snapshot, action: Action) {
  if (action.type === "dispatch.resolve") {
    check(
      !state.shared &&
        !state.archived &&
        state.active?.state === "unknown" &&
        action.payload.attemptId === state.controls.resolution?.attemptId,
    );
  }
  if (state.native) {
    check(!state.shared && !state.archived && fitsCommand(state, action));
    // The server resolves transport support. Validate the wire shape and
    // current request identity here, including for new adapters.
    if (action.type === "turn.start") {
      const { content, overrides } = action.payload;
      const [first, ...rest] = content;
      check(!state.active && first);
      if (first.type === "native_command") {
        check(
          !overrides &&
            !rest.length &&
            (first.name === "compact" || validLocal(first)),
        );
      } else {
        check(
          first.type === "text" &&
            first.text.trim() &&
            rest.every(
              (p) =>
                ["line_reference", "file_reference"].includes(p.type) ||
                ("attachmentId" in p && /^[0-9a-f]{32}$/.test(p.attachmentId)),
            ),
        );
        if (overrides) {
          if ("reasoning" in overrides || "modelForTurn" in overrides) {
            check(
              Object.keys(overrides).every((k) =>
                ["reasoning", "modelForTurn"].includes(k),
              ) &&
                (!("reasoning" in overrides) ||
                  /^[a-zA-Z0-9-]{1,32}$/.test(overrides.reasoning ?? "")) &&
                (!("modelForTurn" in overrides) || !!overrides.modelForTurn),
            );
          } else {
            check(
              !rest.length &&
                (grokTool(overrides) ||
                  validChoice(overrides) ||
                  ("resource" in overrides &&
                    matchesResource(overrides.resource, first.text)) ||
                  ("subagent" in overrides && overrides.subagent === true)),
            );
          }
        }
      }
    }
    if (
      action.type === "queue.add" ||
      action.type === "turn.steer" ||
      action.type === "turn.follow_up"
    ) {
      const turnId =
        action.type === "queue.add"
          ? state.active?.turnId
          : action.payload.turnId;
      check(
        turnId &&
          available(state, { type: action.type, turnId }) &&
          (action.type !== "queue.add" ||
            action.payload.bindingId === state.bindingId) &&
          action.payload.content.length === 1 &&
          plainMessage(action.payload.content[0]!.text),
      );
    }
    if (action.type === "queue.update" || action.type === "queue.cancel") {
      const entry = state.controls.queue.find(
        (row) => row.entryId === action.payload.entryId,
      );
      check(
        entry &&
          (action.type === "queue.update"
            ? entry.state === "queued" &&
              entry.text &&
              action.payload.content.length === 1 &&
              plainMessage(action.payload.content[0]!.text)
            : ["queued", "claimed", "blocked"].includes(entry.state)),
      );
    }
    if (action.type === "input.respond") {
      const input = state.controls.input;
      check(
        state.active?.state === "waiting_input" &&
          input?.id === action.payload.inputId &&
          validAnswer(
            action.payload.value,
            input.questionCount,
            input.replyFormat,
          ),
      );
    }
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
}
export async function sendCommand(
  user: Identity,
  state: Snapshot,
  id: string,
  action: Action,
) {
  validateCommand(state, action);
  const route = "sessions/" + state.sid + "/commands";
  try {
    const reply = await request(route, user, envelope(state, id, action));
    return accepted(reply, id, expected(state, action));
  } catch (error) {
    if (
      !state.native ||
      (error instanceof Failure && error.status >= 400 && error.status < 500)
    )
      throw error;
    // A lost acknowledgement must never cause a second dispatch. Read only
    // the receipt for this exact request, after confirming the device.
    const receipt = await readReceipt(user, state, id, expected(state, action));
    check(receipt);
    return receipt;
  }
}

// Retain the acknowledgement target, never an answer or decision payload.
export type Expected = {
  type: Action["type"];
  revision: number;
  turnId?: string;
  entryId?: string;
};
export function expected(state: Snapshot, action: Action): Expected {
  return {
    type: action.type,
    revision: state.revision,
    ...(state.active && { turnId: state.active.turnId }),
    ...("entryId" in action.payload && { entryId: action.payload.entryId }),
  };
}

export async function readReceipt(
  user: Identity,
  state: Snapshot,
  id: string,
  target: Expected,
) {
  // Restored tab data must never supply an arbitrary request path.
  check(
    /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(
      id,
    ),
  );
  await current(user);
  let receipt;
  try {
    receipt = await request("sessions/" + state.sid + "/commands/" + id, user);
  } catch (error) {
    if (!(error instanceof Failure && error.status === 404)) throw error;
    // A delayed POST could still win until a newer revision is observed
    // BEFORE lookup. Missing can also mean hidden. Recheck the same writable
    // binding, and never infer refusal for device-bound start receipts.
    if (
      error.code === "NOT_FOUND" &&
      target.type !== "turn.start" &&
      state.revision > target.revision &&
      draftScope(state)
    ) {
      const fresh = await snapshot(user, state.sid);
      if (
        draftScope(fresh) === draftScope(state) &&
        fresh.revision >= state.revision
      )
        return null;
    }
    throw new Failure(0);
  }
  check(receipt.operation === target.type);
  const ack = accepted(record(receipt.ack), id, target);
  if (
    (receipt.attempt !== undefined || receipt.state !== undefined) &&
    (target.type === "turn.steer" || target.type === "turn.follow_up")
  ) {
    if (receipt.attempt !== undefined) {
      const attempt = record(receipt.attempt);
      check(
        text(attempt.attemptId) &&
          attempt.operation === target.type &&
          attempt.turnId === target.turnId &&
          attempt.bindingId === state.bindingId &&
          attempt.state === receipt.state,
      );
    }
    if (receipt.state === "cancelled") return null;
    check(
      receipt.attempt !== undefined &&
        (receipt.state === "completed" ||
          (target.type === "turn.follow_up" &&
            (receipt.state === "dispatched" || receipt.state === "failed"))),
    );
    return { ...ack, consumed: true };
  }
  return ack;
}

function accepted(
  reply: Record<string, unknown>,
  id: string,
  target: Expected,
) {
  check(
    reply.kind === "ack" &&
      reply.version === 1 &&
      reply.status === "accepted" &&
      reply.requestId === id,
  );
  let turnId: string | undefined;
  if (target.type.startsWith("queue.")) {
    const entry = text(reply.entryId);
    check(
      reply.turnId === undefined &&
        (target.entryId === undefined || target.entryId === entry),
    );
  } else {
    turnId = text(reply.turnId);
    check(
      reply.entryId === undefined &&
        (target.type === "turn.start" || turnId === target.turnId),
    );
  }
  const revision = sequence(reply.revision);
  check(revision === target.revision + 1);
  return { revision, turnId };
}
