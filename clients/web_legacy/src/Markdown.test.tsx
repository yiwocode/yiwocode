import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { Markdown } from "./Markdown";

function block(body: string, ending = "```") {
  return renderToStaticMarkup(
    <Markdown value={"```ts\r\n" + body + ending} t={(en) => en} />,
  );
}

test("copy requires a closed, nonempty block within the raw UTF-8 byte budget", () => {
  const limit = 32 * 1024;
  const boundary = "é".repeat(limit / 2 - 1) + "\r\n";
  expect(block(boundary)).toContain("Copy code");
  for (const body of [
    "x" + boundary,
    "  \r\n",
    "const x = 1\r\r\n",
    "\u001b[31mred\n",
    "\u202eline\n",
    "\u206ftext\n",
    "a\u2028```\n",
  ]) {
    expect(block(body)).not.toContain("Copy code");
  }
  expect(block("\tlet x = 1\n", "")).not.toContain("Copy code");
  expect(block("\tlet x = 1\r\n", "```\r\nAfter")).toContain(
    "1\n</code></pre></div><div>After",
  );
});
