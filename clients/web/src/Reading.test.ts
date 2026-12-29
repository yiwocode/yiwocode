import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { translator, languages } from "./i18n";
import { Answer, ToolResult, executionLog } from "./Reading";

function render(value: string) {
  return renderToStaticMarkup(createElement(Answer, { value }));
}

test("GFM replies retain column alignment, nesting and tasks", () => {
  const reply = render(
    "## Schedule\n\n| Team | Cost |\n| --- | ---: |\n| **Design** | 24 |\n\n- [x] ~~draft~~\n  - verify\n\n> next",
  );
  expect(reply).toContain("<h2>Schedule</h2>");
  expect(reply).toContain('<td style="text-align:right">24</td>');
  expect(reply).toContain("<strong>Design</strong>");
  expect(reply).toContain('type="checkbox"');
  expect(reply).toContain("<del>draft</del>");
  expect(reply).toContain("<ul><li>verify</li></ul>");
  expect(reply).toContain("<blockquote>");
});
test("reply links, model HTML and images stay inert", () => {
  const reply = render(
    "[ok](https://example.org/test) [bad](javascript:alert%281%29) [local](/api/data) ![media](https://example.org/image)\n\n<img src=x onerror=alert(1)>\n\n<script>test</script>\n\n\u202e",
  );
  expect(reply).not.toContain("<a ");
  expect(reply).toContain("https://example.org/test");
  expect(reply).not.toMatch(/<img|<script|href="javascript:|\u202e/u);
  expect(reply).toContain("\\u202e");
});
test("only a matching closing fence enables copying during streaming", () => {
  const partial = "~~~~ts\nconst x = 1;\n~~~";
  expect(render(partial)).not.toContain("<button");
  expect(render(partial + "~~")).toContain("<button");
  expect(render("~~~\n" + "例".repeat(11000) + "\n~~~")).not.toContain(
    "<button",
  );
  const line = "| value ".repeat(200);
  expect(
    render(line + "\n" + "|---".repeat(200) + "\n" + "a\n".repeat(500)),
  ).not.toContain("<table");
});

test("the transcript and execution panel distinguish approval from execution", () => {
  const start = {
    type: "tool.started",
    seq: 1,
    turnId: "a",
    itemId: "one",
    detail: "Command",
    label: "",
    timestamp: "",
    length: 0,
    source: "",
    fragment: "",
  };
  const run = { start, output: "" },
    t = translator(languages[0]),
    active = { turnId: "a", state: "waiting_approval" };
  const summary = renderToStaticMarkup(
    createElement(ToolResult, { run, active, expanded: true }),
  );
  expect(summary).toContain("No output reported");
  expect(summary.match(/waiting for approval/g)).toHaveLength(1);
  expect(executionLog([run], t, active)).toContain("Turn waiting for approval");
  expect(executionLog([run], t, { ...active, turnId: "b" })).toContain(
    "Awaiting result",
  );
  expect(
    executionLog(
      [{ ...run, finish: { ...start, type: "tool.completed", detail: "0" } }],
      t,
      active,
    ),
  ).toContain("Exit code 0");
});
