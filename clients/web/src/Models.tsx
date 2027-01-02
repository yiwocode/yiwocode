import { useStudio } from "./Studio";
import { msg, type Copy } from "./i18n";
import {
  useImperativeHandle,
  useMemo,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import {
  agentNames,
  discover,
  type Native,
  type Provider,
  type Target,
  type Profile,
} from "./native";
import type { Identity } from "./api";
import { reason } from "./Capabilities";
import { Glyph, Icon, spacer, down } from "./Symbols";
import {
  Popup,
  Tool,
  Section,
  Option,
  tick,
  rule,
  useAgents,
  useLook,
  useText,
  type Anchor,
} from "./UI";

export type ModelChoice = { native: Native; profile: Profile };
export function profileOf(
  native: Native,
  model: Native["models"][number],
  effort?: string,
): Profile {
  return {
    slot: 0,
    name: agentNames[native.provider],
    revision: native.profileSlots
      ? 0
      : (model.serviceRevision ?? native.revision),
    serviceRevision: native.profileSlots ? model.serviceRevision : undefined,
    model: model.id,
    effort:
      effort && model.efforts.includes(effort) ? effort : model.defaultEffort,
  };
}
export function level(effort: string, t: Copy) {
  switch (effort) {
    case "minimal":
      return msg(t, "effort.minimal");
    case "low":
      return msg(t, "effort.low");
    case "medium":
      return msg(t, "effort.medium");
    case "high":
      return msg(t, "effort.high");
    case "xhigh":
      return msg(t, "effort.xhigh");
    case "max":
      return msg(t, "effort.max");
    case "default":
      return msg(t, "effort.default");
    case "off":
      return msg(t, "effort.off");
    case "none":
      return msg(t, "effort.none");
    default:
      return effort;
  }
}
export function ThinkingMenu({ close }: { close: () => void }) {
  const look = useLook(),
    t = useText();
  const options = [
    ["compact", "list", "actions.compact", "models.compactHint"],
    ["fixed", "panel", "actions.full", "models.fixedHint"],
    ["status", "clock", "models.statusOnly", "models.statusHint"],
  ] as const;
  return (
    <>
      <Section>{msg(t, "models.thinkingDisplayThisDevice")}</Section>
      {options.map(([thinking, icon, label, hint]) => (
        <Option
          key={thinking}
          icon={icon}
          label={msg(t, label)}
          detail={msg(t, hint)}
          tail={tick(thinking === look.value.thinking)}
          onClick={() => {
            const next = { ...look.value, thinking };
            if (!look.save(next)) look.choose(next);
            close();
          }}
        />
      ))}
    </>
  );
}
export function ThinkingChoices() {
  const look = useLook(),
    t = useText();
  return (
    <div
      className="segments"
      onKeyDown={(e) => {
        if (!["ArrowLeft", "ArrowRight"].includes(e.key)) return;
        e.stopPropagation();
        e.preventDefault();
        const buttons = [...e.currentTarget.querySelectorAll("button")];
        const next =
          buttons[
            (buttons.indexOf(e.target as HTMLButtonElement) +
              (e.key === "ArrowLeft" ? -1 : 1) +
              buttons.length) %
              buttons.length
          ];
        next?.click();
        next?.focus();
      }}
      aria-label={msg(t, "models.thinkingDisplay")}
    >
      {(["compact", "fixed", "status"] as const).map((mode, i) => (
        <button
          key={mode}
          aria-pressed={look.value.thinking === mode}
          className={look.value.thinking === mode ? "chosenMode" : ""}
          onClick={() => {
            const next = { ...look.value, thinking: mode };
            if (!look.save(next)) look.choose(next);
          }}
        >
          {
            [
              msg(t, "actions.compact"),
              msg(t, "actions.full"),
              msg(t, "models.statusOnly"),
            ][i]
          }
        </button>
      ))}
    </div>
  );
}
export type ModelProps = {
  trigger?: React.Ref<(anchor: HTMLElement, effortOnly: boolean) => void>;
  user: Identity;
  project: Target;
  provider: Provider;
  model: string;
  effort: string;
  select: (choice: ModelChoice) => void;
  existing?: boolean;
  checking?: boolean | undefined;
  recheck?: (() => void) | undefined;
  handoffTargets?: Provider[] | undefined;
  allowed?: (id: string, level: string, agent: Provider) => boolean;
  selectedProfile?: Profile | undefined;
  restore?: HTMLElement | null;
};
export function ModelButtons(props: ModelProps) {
  const t = useText(),
    { provider, model, effort } = props;
  const [open, show] = useState<{ anchor: Anchor; effortOnly: boolean }>();
  const chooser = useRef<HTMLButtonElement>(null);
  useImperativeHandle(
    props.trigger,
    () => (anchor, effortOnly) => show({ anchor, effortOnly }),
    [],
  );
  useEffect(() => {
    function key(e: globalThis.KeyboardEvent) {
      if (
        (e.altKey || ((e.ctrlKey || e.metaKey) && e.shiftKey)) &&
        e.key.toLowerCase() === "m" &&
        !e.isComposing &&
        !document.querySelector("[aria-modal=true]")
      ) {
        const pane = chooser.current?.closest(".pane");
        if (
          pane &&
          !pane.closest("[inert]") &&
          (pane.contains(document.activeElement) ||
            (!document.activeElement?.closest(".pane") &&
              pane.closest("#main")))
        ) {
          e.preventDefault();
          show({
            anchor: pane.querySelector("textarea") ?? chooser.current,
            effortOnly: false,
          });
        }
      }
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  return (
    <>
      <button
        type="button"
        ref={chooser}
        className="strong modelName"
        data-hint={
          agentNames[provider] +
          " · " +
          model +
          " · " +
          msg(t, "models.switchModel") +
          (/Mac|iPhone|iPad/.test(navigator.platform)
            ? " ⌘ Shift M"
            : " Ctrl Shift M")
        }
        onClick={(e) => show({ anchor: e.currentTarget, effortOnly: false })}
      >
        <Glyph provider={provider} tiny />
        <span className="cut">
          <span className="wide">{agentNames[provider]} · </span>
          {props.selectedProfile &&
          (props.selectedProfile.slot ||
            (provider === "agy" && props.selectedProfile.revision))
            ? props.selectedProfile.name + " · "
            : null}
          {model || msg(t, "models.chooseModel")}
        </span>
        {down}
      </button>
      <button
        type="button"
        className="mute"
        data-hint={msg(t, "models.thinkingLevel")}
        onClick={(e) => show({ anchor: e.currentTarget, effortOnly: true })}
      >
        <Icon name="gauge" c="minor" />
        {level(effort || "default", t)}
        {down}
      </button>
      {open && (
        <Models
          {...props}
          {...open}
          close={() => {
            show(undefined);
          }}
        />
      )}
    </>
  );
}
export function Models({
  user,
  project,
  provider,
  model,
  effort,
  select,
  existing,
  checking,
  recheck,
  handoffTargets,
  allowed,
  selectedProfile,
  restore,
  anchor,
  effortOnly,
  close,
}: ModelProps & { anchor: Anchor; effortOnly: boolean; close: () => void }) {
  const t = useText();
  const { configure } = useStudio();
  const { listed } = useAgents();
  const providers = useMemo(
    () =>
      existing
        ? listed.filter(
            (name) => name === provider || handoffTargets?.includes(name),
          )
        : listed,
    [existing, listed, provider, handoffTargets],
  );
  const [selectedTab, group] = useState(provider),
    [role, setRole] = useState(
      provider === "agy" ? (selectedProfile?.revision ?? 0) : 0,
    ),
    [q, search] = useState(""),
    [index, move] = useState(0),
    [pending, choose] = useState(effort),
    [catalog, store] = useState<Partial<Record<Provider, Native | null>>>({}),
    [retry, refresh] = useState(0);
  const list = useRef<HTMLDivElement>(null),
    levels = useRef<HTMLDivElement>(null);
  const tab = providers.includes(selectedTab) ? selectedTab : provider;
  const query = q.trim().toLowerCase();
  const all = !!query;
  useEffect(() => {
    const ctl = new AbortController();
    const agents = all ? providers : [tab];
    for (const name of agents) {
      discover(user, project, ctl.signal, name)
        .catch(() => null)
        .then((value) => {
          if (!ctl.signal.aborted) store((old) => ({ ...old, [name]: value }));
        });
    }
    return () => ctl.abort();
  }, [user, project, tab, all, retry, providers]);
  // Search, keyboard movement and the effort menu use the same selectable rows.
  const items = (all ? providers : [tab]).flatMap((name) => {
    const native = catalog[name];
    if (checking || native?.status !== "ready") return [];
    return native.models.flatMap((m) => {
      if (
        query &&
        !(m.id + " " + agentNames[name]).toLowerCase().includes(query)
      )
        return [];
      const options = m.efforts.filter(
        (level) => !allowed || allowed(m.id, level, name),
      );
      return options.length ? [{ native, m, options }] : [];
    });
  });
  const active = items[index] ?? items[0],
    native = catalog[tab],
    currentIndex = items.findIndex(
      (item) => item.m.id === model && item.native.provider === provider,
    ),
    current = items[currentIndex];
  function levelFor(item: typeof active) {
    const levels = item?.options ?? [];
    return levels.includes(pending)
      ? pending
      : item && levels.includes(item.m.defaultEffort)
        ? item.m.defaultEffort
        : (levels[0] ?? "");
  }
  const options = active?.options ?? [],
    value = levelFor(active);
  useEffect(() => {
    if (!all) move(Math.max(0, currentIndex));
  }, [all, currentIndex, tab]);
  useEffect(() => {
    list.current?.querySelector(".hi")?.scrollIntoView({ block: "nearest" });
  }, [index]);
  function accept(item: typeof active, level: string) {
    if (item?.options.includes(level)) {
      const normal = profileOf(item.native, item.m, level);
      if (!existing && item.native.provider === "agy" && role) {
        const found = item.native.agyAgents.find((a) => a.revision === role);
        if (!found) return;
        Object.assign(normal, found);
      }
      close();
      select({ native: item.native, profile: normal });
    }
  }
  function keys(e: KeyboardEvent<HTMLDivElement>) {
    const k = e.key;
    const key =
      k === "ArrowDown" || k === "ArrowRight"
        ? 1
        : k === "ArrowUp" || k === "ArrowLeft"
          ? -1
          : 0;
    const el = e.target as HTMLElement,
      q = e.currentTarget.querySelector<HTMLInputElement>("#modelSearch");
    if (!q || el.closest("select, .savedProfile, .search button")) return;
    const tabButton = el.closest(".optGrid>div:first-child button");
    const vertical = k === "ArrowUp" || k === "ArrowDown";
    if (vertical && e.shiftKey && (e.ctrlKey || e.metaKey)) {
      group(
        providers[
          (providers.indexOf(tab) + key + providers.length) % providers.length
        ]!,
      );
      search("");
      q.focus();
      move(0);
    } else if (levels.current?.contains(el) && key && options.length) {
      const next =
        (options.indexOf(value) + key + options.length) % options.length;
      choose(options[next]!);
      levels.current.querySelectorAll("button")[next]?.focus();
    } else if (
      (k === "ArrowLeft" && (el !== q || q.selectionStart === 0)) ||
      (k === "Tab" && e.shiftKey && el === q)
    ) {
      e.currentTarget
        .querySelectorAll<HTMLButtonElement>(".optGrid>div:first-child button")
        .item(providers.indexOf(tab))
        ?.focus();
    } else if (
      k === "ArrowRight" &&
      (el !== q || q.selectionEnd === q.value.length)
    ) {
      if (tabButton) el.click();
      else
        levels.current
          ?.querySelector<HTMLButtonElement>('[aria-pressed="true"]')
          ?.focus();
    } else if (vertical && !tabButton && items.length) {
      move((index + items.length + key) % items.length);
      q.focus({ preventScroll: true });
    } else if (k === "Enter" && (el === q || levels.current?.contains(el))) {
      accept(
        active,
        el === q
          ? value
          : (options[
              [...levels.current!.querySelectorAll("button")].indexOf(
                el as HTMLButtonElement,
              )
            ] ?? value),
      );
    } else return;
    e.preventDefault();
  }
  const loading =
    checking ||
    (all
      ? providers.some((name) => catalog[name] === undefined)
      : native === undefined);
  const unavailable = loading ? (
    <div className="modelCaption row" role="status">
      <i className="spin" />
      {msg(t, "agents.checking")}
    </div>
  ) : all && providers.every((name) => catalog[name]?.status === "ready") ? (
    <div className="modelCaption" role="status">
      {msg(t, "models.noMatchingModels")}
    </div>
  ) : (
    <div className="modelCaption">
      {native?.status === "ready"
        ? msg(t, "models.noMatchingModels")
        : reason(native?.status ?? "unavailable", t, agentNames[tab])}
      <button
        className="small"
        onClick={(event) => {
          // Keep Escape working when the loading state removes this button.
          event.currentTarget
            .closest<HTMLElement>('[role="dialog"]')
            ?.focus({ preventScroll: true });
          recheck?.();
          store({});
          refresh((n) => n + 1);
        }}
      >
        {msg(t, "actions.recheck")}
      </button>
    </div>
  );
  return (
    <Popup
      title={
        effortOnly
          ? msg(t, "models.thinkingLevel")
          : msg(t, "models.modelAndEffort")
      }
      kind="menu"
      width={effortOnly ? 245 : 488}
      close={close}
      anchor={anchor}
      {...(!effortOnly && { keys })}
      restore={restore}
    >
      {effortOnly ? (
        <>
          <Section>{msg(t, "models.thinkingLevel")}</Section>
          {current
            ? current.options.map((l) => (
                <Option
                  key={l}
                  label={level(l, t)}
                  tail={tick(l === effort)}
                  onClick={() => accept(current, l)}
                />
              ))
            : unavailable}
        </>
      ) : (
        <>
          <div className="search row">
            <Icon name="search" c="mute" />
            <input
              id="modelSearch"
              autoComplete="off"
              aria-label={msg(t, "models.searchModelsOrAgents")}
              placeholder={msg(t, "models.searchModelsOrAgents")}
              value={q}
              onChange={(e) => {
                search(e.target.value);
                move(0);
              }}
            />
            <button
              className="small accent"
              onClick={() => {
                close();
                configure("agents");
              }}
            >
              {msg(t, "agents.setup")}
            </button>
            <Tool
              icon="x"
              label={msg(t, "models.closeModelPicker")}
              onClick={close}
            />
          </div>
          <div className="optGrid">
            <div>
              <Section>{msg(t, "models.agent")}</Section>
              {providers.map((name) => (
                <button
                  key={name}
                  className="option"
                  aria-pressed={!all && tab === name}
                  onClick={() => {
                    group(name);
                    document.getElementById("modelSearch")?.focus();
                    search("");
                    move(0);
                  }}
                >
                  <Glyph provider={name} tiny />
                  {agentNames[name]}
                </button>
              ))}
            </div>
            <div>
              <div ref={list} id="modelList">
                <Section>
                  {all
                    ? msg(t, "models.searchResults")
                    : msg(t, "models.model")}
                </Section>
                {!all && tab === "grok" && native?.grokHost && (
                  <details className="small banner">
                    <summary>{msg(t, "models.grokHostConfiguration")}</summary>
                    <p>
                      {native.grokHost.projectTrusted
                        ? msg(t, "models.trustedProject")
                        : msg(t, "models.untrustedProject")}
                    </p>
                    <p>
                      {msg(t, "models.instructions")}{" "}
                      {native.grokHost.instructions} · Agent{" "}
                      {native.grokHost.agents} · {msg(t, "models.plugins")}{" "}
                      {native.grokHost.plugins} · MCP {native.grokHost.mcp} ·{" "}
                      {msg(t, "models.skills")} {native.grokHost.skills} ·{" "}
                      {msg(t, "models.hooks")} {native.grokHost.hooks}
                    </p>
                    <p>
                      {msg(
                        t,
                        "models.theseAreConfigurationCountsCheckGrokInspect",
                      )}
                    </p>
                  </details>
                )}
                {items.length
                  ? items.map((item, i) => (
                      <Option
                        key={item.native.provider + item.m.id}
                        label={item.m.id}
                        onHover={() => move(i)}
                        detail={all ? agentNames[item.native.provider] : null}
                        active={item === active}
                        onClick={() => accept(item, levelFor(item))}
                        tail={tick(
                          item.native.provider === provider &&
                            item.m.id === model,
                        )}
                      />
                    ))
                  : unavailable}
              </div>
              {!existing && !all && native?.provider === "agy" && (
                <>
                  {native.agyRoleCheckFailed && (
                    <p role="status">
                      {msg(t, "models.recheckAGYRolesOnTheHost")}
                    </p>
                  )}
                  {(native.agyAgents.length > 0 || !!role) && (
                    <label className="row small">
                      {msg(t, "models.agyAgent")}
                      <select
                        value={role}
                        onChange={(e) => setRole(Number(e.target.value))}
                      >
                        <option value={0}>
                          {msg(t, "models.defaultAgent")}
                        </option>
                        {role !== 0 &&
                          !native.agyAgents.some(
                            (a) => a.revision === role,
                          ) && (
                            <option disabled value={role}>
                              {msg(t, "models.agentUnavailable")}
                            </option>
                          )}
                        {native.agyAgents.map((a) => (
                          <option key={a.revision} value={a.revision}>
                            {a.name}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                </>
              )}
              {!existing &&
                !all &&
                native?.status === "ready" &&
                native.profiles
                  .filter((p) =>
                    items.some(
                      ({ m, options }) =>
                        m.id === p.model &&
                        m.serviceRevision === p.serviceRevision &&
                        options.includes(p.effort),
                    ),
                  )
                  .map((p) => (
                    <button
                      key={p.slot}
                      className="option savedProfile"
                      onClick={() => {
                        select({ native, profile: p });
                        close();
                      }}
                    >
                      {p.name} · {p.model} · {level(p.effort, t)}
                    </button>
                  ))}
              {active && (
                <>
                  {rule}
                  <Section>{msg(t, "models.thinkingLevel")}</Section>
                  <div
                    ref={levels}
                    className="segments intensity"
                    role="group"
                    aria-label={msg(t, "models.thinkingLevel")}
                  >
                    {options.map((l) => (
                      <button
                        key={l}
                        aria-pressed={value === l}
                        onClick={() => choose(l)}
                      >
                        {level(l, t)}
                      </button>
                    ))}
                  </div>
                </>
              )}
            </div>
          </div>
          {active && (
            <div className="currentModel row">
              <div id="modelSelection" className="row grow" aria-live="polite">
                {existing && active.native.provider !== provider
                  ? msg(t, "models.previewHandoffBeforeSwitching")
                  : msg(t, "models.clickAModelToApply") + level(value, t)}
                {spacer}
              </div>
              <span className="small">↵ {msg(t, "models.select")}</span>
            </div>
          )}
        </>
      )}
    </Popup>
  );
}
