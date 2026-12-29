import { useState } from "react";
import { msg } from "./i18n";
import { Failure, request, type Identity } from "./api";
import { check, safeText, sequence } from "./sessions";
import { agentNames, type Provider } from "./native";
import { Glyph, Icon, providers, spacer } from "./Symbols";
import { reason } from "./Capabilities";
import { copyText } from "./Reading";
import { useStudio } from "./Studio";
import { useLoad } from "./Inspector";
import { Popup, toast, useLook } from "./UI";

async function inspect(user: Identity, agent: Provider, signal: AbortSignal) {
  const reply = await request(
    "projects/agents?provider=" + agent,
    user,
    undefined,
    undefined,
    undefined,
    signal,
  );
  const status = safeText(reply.status);
  const count = sequence(reply.modelCount);
  check(
    reply.provider === agent &&
      [
        "ready",
        "missing",
        "missingModel",
        "signedOut",
        "unsupportedLogin",
        "unsupported",
        "unavailable",
      ].includes(status) &&
      (status !== "ready" || count > 0),
  );
  return {
    status,
    count,
    host: safeText(reply.host),
    login: reply.login === null ? null : safeText(reply.login),
  };
}
type Report = Awaited<ReturnType<typeof inspect>>;

function Account({ host }: { host?: string | undefined }) {
  const { t, serverName, user } = useStudio();
  return (
    <p className="small mute" style={{ overflowWrap: "anywhere" }}>
      {msg(t, "agents.account")} · <bdi>{user.username}</bdi> ·{" "}
      <bdi>{serverName}</bdi>
      {host && host !== serverName && (
        <>
          <br />
          {msg(t, "agents.host")} · <bdi>{host}</bdi>
        </>
      )}
    </p>
  );
}

export function AgentHub() {
  const { t, serverName, starts } = useStudio(),
    look = useLook();
  const [selected, show] = useState<Provider>(),
    [adding, add] = useState(false);
  const [reports, update] = useState<Partial<Record<Provider, Report>>>({});
  const primary = look.value.preferred?.agent ?? look.value.agents?.[0];
  const listed = [...new Set([primary, ...(look.value.agents ?? [])])].filter(
    (v): v is Provider => !!v && Object.hasOwn(agentNames, v),
  );
  const other = providers.filter((p) => !listed.includes(p));
  function save(agent: Provider, remove = false) {
    const next = { ...look.value, agents: listed.filter((p) => p !== agent) };
    if (!remove) next.agents.unshift(agent);
    if (!remove || agent === primary) delete next.preferred;
    if (!look.save(next)) look.choose(next);
    if (!remove) {
      for (const [id, s] of starts)
        if (!s.draft && !s.files.length && !s.permission) starts.delete(id);
      toast(msg(t, "agents.saved", { agent: agentNames[agent] }));
    }
    show(undefined);
  }
  return (
    <section className="agentHub">
      <div className="between">
        <h3>{msg(t, "agents.active")}</h3>
        {other.length > 0 && (
          <button className="primary" onClick={() => add(true)}>
            <Icon name="plus" />
            {msg(t, "agents.add")}
          </button>
        )}
      </div>
      <Account />
      {!listed.length && <p>{msg(t, "agents.pick", { host: serverName })}</p>}
      {listed.map((p) => (
        <button key={p} className="option" onClick={() => show(p)}>
          <Glyph provider={p} />
          <span className="grow">
            <b>{agentNames[p]}</b>
            <small>
              {reports[p]?.status === "ready"
                ? msg(t, "agents.ready", { count: reports[p]?.count })
                : reports[p]
                  ? reason(reports[p]?.status, t, agentNames[p])
                  : msg(t, "agents.unchecked")}
            </small>
          </span>
          {p === primary && (
            <small className="accent">{msg(t, "agents.primary")}</small>
          )}
          <Icon name="more" />
        </button>
      ))}
      {other.length > 0 && (
        <>
          <h4>{msg(t, "agents.available")}</h4>
          <div className="agentGrid">
            {other.map((p) => (
              <button key={p} className="border" onClick={() => show(p)}>
                <Glyph provider={p} tiny />
                {agentNames[p]}
                {spacer}
                <Icon name="plus" />
              </button>
            ))}
          </div>
        </>
      )}
      <p className="small mute">{msg(t, "agents.notice")}</p>
      {adding && (
        <Popup close={() => add(false)} title={msg(t, "agents.add")}>
          <Account />
          <p>{msg(t, "agents.pick", { host: serverName })}</p>
          {other.map((p) => (
            <button
              className="option"
              key={p}
              onClick={() => {
                add(false);
                show(p);
              }}
            >
              <Glyph provider={p} tiny />
              {agentNames[p]}
              {spacer}
              <Icon name="plus" />
            </button>
          ))}
        </Popup>
      )}
      {selected && (
        <Setup
          key={selected}
          agent={selected}
          added={listed.includes(selected)}
          close={() => show(undefined)}
          save={save}
          report={(r) => update((old) => ({ ...old, [selected]: r }))}
        />
      )}
    </section>
  );
}
function Setup({
  agent,
  added,
  close,
  save,
  report,
}: {
  agent: Provider;
  added: boolean;
  close: () => void;
  save: (agent: Provider, remove?: boolean) => void;
  report: (r: Report) => void;
}) {
  const { t, user } = useStudio();
  const [attempt, retry] = useState(0);
  const result = useLoad(async (signal) => {
    const value = await inspect(user, agent, signal);
    if (!signal.aborted) report(value);
    return value;
  }, agent + attempt);
  const value = result?.value;
  const [provider, specify] = useState("");
  const login = value?.login?.replace(
    "<provider>",
    provider.trim() || "<provider>",
  );
  const copyable =
    login &&
    /^[a-z][a-z0-9-]*(?: [a-zA-Z0-9][a-zA-Z0-9._-]*)+$/.test(login) &&
    (!value?.login?.includes("<provider>") ||
      /^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(provider.trim()));
  return (
    <Popup title={agentNames[agent]} close={close}>
      <div className="row">
        <Glyph provider={agent} />
        <Account host={value?.host} />
      </div>
      {!result ? (
        <p role="status">
          <i className="spin" />
          {msg(t, "agents.checking")}
        </p>
      ) : !value ? (
        <p role="alert" className="banner">
          {result.error instanceof Failure && result.error.status === 403
            ? msg(t, "agents.denied")
            : msg(t, "agents.fail")}
        </p>
      ) : (
        <>
          <p
            role="status"
            className={value.status === "ready" ? "green" : "banner"}
          >
            {value.status === "ready"
              ? msg(t, "agents.ready", { count: value.count })
              : reason(value.status, t, agentNames[agent])}
          </p>
          <details open={value.status !== "ready"}>
            <summary>{msg(t, "agents.login")}</summary>
            {value.login ? (
              <>
                <p>{msg(t, "agents.native", { host: value.host })}</p>
                <div className="cmdPreview">
                  <code>{login}</code>
                </div>
                {value.login.includes("<provider>") && (
                  <label>
                    {msg(t, "agents.provider")}
                    <input
                      value={provider}
                      autoComplete="off"
                      onChange={(e) => specify(e.target.value)}
                    />
                  </label>
                )}
                <button
                  className="border"
                  disabled={!copyable}
                  onClick={() => login && void copyText(login, t)}
                >
                  <Icon name="copy" />
                  {msg(t, "agents.copy")}
                </button>
              </>
            ) : (
              <p>{msg(t, "agents.acp")}</p>
            )}
            <p className="small mute">{msg(t, "agents.shared")}</p>
          </details>
        </>
      )}
      <div className="actions">
        {added && (
          <button className="red" onClick={() => save(agent, true)}>
            {msg(t, "agents.release")}
          </button>
        )}
        <button
          aria-disabled={!result}
          className="border"
          onClick={() => {
            if (result) retry((n) => n + 1);
          }}
        >
          {msg(t, "actions.recheck")}
        </button>
        {value?.status === "ready" && (
          <button className="primary" onClick={() => save(agent)}>
            {added ? msg(t, "agents.makeDefault") : msg(t, "agents.use")}
          </button>
        )}
      </div>
    </Popup>
  );
}
