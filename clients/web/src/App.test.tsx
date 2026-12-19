import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { App } from "./App";

test("renders a named main view", () => {
  expect(renderToStaticMarkup(<App />)).toContain("<h1>YiwoCode</h1>");
});
