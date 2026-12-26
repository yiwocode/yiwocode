// Negotiated wire types. These do not extend the live submission allowlist.
export type NativeInput =
  | { kind: "inspect" | "activate" | "cancel" }
  | { kind: "configure"; optionId: string }
  | { kind: "prompt"; text: string }
  | { kind: "command" | "skill"; arguments: string }
  | { kind: "delegate"; task: string }
  | { kind: "resource"; resourceId: string; proposalId: string }
  | { kind: "tool"; proposalId: string }
  | { kind: "decide"; interactionId: string; optionId: string }
  | { kind: "answer"; interactionId: string; text: string };

type Scope = {
  bindingId: string;
  generation: string;
  operationId: string;
  invocationId: string;
};
export type NativeAction = {
  type: "native.action";
  payload: Scope & { input: NativeInput };
};

type FailureCode =
  | "INVALID_ARGUMENT"
  | "UNSUPPORTED_CAPABILITY"
  | "AUTH_REQUIRED"
  | "DEVICE_REVOKED"
  | "FORBIDDEN"
  | "NOT_FOUND"
  | "CONFLICT"
  | "SESSION_BUSY"
  | "BINDING_CHANGED"
  | "IDEMPOTENCY_CONFLICT"
  | "CURSOR_EXPIRED"
  | "PREVIEW_EXPIRED"
  | "RECEIPT_EXPIRED"
  | "PAYLOAD_TOO_LARGE"
  | "VERSION_UNSUPPORTED"
  | "RATE_LIMITED"
  | "CAPACITY_EXCEEDED"
  | "PROVIDER_FAILURE"
  | "PROVIDER_AUTH_REQUIRED"
  | "STORAGE_UNAVAILABLE";

export type NativeResult =
  | { kind: "data"; resultId: string }
  | { kind: "applied"; optionId: string }
  | { kind: "effect"; receiptId: string }
  | { kind: "exit"; code: number; receiptId: string }
  | { kind: "failed"; code: FailureCode }
  | { kind: "cancelled" }
  | { kind: "unknown"; attemptId: string };

export type NativeSignal =
  | { kind: "started" }
  | { kind: "output"; text: string }
  | { kind: "toolStarted" | "agentStarted"; childId: string }
  | { kind: "childEnded"; childId: string; outcome: NativeResult }
  | {
      kind: "question";
      feature:
        | "input.answer"
        | "extension.ui.input"
        | "extension.ui.editor"
        | "item.tool.requestUserInput";
      interactionId: string;
      prompt: string;
    }
  | {
      kind: "approval";
      feature:
        | "approval.command"
        | "approval.file"
        | "approval.network"
        | "approval.patch"
        | "approval.permissions"
        | "approval.plan"
        | "approval.tool"
        | "item.commandExecution.requestApproval"
        | "item.fileChange.requestApproval"
        | "item.permissions.requestApproval"
        | "extension.ui.confirm"
        | "extension.ui.select";
      interactionId: string;
      options: string[];
    }
  | { kind: "resolved"; interactionId: string; responseId: string }
  | { kind: "ended"; outcome: NativeResult };

export type NativeEvent = {
  type: "native.event";
  requestId: string;
  payload: Scope & { revision: number; signal: NativeSignal };
};
