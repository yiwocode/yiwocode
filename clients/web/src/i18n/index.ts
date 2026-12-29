import type { Copy } from "../Access";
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

export function translator(l: ReturnType<typeof resolveLanguage>): Copy {
  // Protocol-owned bilingual hints still supply a pair.
  return Object.assign(
    (english: string, chinese: string) =>
      l.id === "zh-Hans" ? chinese : english,
    { language: l.id, locale: l.locale },
  );
}
export function region(t: Copy) {
  return t.locale ?? t("en-US", "zh-CN");
}

type Names<S extends string> = S extends `${string}{${infer Name}}${infer Rest}`
  ? Exclude<Name, ""> | Names<Rest>
  : never;
type Args<K extends Message> = [Names<(typeof en)[K]>] extends [never]
  ? []
  : [Record<Names<(typeof en)[K]>, unknown>];
export function msg<K extends Message>(t: Copy, key: K, ...args: Args<K>) {
  const pack = languages.find((l) => l.id === t.language);
  const template = pack ? pack.strings[key] : t(en[key], zhHans[key]);
  const values: Record<string, unknown> | undefined = args[0];
  return values
    ? template.replace(/\{(\w+)\}/g, (_, name: string) => String(values[name]))
    : template;
}
