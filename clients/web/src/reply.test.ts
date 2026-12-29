import { translator, languages } from "./i18n";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { ReplyChanges } from "./LineReview";
import type { Timeline } from "./replay";

const turn = "a".repeat(32);
const deleted =
  "diff --git a/a b/a\n--- a/a\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n";
const added = "diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -0,0 +1 @@\n+new\n";
function activity(patch: string, n: number): Timeline["activity"] {
  const event = {
    turnId: turn,
    itemId: turn + "-diff-" + n,
    seq: 3 * n,
    label: "",
    detail: "",
    timestamp: "",
    length: 0,
    source: "",
    fragment: "",
  };
  const list = [{ ...event, type: "tool.started" }];
  if (patch)
    list.push({
      ...event,
      seq: event.seq + 1,
      type: "tool.delta",
      detail: patch,
    });
  return [
    ...list,
    { ...event, seq: event.seq + list.length, type: "tool.completed" },
  ];
}
function render(events: Timeline["activity"], latest = turn) {
  return renderToStaticMarkup(
    createElement(ReplyChanges, {
      activity: events,
      latest,
      locate: () => undefined,
      t: translator(languages[0]),
    }),
  );
}
test("reply summary never follows a later message or an empty replacement", () => {
  const edits = activity(deleted + added, 1);
  expect(render(edits)).toContain("-old");
  expect(render(edits, "b".repeat(32))).toBe("");
  expect(render([...edits, ...activity("", 2)])).toBe("");
  expect(render([...edits, ...activity(added, 2).slice(0, -1)])).toBe("");
});
test("a summary excerpt belongs only to the first displayed path", () => {
  const reply = render(activity(deleted + added, 1));
  expect(reply).toContain("<bdi>a</bdi>");
  expect(reply).toContain("<bdi>b</bdi>");
  expect(reply).not.toContain("+new");
  expect(render(activity(deleted, 1))).toContain("-old");
});
