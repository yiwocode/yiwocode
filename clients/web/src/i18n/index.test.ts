import { expect, test } from "vitest";
import {
  languages,
  protocolHint,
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
test("a third locale uses named fields and localized or legacy protocol hints", () => {
  const t = {
    language: "fr",
    locale: "fr-CA",
    strings: {
      ...en,
      "pane.mainMessage": "Message dans le volet principal {target}",
    },
  };
  expect(msg(t, "pane.mainMessage", { target: "X" })).toBe(
    "Message dans le volet principal X",
  );
  expect(
    protocolHint(t, { en: "open", fr: "ouvrir", "fr-CA": "ouvrir ici" }),
  ).toBe("ouvrir ici");
  expect(protocolHint(t, { en: "open", fr: "ouvrir" })).toBe("ouvrir");
  expect(protocolHint(t, { en: "open", zh: "打开" })).toBe("open");
  expect(
    protocolHint(translator(resolveLanguage("zh-Hans", [])), {
      en: "open",
      zh: "打开",
    }),
  ).toBe("打开");
});
