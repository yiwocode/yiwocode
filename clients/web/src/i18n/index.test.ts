import { expect, test } from "vitest";
import {
  languages,
  preference,
  resolveLanguage,
  translator,
  msg,
} from "./index";
import { en } from "./en";

test("language fallback keeps a supported regional locale and migrates legacy preferences", () => {
  expect(preference(undefined, true)).toBe("zh-Hans");
  expect(preference("zh")).toBe("zh-Hans");
  expect(preference("unknown")).toBe("system");
  expect(resolveLanguage("system", ["invalid!", "fr-CH", "zh-SG"]).id).toBe(
    "zh-Hans",
  );
  expect(resolveLanguage("en", ["zh-CN", "en-AU"]).locale).toBe("en-AU");
  const t = translator(resolveLanguage("zh-Hans", ["en-US"]));
  expect(msg(t, "pane.tookSecondsSeconds", { seconds: 42 })).toContain("42");
});
test("all translations preserve named fields", () => {
  const names = (s: string) => s.match(/\{\w+\}/gu)?.sort() ?? [];
  for (const { strings } of languages)
    for (const key of Object.keys(en) as Array<keyof typeof en>) {
      expect(names(strings[key]), key).toEqual(names(en[key]));
    }
});
