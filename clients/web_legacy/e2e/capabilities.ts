// Minimal server projections for browser routing tests. The real server
// supplies the full catalog on native bindings.
export function report(
  binding: { provider: string },
  sessionId: string,
  revision: number,
  state = "idle",
) {
  const yes = { state: "available" };
  const missing = { state: "unavailable", reason: "unsupported" };
  const busy = { state: "unknown", reason: "notProbed" };
  const ready = {
    reported: yes,
    integration: yes,
    effective: state === "idle" ? yes : busy,
  };
  return {
    ...binding,
    sessionId,
    revision,
    state,
    generation: "a".repeat(64),
    literal: binding.provider !== "rpi",
    status: "ready",
    version: "1",
    capabilityCatalog: {
      mode: "native",
      features: {
        "turn.start": ready,
        "session.compact.start":
          binding.provider === "codex"
            ? ready
            : { reported: yes, integration: missing, effective: missing },
        ...(binding.provider === "pi"
          ? { "agent.delegate": ready, reasoning: ready }
          : {}),
      },
    },
  };
}
