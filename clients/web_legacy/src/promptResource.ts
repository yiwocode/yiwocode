import { check, rows } from "./sessions";
import { text } from "./api";

export type PromptResource = {
  kind: "template" | "skill";
  name: string;
  revision: string;
};

export function promptResources(value: unknown) {
  const entries = rows(value);
  check(entries.length > 0 && entries.length <= 128);
  const seen = new Set<string>();
  return entries.map((row): PromptResource => {
    const name = text(row.name),
      revision = text(row.revision),
      kind = row.kind;
    const key = String(kind) + "/" + name;
    check(
      (kind === "template" || kind === "skill") &&
        /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/.test(name) &&
        /^[a-f0-9]{64}$/.test(revision) &&
        !seen.has(key),
    );
    seen.add(key);
    return { kind, name, revision };
  });
}
export function matchesResource(entry: PromptResource, draft: string) {
  const prefix = "/" + entry.kind + " " + entry.name;
  return draft === prefix || draft.startsWith(prefix + " ");
}
