import { en } from "./en";
import { zhHans } from "./zh-Hans";

export const languages = [
  { id: "en", name: "English", locale: "en-US", dir: "ltr", strings: en },
  { id: "zh-Hans", name: "中文", locale: "zh-CN", dir: "ltr", strings: zhHans },
] as const;
export type Language = (typeof languages)[number]["id"];
export type Preference = Language | "system";
export type Message = keyof typeof en;

export function preference(raw: unknown, legacy?: unknown): Preference {
  return (
    languages.find((l) => l.id === raw)?.id ??
    (raw === "zh"
      ? "zh-Hans"
      : raw === undefined && typeof legacy === "boolean"
        ? legacy
          ? "zh-Hans"
          : "en"
        : "system")
  );
}
export function resolveLanguage(
  request: Preference,
  locales: readonly string[],
) {
  const allowed =
    request === "system"
      ? languages
      : languages.filter((l) => l.id === request);
  for (const tag of locales) {
    try {
      const loc = new Intl.Locale(tag);
      const language =
        allowed.find((l) => l.id === loc.baseName) ??
        allowed.find(
          (l) => l.id === loc.language + "-" + loc.maximize().script,
        ) ??
        allowed.find((l) => new Intl.Locale(l.id).language === loc.language);
      if (language) return { ...language, locale: loc.baseName };
    } catch {
      continue;
    }
  }
  return allowed[0] ?? languages[0];
}

export type Copy = Readonly<{
  language: string;
  locale: string;
  strings: Readonly<Record<Message, string>>;
}>;
export function translator(l: ReturnType<typeof resolveLanguage>): Copy {
  return { language: l.id, locale: l.locale, strings: l.strings };
}
export function region(t: Copy) {
  return t.locale;
}

// Older protocol catalogs use language-only keys. Prefer exact matches and
// preserve the protocol's English fallback when no translation is supplied.
export function protocolHint(
  t: Copy,
  hints: Readonly<Record<string, string>> & { en: string },
) {
  const base = new Intl.Locale(t.language).language;
  return hints[t.locale] ?? hints[t.language] ?? hints[base] ?? hints.en;
}

type Names<S extends string> = S extends `${string}{${infer Name}}${infer Rest}`
  ? Exclude<Name, ""> | Names<Rest>
  : never;
type Args<K extends Message> = [Names<(typeof en)[K]>] extends [never]
  ? []
  : [Record<Names<(typeof en)[K]>, unknown>];
export function msg<K extends Message>(t: Copy, key: K, ...args: Args<K>) {
  const template = t.strings[key];
  const values: Record<string, unknown> | undefined = args[0];
  return values
    ? template.replace(/\{(\w+)\}/g, (_, name: string) => String(values[name]))
    : template;
}
