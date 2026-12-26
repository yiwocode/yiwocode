// Only current, effective entries from a single authorized scope belong here.
export type SlashEntry = {
  id: string;
  generation: string;
  name: string;
  source: "platform" | "native" | "skill";
};
type Selection = Pick<SlashEntry, "generation" | "id">;
type Route =
  | { kind: "text" | "literal"; text: string }
  | { kind: "action"; entry: SlashEntry; arguments: string }
  | { kind: "unknown" | "ambiguous" | "stale" | "menu" };

const leading = /^[\p{White_Space}\uFEFF]*\/([^\p{White_Space}\uFEFF]*)/u;

export function delegation(text: string) {
  return (
    text.startsWith("/subagent ") &&
    /[^\p{White_Space}\uFEFF]/u.test(text.slice("/subagent ".length)) &&
    !text.includes("\0") &&
    new TextEncoder().encode(text).length <= 65536
  );
}

// DOM selection offsets are UTF-16 code units. Suppress during IME composition.
export function slashQuery(text: string, caret: number) {
  const match = leading.exec(text);
  const name = match?.[1];
  if (!match || name === undefined || name.includes("/")) return;
  const start = match[0].length - name.length;
  if (
    caret >= start &&
    caret <= match[0].length &&
    Number.isInteger(caret) &&
    !/[\uD800-\uDBFF]$/.test(text.slice(0, caret))
  )
    return text.slice(start, caret);
}

// Preserve the separator and raw arguments. Never evaluate templates or shell syntax.
export function resolveSlash(
  text: string,
  entries: readonly SlashEntry[],
  choice?: Selection,
): Route {
  const match = leading.exec(text);
  const name = match?.[1];
  if (!match || name === undefined)
    return choice ? { kind: "stale" } : { kind: "text", text };
  if (choice) {
    const found = entries.filter((e) => e.id === choice.id);
    const entry = found[0];
    if (
      !name ||
      name.includes("/") ||
      !entry ||
      found.length !== 1 ||
      !entry.id ||
      !entry.generation ||
      entry.generation !== choice.generation ||
      entry.name !== name
    )
      return { kind: "stale" };
    return { kind: "action", entry, arguments: text.slice(match[0].length) };
  }
  if (name.startsWith("/")) {
    const start = match[0].length - name.length;
    return {
      kind: "literal",
      text: text.slice(0, start) + text.slice(start + 1),
    };
  }
  if (name.includes("/")) return { kind: "literal", text };
  if (!name) return { kind: "menu" };
  const matches = entries.filter((e) => e.name === name);
  if (matches.length > 1) return { kind: "ambiguous" };
  return matches[0]
    ? resolveSlash(text, entries, matches[0])
    : { kind: "unknown" };
}

type Descriptor = Selection &
  (
    | { kind: "activate" | "inspect" | "configure" | "resource" | "tool" }
    | {
        kind: "prompt" | "delegate" | "command" | "skill";
        required: boolean;
        maxBytes: number;
      }
  );
type Preparation =
  | { kind: "platform"; id: string }
  | { kind: "complete" | "invalid" | "stale" }
  | { kind: "ready"; input: import("./nativeActions").NativeInput };

// Consume only a resolved route with its matching advertised form.
export function prepareSlash(route: Route, form?: Descriptor): Preparation {
  if (route.kind !== "action") return { kind: "invalid" };
  const { entry, arguments: raw } = route;
  const blank = /^[\p{White_Space}\uFEFF]*$/u.test(raw);
  if (entry.source === "platform" && !form && blank)
    return { kind: "platform", id: entry.id };
  if (!form || form.generation !== entry.generation || form.id !== entry.id)
    return { kind: "stale" };
  if (entry.source !== (form.kind === "skill" ? "skill" : "native"))
    return { kind: "invalid" };
  switch (form.kind) {
    case "inspect":
    case "activate":
      return blank
        ? { kind: "ready", input: { kind: form.kind } }
        : { kind: "invalid" };
    case "configure":
    case "tool":
    case "resource":
      return blank ? { kind: "complete" } : { kind: "invalid" };
    case "skill":
    case "command":
    case "prompt":
    case "delegate": {
      if (
        blank &&
        (form.required || form.kind === "prompt" || form.kind === "delegate")
      )
        return { kind: "complete" };
      if (
        !Number.isSafeInteger(form.maxBytes) ||
        raw.includes("\0") ||
        new TextEncoder().encode(raw).length > Math.min(form.maxBytes, 4096)
      )
        return { kind: "invalid" };
      if (form.kind === "delegate")
        return { kind: "ready", input: { kind: "delegate", task: raw } };
      if (form.kind === "prompt")
        return { kind: "ready", input: { kind: "prompt", text: raw } };
      return { kind: "ready", input: { kind: form.kind, arguments: raw } };
    }
    default:
      return { kind: "invalid" };
  }
}
