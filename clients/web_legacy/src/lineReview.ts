import { id, request, text, type Identity } from "./api";
import { check, rows, sequence } from "./sessions";
import { pathOf, resolveWorkspace } from "./workspace";
import { restoreInputs, type Reference } from "./turnInputs";

export type Source = { ref: Reference; blob: string; content: string };
export type Line = {
  raw: string;
  number?: number;
  hunk?: boolean;
  kind?: string;
};
export function lines(content: string) {
  const result = content.split("\n");
  if (!result.at(-1)) result.pop();
  return result;
}

export async function reviewSource(
  user: Identity,
  sid: string,
  path: string,
  signal: AbortSignal,
): Promise<Source> {
  const data = await request(
    "sessions/" + id(sid) + "/inputs/review?path=" + encodeURIComponent(path),
    user,
    undefined,
    undefined,
    undefined,
    signal,
  );
  const [row] = rows(data.items);
  check(data.sessionId === sid && row && rows(data.items).length === 1);
  const ref = restoreInputs({ items: [row], effort: "", invalid: false })
    .items[0];
  check(
    ref && "path" in ref && ref.path === path && ref.startLine === undefined,
  );
  const blob = text(row.gitBlob);
  check(
    /^[a-f0-9]{40}$/.test(blob) &&
      typeof row.text === "string" &&
      !row.text.includes("\0") &&
      new TextEncoder().encode(row.text).length === ref.size,
  );
  await resolveWorkspace(user, { sid }, signal);
  signal.throwIfAborted();
  return { ref, blob, content: row.text };
}

export async function reports(
  user: Identity,
  sid: string,
  signal: AbortSignal,
) {
  const reply = await request(
    "sessions/" + id(sid) + "/changes?view=turns",
    user,
    undefined,
    undefined,
    undefined,
    signal,
  );
  const items = rows(reply.items).map((item) => {
    check(item.source === "toolReported");
    const files = rows(item.files).map((file) => ({
      path: pathOf(file.path),
      patch: text(file.patch),
    }));
    check(files.length <= 64);
    return {
      turn: id(item.turnId),
      binding: id(item.bindingId),
      seq: sequence(item.seq),
      files,
    };
  });
  check(items.length <= 8 && typeof reply.partial === "boolean");
  await resolveWorkspace(user, { sid }, signal);
  signal.throwIfAborted();
  return { items, partial: reply.partial };
}

// Only a matching postimage and exact context or addition can address a
// current line. Deleted rows and patch metadata carry no destination number.
export function patchLines(patch: string, source?: Source): Line[] {
  const content = lines(source?.content ?? "");
  const blob = /^index [a-f0-9]+\.\.([a-f0-9]{7,40})(?: |$)/m.exec(patch)?.[1];
  let next = 0,
    remaining = 0;
  return lines(patch).map((raw): Line => {
    const hunk = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/.exec(raw);
    if (hunk) {
      next = Number(hunk[1]);
      remaining = Number(hunk[2] ?? 1);
      return { raw, hunk: true, kind: "hunk" };
    }
    if (remaining > 0 && (raw.startsWith("+") || raw.startsWith(" "))) {
      const number = next++;
      remaining--;
      const kind = raw.startsWith("+") ? "added" : "context";
      if (
        blob &&
        source?.blob.startsWith(blob) &&
        content[number - 1] === raw.slice(1)
      )
        return { raw, number, kind };
      return { raw, kind };
    }
    return { raw, kind: raw.startsWith("-") ? "deleted" : "meta" };
  });
}

export function lineAt(content: string, offset: number) {
  const bytes = new TextEncoder().encode(content);
  check(offset <= bytes.length);
  const prefix = new TextDecoder("utf-8", { fatal: true }).decode(
    bytes.subarray(0, offset),
  );
  return prefix.split("\n").length;
}

// Count only hunk bodies. A source line can itself start with "++" or "--".
export function patchStats(patch: string) {
  let added = 0,
    removed = 0,
    hunk = false;
  const excerpt: string[] = [];
  for (const row of lines(patch)) {
    if (row.startsWith("diff --git ")) hunk = false;
    if (row.startsWith("@@ ")) hunk = true;
    if (!hunk || !(row.startsWith("+") || row.startsWith("-"))) continue;
    if (row.startsWith("+")) added++;
    else removed++;
    if (excerpt.length < 2) excerpt.push(row.slice(0, 240));
  }
  return { added, removed, excerpt };
}
