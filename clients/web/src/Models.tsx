import {
  useImperativeHandle,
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
import type { Copy } from "./Access";
import { reason } from "./Capabilities";
import { Glyph, Icon, providers, spacer, down } from "./Symbols";
import {
  Popup,
  Tool,
  Section,
  Option,
  tick,
  rule,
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
    revision:
      native.provider === "codex"
        ? 0
        : (model.serviceRevision ?? native.revision),
    serviceRevision:
      native.provider === "codex" ? model.serviceRevision : undefined,
    model: model.id,
    effort:
      effort && model.efforts.includes(effort) ? effort : model.defaultEffort,
  };
}
export function level(effort: string, t: Copy) {
  const labels: Record<string, [string, string]> = {
    minimal: ["Minimal", "最低"],
    low: ["Low", "低"],
    medium: ["Medium", "中"],
    high: ["High", "高"],
    xhigh: ["Extra high", "极高"],
    max: ["Maximum", "最大"],
    default: ["Default", "默认"],
    off: ["Off", "关闭"],
    none: ["None", "无"],
  };
  const pair = labels[effort];
  return pair ? t(...pair) : effort;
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
      aria-label={t("Thinking display", "思考显示方式")}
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
              t("Compact", "精简"),
              t("Full", "完整"),
              t("Status only", "只显示状态"),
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
          t("Switch model", "切换模型") +
          " Ctrl Shift M"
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
          {model || t("Choose model", "选择模型")}
        </span>
        {down}
      </button>
      <button
        type="button"
        className="mute"
        data-hint={t("Thinking level", "思考强度")}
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
  selectedProfile,
  restore,
  anchor,
  effortOnly,
  close,
}: ModelProps & { anchor: Anchor; effortOnly: boolean; close: () => void }) {
  const t = useText();
  const [tab, group] = useState(provider),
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
  }, [user, project, tab, all, retry]);
  const items = (all ? providers : [tab]).flatMap((name) => {
    const native = catalog[name];
    return native
      ? native.models
          .filter(
            (m) =>
              !query ||
              (m.id + " " + agentNames[name]).toLowerCase().includes(query),
          )
          .map((m) => ({ native, m }))
      : [];
  });
  const active = items[index] ?? items[0],
    native = catalog[tab],
    current = native?.models.find((m) => m.id === model);
  const options = active?.m.efforts ?? [],
    value = options.includes(pending)
      ? pending
      : (active?.m.defaultEffort ?? "");
  useEffect(() => {
    if (!all && native)
      move(
        Math.max(
          0,
          native.models.findIndex((m) => m.id === model),
        ),
      );
  }, [native, all, model]);
  useEffect(() => {
    list.current?.querySelector(".hi")?.scrollIntoView({ block: "nearest" });
  }, [index]);
  function accept(item: typeof active, level: string) {
    if (item) {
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
    if (
      el.closest("select, .savedProfile") ||
      !q ||
      el.closest(".segments:not(.intensity),.search button")
    )
      return;
    const tabButton = el.closest(".optGrid>div:first-child button");
    const vertical = k === "ArrowUp" || k === "ArrowDown";
    if (vertical && e.shiftKey && (e.ctrlKey || e.metaKey)) {
      group(
        providers[
          (providers.indexOf(tab) + key + providers.length) % providers.length
        ]!,
      );
      search("");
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
  const unavailable = (
    <div className="modelCaption">
      {native === undefined ? (
        <i className="spin" />
      ) : native?.status === "ready" ? (
        t("No matching models", "没有匹配的模型")
      ) : (
        reason(native?.status ?? "unavailable", t, agentNames[tab])
      )}
      <button className="small" onClick={() => refresh((n) => n + 1)}>
        {t("Recheck", "重新检查")}
      </button>
    </div>
  );
  return (
    <Popup
      title={
        effortOnly
          ? t("Thinking level", "思考强度")
          : t("Model and effort", "模型与思考强度")
      }
      kind="menu"
      width={effortOnly ? 245 : 488}
      close={close}
      anchor={anchor}
      keys={keys}
      restore={restore}
    >
      {effortOnly ? (
        <>
          <Section>{t("Thinking level", "思考强度")}</Section>
          {current && native
            ? current.efforts.map((l) => (
                <Option
                  key={l}
                  label={level(l, t)}
                  tail={tick(l === effort)}
                  onClick={() => accept({ native, m: current }, l)}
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
              aria-label={t("Search models or agents", "搜索模型或 Agent")}
              placeholder={t("Search models or agents", "搜索模型或 Agent")}
              value={q}
              onChange={(e) => {
                search(e.target.value);
                move(0);
              }}
            />
            <Tool
              icon="x"
              label={t("Close model picker", "关闭模型选择")}
              onClick={close}
            />
          </div>
          <div className="optGrid">
            <div>
              <Section>Agent</Section>
              {providers.map((name) => (
                <button
                  key={name}
                  className="option"
                  aria-pressed={!all && tab === name}
                  onClick={() => {
                    group(name);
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
                  {all ? t("Search results", "搜索结果") : t("Model", "模型")}
                </Section>
                {!all && tab === "grok" && native?.grokHost && (
                  <details className="small banner">
                    <summary>
                      {t("Grok host configuration", "Grok 主机配置")}
                    </summary>
                    <p>
                      {native.grokHost.projectTrusted
                        ? t("Trusted project", "项目已受信任")
                        : t("Untrusted project", "项目尚未受信任")}
                    </p>
                    <p>
                      {t("Instructions", "指令")} {native.grokHost.instructions}{" "}
                      · Agent {native.grokHost.agents} · {t("Plugins", "插件")}{" "}
                      {native.grokHost.plugins} · MCP {native.grokHost.mcp} ·{" "}
                      {t("Skills", "技能")} {native.grokHost.skills} ·{" "}
                      {t("Hooks", "钩子")} {native.grokHost.hooks}
                    </p>
                    <p>
                      {t(
                        "These are configuration counts. Check grok inspect on the host for active tools.",
                        "以上是配置项数量。请在主机上通过 grok inspect 核对实际启用的工具。",
                      )}
                    </p>
                  </details>
                )}
                {items.length
                  ? items.map((item, i) => (
                      <Option
                        key={item.native.provider + item.m.id}
                        label={item.m.id}
                        detail={all ? agentNames[item.native.provider] : null}
                        active={item === active}
                        onClick={() => accept(items[i], value)}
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
                      {t(
                        "Recheck AGY roles on the host.",
                        "请在主机核对 AGY 角色。",
                      )}
                    </p>
                  )}
                  {(native.agyAgents.length > 0 || !!role) && (
                    <label className="row small">
                      {t("AGY agent", "AGY 角色")}
                      <select
                        value={role}
                        onChange={(e) => setRole(Number(e.target.value))}
                      >
                        <option value={0}>
                          {t("Default agent", "默认角色")}
                        </option>
                        {role !== 0 &&
                          !native.agyAgents.some(
                            (a) => a.revision === role,
                          ) && (
                            <option disabled value={role}>
                              {t("Agent unavailable", "原角色不可用")}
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
                native?.profiles.map((p) => (
                  <button
                    key={p.slot}
                    className="option savedProfile"
                    disabled={
                      !native.models.some(
                        (m) =>
                          m.id === p.model &&
                          m.serviceRevision === p.serviceRevision &&
                          m.efforts.includes(p.effort),
                      )
                    }
                    onClick={() => {
                      select({ native, profile: p });
                      close();
                    }}
                  >
                    {p.name} · {p.model} · {level(p.effort, t)}
                  </button>
                ))}
              {rule}
              <Section>{t("Thinking level", "思考强度")}</Section>
              <div
                ref={levels}
                className="segments intensity"
                role="group"
                aria-label={t("Thinking level", "思考强度")}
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
              <Section>
                {t("Thinking display · This device", "思考显示 · 此设备")}
              </Section>
              <ThinkingChoices />
              <div className="modelCaption" id="modelHelp">
                {active &&
                  agentNames[active.native.provider] +
                    " · " +
                    active.native.host}
              </div>
            </div>
          </div>
          <div className="currentModel row">
            <div id="modelSelection" className="row grow" aria-live="polite">
              {!active
                ? t("No matching models", "没有匹配的模型")
                : existing && active.native.provider !== provider
                  ? t(
                      "Preview handoff before switching",
                      "选择模型后先预览交接内容",
                    )
                  : t("Click a model to apply · ", "点选模型生效 · ") +
                    level(value, t)}
              {spacer}
            </div>
            <span className="small">↵ {t("Select", "选择")}</span>
          </div>
        </>
      )}
    </Popup>
  );
}
