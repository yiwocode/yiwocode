import { renderToStaticMarkup } from "react-dom/server";
import { test, expect } from "vitest";
import { Thinking } from "./Thinking";
import { ThinkingPreference } from "./Preferences";

test("three layouts keep content and activity independent", () => {
  for (const mode of ["compact", "fixed", "status"] as const) {
    for (const active of [false, true]) {
      for (const text of ["", "sample"]) {
        const value = {
          turnId: "a".repeat(32),
          revision: 1,
          status: active ? ("active" as const) : ("idle" as const),
          limited: false,
          text,
        };
        const view = <Thinking value={value} t={(en) => en} />;
        const html = renderToStaticMarkup(
          <ThinkingPreference.Provider value={mode}>
            {view}
          </ThinkingPreference.Provider>,
        );
        if (mode === "compact")
          expect(html).toEqual(renderToStaticMarkup(view));
        const visible = mode !== "status" && !!text;
        expect(html.includes("sample")).toBe(visible);
        expect(html.includes("Thinking…")).toBe(active);
        expect(html.includes("aria-expanded")).toBe(
          visible && mode === "compact",
        );
        expect(html.includes("thinking-fixed")).toBe(
          visible && mode === "fixed",
        );
        if (!visible && !active) expect(html).toBe("");
      }
    }
  }
});
