import { preference, type Preference } from "./i18n";
import {
  createContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
export type Permission = "ask" | "view" | "plan";
export type ThinkingMode = "compact" | "fixed" | "status";
export const ChangeThinking = createContext<(mode: ThinkingMode) => void>(
  () => {},
);
export const ThinkingPreference = createContext<ThinkingMode>("compact");
export type Presentation = {
  theme: string;
  language: Preference;
  enter: boolean;
  notify?: boolean;
  trace?: boolean;
  still?: boolean;
  side?: boolean;
  pins?: string[];
  folded?: string[];
  aliases?: [string, string][];
  metricOrder?: string[];
  hiddenMetrics?: string[];
  size?: number;
  servers?: { url: string; name: string }[];
  permission?: Permission;
  agents?: string[];
  preferred?: {
    agent: string;
    id: string;
    effort: string;
    project?: string;
    slot?: number;
    revision?: number;
  };
  thinking: ThinkingMode;
};
async function storageKey(owner: string) {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(owner),
  );
  return (
    "yiwo.appearance." +
    Array.from(new Uint8Array(digest), (b) =>
      b.toString(16).padStart(2, "0"),
    ).join("")
  );
}
function load(key: string): Presentation | undefined {
  let data;
  try {
    data = JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return undefined;
  }
  if (
    data &&
    ["dark", "light", "system"].includes(data.theme) &&
    typeof data.enter === "boolean"
  )
    return {
      ...(Array.isArray(data.servers) && {
        servers: data.servers.filter(
          (item: unknown) =>
            !!item &&
            typeof item === "object" &&
            "url" in item &&
            typeof item.url === "string" &&
            "name" in item &&
            typeof item.name === "string",
        ),
      }),
      ...Object.fromEntries(
        ["pins", "folded", "metricOrder", "hiddenMetrics"]
          .filter(
            (key) =>
              Array.isArray(data[key]) &&
              data[key].every((item: unknown) => typeof item === "string"),
          )
          .map((key) => [key, data[key]]),
      ),
      ...(Array.isArray(data.aliases) &&
        data.aliases.every(
          (p: unknown) =>
            Array.isArray(p) &&
            p.length === 2 &&
            p.every((s) => typeof s === "string"),
        ) && { aliases: data.aliases }),
      notify: data.notify !== false,
      permission:
        data.permission === "view" || data.permission === "plan"
          ? data.permission
          : "ask",
      trace: data.trace !== false,
      still: data.still === true,
      side: data.side !== false,
      size: [14, 15, 17].includes(data.size) ? data.size : 15,
      ...(Array.isArray(data.agents) && {
        agents: data.agents
          .filter((v: unknown) => typeof v === "string")
          .slice(0, 64),
      }),
      ...(typeof data.preferred?.agent === "string" &&
      typeof data.preferred.id === "string" &&
      typeof data.preferred.effort === "string"
        ? { preferred: data.preferred }
        : {}),
      theme: data.theme,
      language: preference(data.language, data.zh),
      // Legacy preferences predate Ctrl+Enter as a line break. Only a
      // choice saved with the new bindings can opt out of Enter to send.
      enter: data.composerKeys !== 2 || data.enter,
      thinking:
        data.thinking === "fixed" || data.thinking === "status"
          ? data.thinking
          : "compact",
    };
}

export function usePresentation(owner: string) {
  const [choices, setChoices] = useState(() => new Map<string, Presentation>());
  const [unavailable, setUnavailable] = useState<string>();
  const [stored, setStored] = useState<{
    owner: string;
    key: string;
    value: Presentation | undefined;
  }>();
  useEffect(() => {
    if (!owner) return;
    let current = true;
    void storageKey(owner)
      .then((key) => {
        if (current) setStored({ owner, key, value: load(key) });
      })
      .catch(() => {
        if (current) {
          setStored(undefined);
          setUnavailable(owner);
        }
      });
    return () => {
      current = false;
    };
  }, [owner]);
  const saved = stored?.owner === owner ? stored : undefined;
  // A removal in another tab also retires the model picker in this tab.
  const scope = saved?.key;
  useEffect(() => {
    if (!scope) return;
    function update(e: StorageEvent) {
      if (
        !scope ||
        e.storageArea !== localStorage ||
        (e.key !== null && e.key !== scope)
      )
        return;
      const next = load(scope);
      setStored({ owner, key: scope, value: next });
      setChoices((previous) => {
        const current = previous.get(owner);
        if (!current) return previous;
        const copy = { ...current };
        delete copy.agents;
        delete copy.preferred;
        if (next?.agents) copy.agents = next.agents;
        if (next?.preferred) copy.preferred = next.preferred;
        return new Map(previous).set(owner, copy);
      });
    }
    window.addEventListener("storage", update);
    return () => window.removeEventListener("storage", update);
  }, [owner, scope]);
  const value: Presentation = choices.get(owner) ??
    saved?.value ?? {
      theme: "system",
      language: choices.get("")?.language ?? "system",
      enter: true,
      thinking: "compact" as const,
    };
  // A pending operation belongs to one continuous enrollment. Removing and
  // adding the same agent again must not revive an earlier send intent.
  const memberships = useRef(new Map<string, symbol>());
  const current = useRef(value);
  useLayoutEffect(() => {
    const entries = memberships.current;
    return () => entries.clear();
  }, [owner]);
  useLayoutEffect(() => {
    current.current = value;
    const joined = value.agents ?? [];
    for (const agent of memberships.current.keys())
      if (!joined.includes(agent)) memberships.current.delete(agent);
    for (const agent of joined)
      if (!memberships.current.has(agent))
        memberships.current.set(agent, Symbol());
  }, [value]);
  function joined(agent: string) {
    return memberships.current.has(agent);
  }
  function watch(agent: string) {
    const ticket = memberships.current.get(agent);
    return () => !!ticket && memberships.current.get(agent) === ticket;
  }
  function choose(next: Presentation) {
    setChoices((previous) => {
      const result = new Map(previous);
      result.delete(owner);
      result.set(owner, next);
      if (result.size > 64) {
        const oldest = result.keys().next();
        if (!oldest.done) result.delete(oldest.value);
      }
      return result;
    });
  }
  function save(next: Presentation, editAgents = false) {
    if (!saved) return false;
    try {
      // Saving an unrelated preference from an older render must not
      // restore membership that another tab has withdrawn.
      if (!editAgents) {
        const latest = load(saved.key);
        next = { ...next };
        if (latest?.agents) next.agents = latest.agents;
        else delete next.agents;
        if (next.preferred && !next.agents?.includes(next.preferred.agent))
          delete next.preferred;
      }
      localStorage.setItem(
        saved.key,
        JSON.stringify({ ...next, composerKeys: 2 }),
      );
    } catch {
      return false;
    }
    choose(next);
    return true;
  }
  function remember(preferred: NonNullable<Presentation["preferred"]>) {
    if (joined(preferred.agent)) save({ ...current.current, preferred });
  }
  return {
    value,
    joined,
    watch,
    remember,
    choose,
    save,
    ready: !!saved || unavailable === owner || choices.has(owner),
  };
}
