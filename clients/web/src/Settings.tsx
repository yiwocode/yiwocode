import { authenticator } from "./Access";
import { AgentHub } from "./AgentHub";
import { msg, type Message } from "./i18n";
import { languages, preference, region } from "./i18n";
import { workspaces } from "./sessions";
import { connect } from "./servers";
import { Failure } from "./api";
import { available, type Profile, type Native } from "./native";
import { Fragment, useEffect, useState, type ReactNode } from "react";
import { useStudio, navButton } from "./Studio";
import { Tool, useLook, useText, Popup, toast } from "./UI";
import { ThinkingChoices, level, profileOf } from "./Models";
import { Icon, more, providers, Glyph, down, spacer } from "./Symbols";
import { agentNames, discover, type Target, type Provider } from "./native";
import { reason } from "./Capabilities";
import { useLoad } from "./Inspector";
import { request, text, destination } from "./api";
import * as admin from "./administration";
import * as policy from "./settings";

function Pref({
  name,
  help,
  children,
}: {
  name: ReactNode;
  help?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="pref">
      <div className="grow">
        <b>{name}</b>
        {help && <p>{help}</p>}
      </div>
      <div className="cluster">{children}</div>
    </div>
  );
}
function Switch({
  name,
  help,
  on,
  change,
}: {
  name: string;
  help: string;
  on: boolean;
  change: (v: boolean) => void;
}) {
  return (
    <Pref name={name} help={help}>
      <button
        className={"switch " + (on ? "on" : "")}
        role="switch"
        aria-label={name}
        aria-checked={on}
        onClick={() => change(!on)}
      />
    </Pref>
  );
}
export function Settings() {
  const d = useStudio(),
    { t, configure, settings, catalog, user } = d;
  const look = useLook(),
    v = look.value;
  function save(changes: Partial<typeof v>) {
    const next = { ...v, ...changes };
    if (!look.save(next)) {
      look.choose(next);
      toast(msg(t, "settings.savedForThisTabOnly"));
    }
  }
  const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl";
  const categories = [
    [
      "general",
      "settings",
      msg(t, "settings.general"),
      msg(t, "settings.setTypingAndWorkspaceDefaults"),
    ],
    [
      "appearance",
      "sun",
      msg(t, "actions.appearance"),
      msg(t, "settings.chooseHowYouReadOnThisDevice"),
    ],
    [
      "agents",
      "terminal",
      msg(t, "settings.agentsAndModels"),
      msg(t, "agents.explain"),
    ],
    [
      "projects",
      "folder",
      msg(t, "settings.projectsAndDirectories"),
      msg(t, "settings.manageTheCurrentServerSProjectsIn"),
    ],
    [
      "servers",
      "monitor",
      msg(t, "settings.servers"),
      msg(t, "settings.switchHostsOrAddAYiwoCodeServer"),
    ],
    [
      "policy",
      "shield",
      msg(t, "settings.runPolicy"),
      msg(t, "settings.reviewConcurrencyIdleAgentsAndApprovalsBefore"),
    ],
    [
      "members",
      "user",
      msg(t, "settings.membersAndAudit"),
      msg(t, "settings.manageProjectAccessSeparatelyFromSessionSharing"),
    ],
    [
      "alerts",
      "bell",
      msg(t, "settings.notifications"),
      msg(t, "settings.chooseWhatNeedsYourAttention"),
    ],
    [
      "shortcuts",
      "keyboard",
      msg(t, "settings.shortcuts"),
      msg(t, "settings.moveBetweenSessionsAndSendMessagesUsing"),
    ],
    [
      "account",
      "user",
      msg(t, "settings.accountAndDevices"),
      msg(t, "settings.reviewYourIdentityDevicesAndProjectMembers"),
    ],
  ] as const;
  const [key, , name, desc] =
    categories.find((c) => c[0] === settings) ?? categories[0];
  useEffect(() => {
    const strip = document.querySelector("#settings .sections");
    if (strip) strip.scrollLeft = 0;
    const reveal = () => {
      strip
        ?.querySelector(".active")
        ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    };
    reveal();
    window.addEventListener("resize", reveal);
    return () => window.removeEventListener("resize", reveal);
  }, [key]);
  function add() {
    d.menu("add");
  }
  return (
    <section id="settings">
      <nav>
        <button className="strong" onClick={() => configure("")}>
          <Icon name="back" />
          {msg(t, "settings.backToWorkspace")}
        </button>
        <div className="section">{msg(t, "settings.settings")}</div>
        <div className="sections">
          {categories.map(([id, icon, title]) => (
            <div key={id} style={{ display: "contents" }}>
              {navButton(icon, title, () => configure(id), null, key === id)}
            </div>
          ))}
        </div>
      </nav>
      <main className="grow scroll" key={key}>
        <div className="settingsBody">
          <h1>{name}</h1>
          <p>{desc}</p>
          {key === "general" && (
            <>
              <h3>{msg(t, "settings.conversation")}</h3>
              <Switch
                name={msg(t, "settings.enterToSend")}
                help={
                  v.enter
                    ? msg(t, "settings.shiftEnterForANewLine")
                    : msg(t, "settings.enterForANewLineCtrlEnter")
                }
                on={v.enter}
                change={(enter) => save({ enter })}
              />
              <Switch
                name={msg(t, "settings.showExecutionSteps")}
                help={msg(t, "settings.showFileOperationsAndTestRunsIn")}
                on={v.trace !== false}
                change={(trace) => save({ trace })}
              />
              <Pref
                name={msg(t, "settings.defaultPermissions")}
                help={msg(t, "settings.appliesToNewSessions")}
              >
                <select
                  aria-label={msg(t, "settings.defaultPermissions")}
                  value={v.permission ?? "ask"}
                  onChange={(e) =>
                    save({
                      permission:
                        e.target.value === "view"
                          ? "view"
                          : e.target.value === "plan"
                            ? "plan"
                            : "ask",
                    })
                  }
                >
                  <option value="ask">{msg(t, "pane.askWhenNeeded")}</option>
                  <option value="view">{msg(t, "inspector.readOnly")}</option>
                  <option value="plan">{msg(t, "pane.plan")}</option>
                </select>
              </Pref>
              <h3>{msg(t, "settings.workspace")}</h3>
              <Switch
                name={msg(t, "settings.expandProjectSidebar")}
                help={msg(t, "settings.keepProjectsVisibleOnWideScreens")}
                on={v.side !== false}
                change={(side) => {
                  d.fold(side);
                  save({ side });
                }}
              />
              <Pref
                name={msg(t, "settings.server")}
                help={d.serverName + " · " + location.origin}
              >
                <button onClick={() => configure("servers")} className="border">
                  {msg(t, "settings.manageConnections")}
                  {more}
                </button>
              </Pref>
              <Pref
                name={msg(t, "settings.language")}
                help={msg(t, "settings.useThisLanguageForTheWorkbench")}
              >
                <select
                  aria-label={msg(t, "settings.language")}
                  value={v.language}
                  onChange={(e) =>
                    save({ language: preference(e.target.value) })
                  }
                >
                  <option value="system">{msg(t, "settings.system")}</option>
                  {languages.map((item) => (
                    <option key={item.id} value={item.id}>
                      {item.name}
                    </option>
                  ))}
                </select>
              </Pref>
            </>
          )}
          {key === "appearance" && (
            <>
              <h3>{msg(t, "settings.theme")}</h3>
              <div className="row">
                {["light", "dark", "system"].map((theme, i) => (
                  <button
                    key={theme}
                    className={"swatch " + (theme === v.theme ? "active" : "")}
                    onClick={() => save({ theme })}
                  >
                    <i className={"sample " + ["", "night", "auto"][i]} />
                    {
                      [
                        msg(t, "settings.light"),
                        msg(t, "settings.dark"),
                        msg(t, "settings.system"),
                      ][i]
                    }
                  </button>
                ))}
              </div>
              <Pref
                name={msg(t, "settings.conversationFontSize")}
                help={msg(t, "settings.appliesToMessageTextOnly")}
              >
                <select
                  aria-label={msg(t, "settings.fontSize")}
                  value={v.size ?? 15}
                  onChange={(e) => save({ size: Number(e.target.value) })}
                >
                  {[14, 15, 17].map((size, i) => (
                    <option key={size} value={size}>
                      {
                        [
                          msg(t, "settings.small"),
                          msg(t, "actions.default"),
                          msg(t, "settings.large"),
                        ][i]
                      }{" "}
                      · {size}px
                    </option>
                  ))}
                </select>
              </Pref>
              <DisplayPreference />
              <Switch
                name={msg(t, "settings.reduceMotion")}
                help={msg(
                  t,
                  "settings.disableTransitionsAndSpinningAnimations",
                )}
                on={!!v.still}
                change={(still) => save({ still })}
              />
            </>
          )}
          {key === "projects" && (
            <>
              <Pref name={d.serverName} help={location.origin}>
                <button className="primary" onClick={add}>
                  <Icon name="plus" />
                  {msg(t, "settings.addProject")}
                </button>
              </Pref>
              {catalog.projects.map((p) => (
                <Pref
                  key={p.id}
                  name={p.name}
                  help={<ProjectFolder project={p} />}
                >
                  <button className="border" onClick={() => d.start(p)}>
                    {msg(t, "pane.newSession")}
                  </button>
                  <Tool
                    icon="more"
                    label={msg(t, "settings.projectOptions")}
                    onClick={(e) =>
                      d.menu("project", e.currentTarget, undefined, p)
                    }
                  />
                </Pref>
              ))}
            </>
          )}
          {key === "agents" && <Agents />}
          {key === "servers" && <Servers />}
          {key === "policy" && <Policy />}
          {key === "members" && <Administration />}
          {key === "alerts" && (
            <>
              <Switch
                name={msg(t, "settings.sessionCompletionAlerts")}
                help={msg(t, "settings.showAnInAppNoticeWhenAnother")}
                on={v.notify !== false}
                change={(notify) => save({ notify })}
              />
              <Pref
                name={msg(t, "settings.systemNotifications")}
                help={
                  d.inbox.mode === "blocked"
                    ? msg(
                        t,
                        "settings.permissionUnavailableInAppNotificationsAreStill",
                      )
                    : msg(t, "settings.onlyShowAGenericUpdateForThis")
                }
              >
                <button
                  className="border"
                  disabled={d.inbox.mode === "requesting"}
                  onClick={d.inbox.toggle}
                >
                  {d.inbox.mode === "enabled"
                    ? msg(t, "settings.disableSystemNotifications")
                    : msg(t, "settings.enableSystemNotifications")}
                </button>
              </Pref>
              <Pref
                name={msg(t, "settings.pendingRequests")}
                help={msg(t, "settings.approvalsAndQuestionsStayUntilHandled")}
              >
                <button className="border" onClick={() => d.menu("inbox")}>
                  {msg(t, "settings.openInbox")}
                </button>
              </Pref>
            </>
          )}
          {key === "shortcuts" &&
            [
              [msg(t, "settings.searchSessionsOrRunCommands"), mod + " K"],
              [msg(t, "settings.newSessionInThisProject"), "Alt N"],
              [msg(t, "settings.openProjectDirectory"), "Alt O"],
              [msg(t, "settings.toggleSidebar"), mod + " B"],
              [msg(t, "settings.viewChanges"), "Alt D"],
              [msg(t, "settings.switchModelInConversation"), mod + " Shift M"],
              [msg(t, "settings.changeAgentInPicker"), mod + " Shift ↑ / ↓"],
              [msg(t, "pane.openAlongside"), msg(t, "settings.shiftClick")],
              [msg(t, "settings.switchPaneFocus"), "F6"],
              [msg(t, "settings.filesCommands"), "@  /"],
              [msg(t, "pane.sendMessage"), v.enter ? "Enter" : mod + " Enter"],
              [
                msg(t, "settings.sendAndStartASession"),
                v.enter ? mod + " Enter" : "Alt Enter",
              ],
              [msg(t, "settings.newLine"), "Shift Enter"],
              [msg(t, "settings.back"), "Esc"],
            ].map(([a, b]) => (
              <Pref key={a} name={a}>
                <kbd>{b}</kbd>
              </Pref>
            ))}
          {key === "account" && (
            <>
              <Pref name={user.username} help={location.host}>
                <span className="avatar">{user.username[0]}</span>
              </Pref>
              <Factor />
              <h3>{msg(t, "settings.signedInDevices")}</h3>
              <Administration own />
              <Pref
                name={msg(t, "settings.membersAndAudit2")}
                help={msg(
                  t,
                  "settings.manageProjectAccessAndReviewRecentActions",
                )}
              >
                <button className="border" onClick={() => configure("members")}>
                  {msg(t, "settings.managePermissions")}
                </button>
              </Pref>
              <button className="border red mt" onClick={d.logout}>
                {msg(t, "settings.signOut")}
              </button>
            </>
          )}
        </div>
      </main>
    </section>
  );
}
function ProjectFolder({ project }: { project: Target }) {
  const { user, t } = useStudio();
  const [inspect, show] = useState(false);
  const data = useLoad(
    async (signal) =>
      inspect
        ? (await workspaces(user, project.id, signal)).find(
            (w) => w.id === project.workspaceId,
          )?.root
        : null,
    project.workspaceId + inspect,
  );
  return inspect ? (
    (data?.value ?? (data ? msg(t, "settings.directoryUnavailable") : "…"))
  ) : (
    <button className="small mute" onClick={() => show(true)}>
      {msg(t, "settings.viewDirectory")}
    </button>
  );
}
function Agents() {
  const [expanded, expand] = useState(false);
  const { catalog, t, menu } = useStudio();
  const [id, set] = useState(""),
    project = catalog.projects.find((p) => p.id === id) ?? catalog.projects[0];
  const look = useLook();
  return (
    <>
      <AgentHub />
      {project ? (
        <details
          className="projectProfiles"
          open={expanded}
          onToggle={(e) => expand(e.currentTarget.open)}
        >
          <summary>{msg(t, "agents.project")}</summary>
          {catalog.projects.length > 1 && (
            <Pref name={msg(t, "pane.project")}>
              <select
                value={project.id}
                aria-label={msg(t, "pane.project")}
                onChange={(e) => set(e.target.value)}
              >
                {catalog.projects.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </Pref>
          )}
          {expanded && (
            <Defaults
              key={
                project.id +
                (look.value.preferred?.agent ?? look.value.agents?.[0] ?? "")
              }
              project={project}
            />
          )}
        </details>
      ) : (
        <button className="primary" onClick={() => menu("add")}>
          {msg(t, "settings.addProject")}
        </button>
      )}
    </>
  );
}
function Defaults({ project }: { project: Target }) {
  const { user, t, starts, serverName, start } = useStudio(),
    look = useLook(),
    pref = look.value.preferred;
  const current =
    providers.find((p) => p === (pref?.agent ?? look.value.agents?.[0])) ??
    providers[0];
  const [agent, choose] = useState<Provider>(current),
    [editing, showProfile] = useState<Profile>(),
    [retry, refresh] = useState(0);
  const report = useLoad(
    (signal) => discover(user, project, signal, agent),
    agent + retry,
  );
  const native = report?.value;
  const model =
    native?.models.find((m) => m.id === pref?.id) ?? native?.models[0];
  const effort =
    model?.efforts.find((e) => e === pref?.effort) ??
    model?.defaultEffort ??
    "";
  function apply(preferred: NonNullable<typeof pref>) {
    // An empty launch screen can cache the previous automatic choice.
    // Compositions with text or attachments retain their original target.
    for (const [workspace, entry] of starts)
      if (!entry.draft && !entry.files.length) starts.delete(workspace);
    const next = { ...look.value, preferred };
    if (!look.save(next)) look.choose(next);
  }
  function save(id: string, level: string) {
    apply({ agent, id, effort: level });
  }
  const [requested, requestDefault] = useState<Provider>();
  useEffect(() => {
    if (requested === agent && native?.status === "ready" && model) {
      requestDefault(undefined);
      save(model.id, effort);
    }
  }, [requested, agent, report]);
  function addProfile() {
    if (!native || !model) return;
    const slot = [1, 2].find((n) => !native.profiles.some((p) => p.slot === n));
    if (!slot) return toast(msg(t, "settings.bothProfileSlotsAreInUse"));
    showProfile({ ...profileOf(native, model, effort), slot, name: "" });
  }
  return (
    <>
      <Pref
        name={msg(t, "settings.defaultAgent")}
        help={msg(t, "settings.youCanAlsoSwitchInTheWorkspace")}
      >
        <select
          value={agent}
          aria-label={msg(t, "settings.defaultAgent")}
          onChange={(e) => {
            const next = e.target.value as Provider;
            choose(next);
            requestDefault(next);
          }}
        >
          {providers.map((p) => (
            <option key={p} value={p}>
              {agentNames[p]}
            </option>
          ))}
        </select>
      </Pref>
      {!report ? (
        <i className="spin" />
      ) : !model || !native ? (
        <div className="banner">
          {requested && msg(t, "settings.defaultUnchanged")}
          {reason(native?.status, t, agentNames[agent])}
          <button onClick={() => refresh((n) => n + 1)}>
            {msg(t, "actions.recheck")}
          </button>
        </div>
      ) : (
        <>
          <Pref name={msg(t, "settings.defaultModel")} help={agentNames[agent]}>
            <select
              value={model.id}
              aria-label={msg(t, "settings.defaultModel")}
              onChange={(e) => {
                const m = native.models.find((m) => m.id === e.target.value)!;
                save(m.id, m.defaultEffort);
              }}
            >
              {native.models.map((m) => (
                <option key={m.id}>{m.id}</option>
              ))}
            </select>
          </Pref>
          <Pref
            name={msg(t, "models.thinkingLevel")}
            help={msg(t, "settings.initialSettingForNewSessions")}
          >
            <select
              value={effort}
              aria-label={msg(t, "models.thinkingLevel")}
              onChange={(e) => save(model.id, e.target.value)}
            >
              {model.efforts.map((l) => (
                <option key={l} value={l}>
                  {level(l, t)}
                </option>
              ))}
            </select>
          </Pref>
        </>
      )}
      <div className="between">
        <h3>{msg(t, "actions.connectionProfiles")}</h3>
        {native?.canManage && native.profileSlots && (
          <button className="border" onClick={addProfile} disabled={!model}>
            <Icon name="plus" />
            {msg(t, "settings.newProfile")}
          </button>
        )}
      </div>
      <p className="info">
        {msg(
          t,
          "settings.keepModelConfigurationsForSeparateSessionsCredentials",
        )}
      </p>
      {native?.profiles.map((p) => (
        <Pref
          key={p.slot}
          name={p.name}
          help={
            agentNames[agent] + " · " + p.model + " · " + level(p.effort, t)
          }
        >
          {native.canManage && native.profileSlots && (
            <Tool
              icon="edit"
              label={msg(t, "settings.editProfile")}
              onClick={() => showProfile(p)}
            />
          )}
          <button
            className="border"
            onClick={() => {
              if (!available(native, p))
                return toast(msg(t, "settings.recheckThisProfileBeforeUse"));
              const draft = starts.get(project.workspaceId);
              if (draft?.draft || draft?.files.length)
                return toast(
                  msg(t, "settings.finishTheDraftInThisProjectBefore"),
                );
              apply({
                agent,
                id: p.model,
                effort: p.effort,
                slot: p.slot,
                revision: p.revision,
                project: project.id,
              });
              start(project);
            }}
          >
            {msg(t, "pane.newSession")}
          </button>
        </Pref>
      ))}
      {editing && native?.canManage && native.profileSlots && (
        <ProfileEditor
          initial={editing}
          native={native}
          project={project}
          close={() => {
            showProfile(undefined);
            refresh((n) => n + 1);
          }}
        />
      )}
      <h3>
        {serverName}
        {msg(t, "settings.agents")}
      </h3>
      {providers.map((provider) => (
        <HostAgent
          key={provider}
          provider={provider}
          project={project}
          current={current}
          activate={(id, effort) => {
            requestDefault(undefined);
            choose(provider);
            apply({ agent: provider, id, effort });
          }}
        />
      ))}
    </>
  );
}
function ProfileEditor({
  initial,
  native,
  project,
  close,
}: {
  initial: Profile;
  native: Native;
  project: Target;
  close: () => void;
}) {
  const { t, user } = useStudio();
  const [item, edit] = useState(initial);
  const [busy, wait] = useState(false),
    [result, report] = useState<
      "ready" | "unavailable" | "unknown" | "stale"
    >();
  const [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  const model = native.models.find((m) => m.id === item.model);
  const locked = busy || result === "unknown" || result === "stale";
  const set = (v: Profile) => {
    edit(v);
    report(undefined);
  };
  async function request(save: boolean) {
    if (locked) return;
    wait(true);
    try {
      const response = await discover(user, project, ctl.signal, "codex");
      const slot = response.profiles.find((p) => p.slot === initial.slot);
      if (
        (slot?.revision ?? 0) !== initial.revision ||
        response.root !== native.root ||
        response.host !== native.host
      ) {
        report("stale");
        return;
      }
      if (!response.canManage || !available(response, item)) throw Error();
      if (save) {
        const updated = await discover(user, project, ctl.signal, "codex", {
          action: "save",
          profile: item,
        });
        if (
          !updated.canManage ||
          updated.host !== native.host ||
          updated.root !== native.root ||
          !available(updated, item)
        )
          throw Error();
      }
      if (save) close();
      else report("ready");
    } catch {
      report(save ? "unknown" : "unavailable");
    } finally {
      wait(false);
    }
  }
  return (
    <Popup title={msg(t, "settings.agentProfile")} close={close} busy={busy}>
      <label>
        {msg(t, "settings.profileName")}
        <input
          className="field"
          value={item.name}
          maxLength={80}
          disabled={locked}
          onChange={(e) => set({ ...item, name: e.target.value })}
        />
      </label>
      <label>
        Agent
        <select className="field" disabled value={native.provider}>
          <option value={native.provider}>{agentNames[native.provider]}</option>
        </select>
      </label>
      <label>
        {msg(t, "models.model")}
        <select
          className="field"
          value={model?.id ?? ""}
          disabled={locked}
          onChange={(e) => {
            const m = native.models.find((v) => v.id === e.target.value);
            if (m)
              set({
                ...item,
                model: m.id,
                serviceRevision: m.serviceRevision,
                effort: m.defaultEffort,
              });
          }}
        >
          {!model && (
            <option value="" disabled>
              {item.model}
            </option>
          )}
          {native.models.map((m) => (
            <option key={m.id}>{m.id}</option>
          ))}
        </select>
      </label>
      <label>
        {msg(t, "models.thinkingLevel")}
        <select
          className="field"
          disabled={locked}
          value={item.effort}
          onChange={(e) => set({ ...item, effort: e.target.value })}
        >
          {model?.efforts.map((v) => (
            <option key={v} value={v}>
              {level(v, t)}
            </option>
          ))}
        </select>
      </label>
      <div className="between mt">
        <button
          className="border"
          disabled={locked}
          onClick={() => request(false)}
        >
          <Icon name="retry" />
          {msg(t, "settings.checkProfile")}
        </button>
        <button
          className="primary"
          disabled={locked || !item.name.trim() || !available(native, item)}
          onClick={() => request(true)}
        >
          {msg(t, "settings.saveProfile")}
        </button>
      </div>
      {result && (
        <div role="status" className="banner">
          {result === "ready"
            ? msg(t, "settings.hostReportsThisSelectionAvailable")
            : result === "stale"
              ? msg(t, "settings.profileChangedCloseToReviewTheLatest")
              : result === "unknown"
                ? msg(t, "settings.saveUnconfirmedCloseToRefreshTheProfiles")
                : msg(t, "settings.hostCannotConfirmThisSelection")}
        </div>
      )}
    </Popup>
  );
}
function HostAgent({
  provider,
  project,
  current,
  activate,
}: {
  provider: Provider;
  project: Target;
  current: string;
  activate: (id: string, effort: string) => void;
}) {
  const { t, user } = useStudio();
  const [retry, setRetry] = useState(0);
  const result = useLoad(
    (signal) => discover(user, project, signal, provider),
    project.id + provider + retry,
  );
  const data = result?.value,
    model = data?.status === "ready" ? data.models[0] : undefined;
  return (
    <Pref
      name={agentNames[provider]}
      help={
        !result
          ? "…"
          : model
            ? data!.models.map((m) => m.id).join(" · ")
            : reason(data?.status, t, agentNames[provider])
      }
    >
      {model ? (
        provider === current ? (
          <span className="green">{msg(t, "settings.default")}</span>
        ) : (
          <button
            className="border"
            onClick={() => activate(model.id, model.defaultEffort)}
          >
            {msg(t, "settings.setDefault")}
          </button>
        )
      ) : (
        <button
          className="border"
          disabled={!result}
          onClick={() => setRetry(retry + 1)}
        >
          {msg(t, "actions.recheck")}
        </button>
      )}
    </Pref>
  );
}
function Servers() {
  const d = useStudio(),
    { user, t } = d;
  const look = useLook();
  const servers = [
    { url: location.origin, name: d.serverName },
    ...(look.value.servers ?? []).filter(
      (item) => destination(item.url, location.href) === item.url,
    ),
  ];
  const [url, edit] = useState<string>();
  const [prior, change] = useState("");
  const [name, label] = useState("");
  function select(url = "", name = "") {
    change(url);
    edit(url);
    label(name);
  }
  function save(next: typeof servers) {
    const prefs = { ...look.value, servers: next };
    if (!look.save(prefs)) {
      look.choose(prefs);
      toast(msg(t, "settings.savedForThisTabOnly"));
    }
  }
  const current = prior === location.origin;
  const addr = current
    ? location.origin
    : url && destination(url, location.href);
  return (
    <>
      <h3>{msg(t, "settings.currentConnection")}</h3>
      <Pref name={d.serverName} help={location.origin + " · " + user.username}>
        <span className="row small">
          {!d.offline && <i className="dot" />}
          {d.offline
            ? msg(t, "settings.offline")
            : msg(t, "settings.connected")}
        </span>
        <button
          className="border"
          onClick={d.offline ? () => void d.refresh() : d.logout}
        >
          {d.offline
            ? msg(t, "inspector.reconnect")
            : msg(t, "settings.disconnectAndSignOut")}
        </button>
      </Pref>
      <Pref
        name={msg(t, "settings.runPolicy2")}
        help={msg(t, "settings.concurrencyApprovalsAndRestartRecovery")}
      >
        <button className="border" onClick={() => d.configure("policy")}>
          {msg(t, "settings.managePolicy")}
          {more}
        </button>
      </Pref>
      <h3>{msg(t, "settings.savedServers")}</h3>
      {servers.map((item) => (
        <Pref key={item.url} name={item.name || item.url} help={item.url}>
          {item.url === location.origin ? (
            <span className="green small">{msg(t, "inspector.inUse")}</span>
          ) : (
            <button className="border" onClick={() => connect(item.url, t)}>
              {msg(t, "settings.connect")}
            </button>
          )}
          <Tool
            icon="edit"
            label={msg(t, "settings.edit") + (item.name || item.url)}
            onClick={() => select(item.url, item.name)}
          />
        </Pref>
      ))}
      {url === undefined ? (
        <button className="border mt" onClick={() => select()}>
          <Icon name="plus" />
          {msg(t, "settings.addServer")}
        </button>
      ) : (
        <div className="banner">
          <b>
            {prior
              ? msg(t, "settings.editConnection")
              : msg(t, "settings.addServer")}
          </b>
          <p className="info">
            {msg(t, "settings.connectionsOpenInASeparateTabYour")}
          </p>
          <label>
            {msg(t, "settings.serverAddress")}
            <input
              className="field"
              value={url}
              readOnly={current}
              autoComplete="off"
              placeholder="https://studio.example.test"
              onChange={(e) => edit(e.target.value)}
            />
          </label>
          <label>
            {msg(t, "settings.displayNameOptional")}
            <input
              className="field"
              value={name}
              maxLength={80}
              onChange={(e) => label(e.target.value)}
            />
          </label>
          {!!url && !addr && (
            <p role="alert" className="small red">
              {msg(t, "settings.enterADifferentHTTPSServerOriginOr")}
            </p>
          )}
          <div className="actions">
            {prior && !current && (
              <button
                className="red"
                onClick={() => {
                  save(servers.filter((item) => item.url !== prior));
                  edit(undefined);
                }}
              >
                {msg(t, "settings.removeConnection")}
              </button>
            )}
            <button onClick={() => edit(undefined)}>
              {msg(t, "actions.cancel")}
            </button>
            <button
              className="primary"
              disabled={!addr}
              onClick={() => {
                if (!addr) return;
                save([
                  ...servers.filter(
                    (item) => item.url !== prior && item.url !== addr,
                  ),
                  { url: addr, name: name.trim() },
                ]);
                edit(undefined);
                if (!prior) connect(addr, t);
              }}
            >
              {prior ? msg(t, "pane.save") : msg(t, "settings.saveAndConnect")}
            </button>
          </div>
        </div>
      )}
      <div className="banner mute">
        {msg(t, "settings.switchingShowsOnlyTheSelectedServerS")}
      </div>
    </>
  );
}
function Confirm({
  title,
  children,
  proof,
  close,
  act,
}: {
  title: string;
  children: ReactNode;
  proof: boolean;
  close: () => void;
  act: (fields: FormData, signal: AbortSignal) => Promise<void>;
}) {
  const t = useText(),
    [busy, wait] = useState(false),
    [error, fail] = useState<false | "retry" | "unknown">(false);
  const [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  return (
    <Popup title={title} close={close} busy={busy}>
      <form
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          const fields = new FormData(e.currentTarget);
          e.currentTarget.reset();
          wait(true);
          try {
            fail(false);
            await act(fields, ctl.signal);
            close();
          } catch (e) {
            fail(
              e instanceof Failure && [400, 401, 403, 422].includes(e.status)
                ? "retry"
                : "unknown",
            );
          } finally {
            wait(false);
          }
        }}
      >
        {children}
        {proof && (
          <>
            <label>
              {msg(t, "settings.currentPassword")}
              <input
                type="password"
                className="field"
                name="password"
                autoComplete="current-password"
                required
              />
            </label>
            <label>
              {msg(t, "settings.verificationOrRecoveryCodeIfEnabled")}
              <input
                name="factor"
                className="field"
                autoComplete="one-time-code"
              />
            </label>
          </>
        )}
        {error && (
          <div className="banner red" role="alert">
            {error === "retry"
              ? msg(t, "settings.checkTheInputAndVerificationDetailsThen")
              : msg(t, "settings.couldNotVerifyTheResultCheckCurrent")}
          </div>
        )}
        <div className="actions">
          <button type="button" disabled={busy} onClick={close}>
            {msg(t, "actions.cancel")}
          </button>
          <button disabled={busy || error === "unknown"} className="primary">
            {msg(t, "inspector.confirm")}
          </button>
        </div>
      </form>
    </Popup>
  );
}
function Policy() {
  const { t, user, configure, serverName } = useStudio(),
    [retry, refresh] = useState(0),
    [conflict, flagConflict] = useState(false),
    [draft, edit] = useState<policy.Draft>({}),
    [preview, review] = useState<policy.Changes>();
  const data = useLoad(
    (signal) => policy.loadSettings(user, signal),
    String(retry),
  );
  const view = data?.value;
  const labels = {
    activeTurns: msg(t, "settings.concurrentTurns"),
    residentAgents: msg(t, "settings.residentAgents"),
    idleMinutes: msg(t, "settings.idleTimeoutMinutes"),
    disconnect: msg(t, "settings.onDisconnect"),
    disconnectGraceSeconds: msg(t, "settings.gracePeriodSeconds"),
    approval: msg(t, "settings.pendingApprovals"),
    approvalTimeoutMinutes: msg(t, "settings.approvalTimeoutMinutes"),
    restart: msg(t, "settings.restartRecovery"),
    history: msg(t, "settings.history"),
  };
  const choices: Record<string, string> = {
    continue: msg(t, "settings.continue"),
    interrupt: msg(t, "settings.interruptAfterGrace"),
    wait: msg(t, "settings.wait"),
    deny: msg(t, "settings.denyOnTimeout"),
    resumeRecoverable: msg(t, "settings.resumeRecoverableWork"),
    historyOnly: msg(t, "settings.historyOnly"),
    longTerm: msg(t, "settings.longTerm"),
  };
  const hints = {
    activeTurns: msg(t, "settings.limitConcurrentTurns"),
    residentAgents: msg(t, "settings.limitResidentAgentInstances"),
    idleMinutes: msg(t, "settings.releaseAgentsAfterThisManyIdleMinutes"),
    disconnect: msg(t, "settings.aTurnMayStopAfterTheGrace"),
    disconnectGraceSeconds: msg(
      t,
      "settings.startsWhenTheLastControllerDisconnects",
    ),
    approval: msg(t, "settings.timeoutAppliesToNewRequestsOnly"),
    approvalTimeoutMinutes: msg(t, "settings.denyAfterThisManyMinutes"),
    restart: msg(t, "settings.unknownOutcomesStillRequireReview"),
    history: msg(t, "settings.subjectToThisServiceSStorageRules"),
  };
  if (!view)
    return !data ? (
      <i className="spin" />
    ) : (
      <div className="banner">
        {msg(t, "settings.checkAdministratorAccess")}
        <button onClick={() => refresh((n) => n + 1)}>
          {msg(t, "pane.retry")}
        </button>
      </div>
    );
  return (
    <>
      <div className="introcard">
        <Icon name="monitor" />
        <div className="grow">
          <b>{location.host}</b>
          <p>
            {location.origin} ·{" "}
            <span>
              {msg(t, "settings.serverRevision")} · {view.revision}
            </span>
          </p>
        </div>
        <button className="border" onClick={() => configure("servers")}>
          {msg(t, "settings.switchConnection")}
        </button>
      </div>
      {conflict && (
        <div className="banner" role="alert">
          {msg(t, "settings.conflictReviewTheUpdatedHostLimitsBefore")}
        </div>
      )}
      {view.fields.map((f) => {
        const key = f.key,
          value = draft[key] === null ? f.initial : (draft[key] ?? f.value);
        function update(value: string | null) {
          edit({ ...draft, [key]: value });
        }
        return (
          <Fragment key={key}>
            {key === "activeTurns" ? (
              <h3>{msg(t, "settings.resourcesAndConcurrency")}</h3>
            ) : key === "disconnect" ? (
              <h3>{msg(t, "settings.offlineAndApprovals")}</h3>
            ) : key === "restart" ? (
              <h3>{msg(t, "settings.restartAndHistory")}</h3>
            ) : null}
            <Pref
              name={labels[key]}
              help={[
                hints[key] +
                  ("min" in f.limits
                    ? msg(t, "settings.range") +
                      f.limits.min +
                      "–" +
                      f.limits.max
                    : ""),
                f.overridden || f.value !== f.effective
                  ? msg(t, "settings.effective") +
                    " · " +
                    (choices[String(f.effective)] ??
                      String(f.effective ?? f.value))
                  : "",
                f.overridden ? msg(t, "settings.saved") + " · " + f.value : "",
                "host" in f.limits && f.limits.host !== null
                  ? msg(t, "settings.hostLimit") + " " + f.limits.host
                  : "",
              ]
                .filter(Boolean)
                .join(" · ")}
            >
              {"choices" in f.limits ? (
                <select
                  aria-label={labels[key]}
                  value={value}
                  disabled={!f.editable}
                  onChange={(e) => update(e.target.value)}
                >
                  {f.limits.choices.map((v) => (
                    <option key={v} value={v}>
                      {choices[v] ?? v}
                    </option>
                  ))}
                </select>
              ) : (
                <input
                  aria-label={labels[key]}
                  className="field number"
                  id={"policy-" + key}
                  type="number"
                  min={f.limits.min}
                  max={f.limits.max}
                  value={value}
                  disabled={!f.editable}
                  onChange={(e) => update(e.target.value)}
                />
              )}
              {f.editable && (
                <Tool
                  icon="retry"
                  label={
                    msg(t, "settings.reset") +
                    " · " +
                    (choices[String(f.initial)] ?? f.initial)
                  }
                  disabled={!f.overridden && draft[key] === undefined}
                  onClick={() => update(null)}
                />
              )}
            </Pref>
          </Fragment>
        );
      })}
      <div className="between policyFooter">
        <button
          onClick={() => {
            edit({});
            refresh((n) => n + 1);
          }}
        >
          {Object.keys(draft).length
            ? msg(t, "settings.undoEdits")
            : msg(t, "inspector.refresh")}
        </button>
        <button
          className="primary"
          disabled={!Object.keys(draft).length}
          onClick={() => {
            try {
              const updates = policy.changes(view.fields, draft);
              if (Object.keys(updates).length) review(updates);
              else toast(msg(t, "settings.noChangesToSave"));
            } catch {
              for (const f of view.fields) {
                if (!("min" in f.limits)) continue;
                const input = document.getElementById("policy-" + f.key);
                if (
                  input instanceof HTMLInputElement &&
                  (!input.checkValidity() || !/^[0-9]+$/.test(input.value))
                ) {
                  input.focus();
                  toast(
                    labels[f.key] +
                      msg(t, "settings.requiresAnIntegerIn") +
                      f.limits.min +
                      "–" +
                      f.limits.max +
                      msg(t, "settings.label"),
                  );
                  return;
                }
              }
              toast(msg(t, "settings.checkTheAllowedRanges"));
            }
          }}
        >
          {msg(t, "settings.reviewChanges")}
        </button>
      </div>
      {preview && (
        <Confirm
          title={msg(t, "settings.reviewRuntimePolicy")}
          proof
          close={() => review(undefined)}
          act={async (fields, signal) => {
            const proof = await policy.authorize(user, fields, signal);
            const recent = await policy.loadSettings(user, signal);
            if (JSON.stringify(recent) !== JSON.stringify(view)) {
              flagConflict(true);
              refresh((n) => n + 1);
              return;
            }
            await policy.saveSettings(
              user,
              view.revision,
              preview,
              proof,
              signal,
            );
            edit({});
            flagConflict(false);
            refresh((n) => n + 1);
          }}
        >
          <p>
            {msg(t, "settings.thisChangeAffectsAllMembersOn")} {serverName}{" "}
            {serverName !== location.host && <span>({location.host})</span>}
          </p>
          {view.fields
            .filter((f) => f.key in preview)
            .map((f) => (
              <div className="resultLine" key={f.key}>
                <b>{labels[f.key]}</b>
                <div className="row">
                  {choices[String(f.value)] ?? f.value} {more}{" "}
                  <strong className="accent">
                    {choices[String(preview[f.key] ?? f.initial)] ??
                      preview[f.key] ??
                      f.initial}
                  </strong>
                </div>
                <small>{hints[f.key]}</small>
                {["activeTurns", "residentAgents"].includes(f.key) && (
                  <small>
                    {msg(t, "settings.projectedLimit")} ·{" "}
                    {policy.projectedLimit(f, preview[f.key]!)}
                  </small>
                )}
              </div>
            ))}
        </Confirm>
      )}
    </>
  );
}
type Directory = Extract<admin.View, { area: "accounts" }>;
type Account = Directory["items"][number];
const roleNames = {
  Admin: "settings.roleNames.Admin",
  Member: "settings.roleNames.Member",
  Viewer: "settings.roleNames.Viewer",
} as const;
const scopes = {
  view: "settings.scopes.view",
  execute: "settings.scopes.execute",
  gitWrite: "settings.scopes.gitWrite",
  executeAndGitWrite: "settings.scopes.executeAndGitWrite",
} as const;
function ProjectPermission({
  project,
  accounts,
  close,
  done,
}: {
  project: Directory["projects"][number];
  accounts: Account[];
  close: () => void;
  done: () => void;
}) {
  const { user, t } = useStudio();
  const [id, select] = useState(
    accounts.find((a) => a.name !== user.username && !a.disabled)?.id ??
      accounts.find((a) => !a.disabled)?.id,
  );
  const [scope, set] = useState<string>();
  const [busy, wait] = useState(false);
  const [retry, reload] = useState(0);
  const [error, fail] = useState(false);
  const [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  const access = useLoad(
    (signal) => admin.membership(user, project.id, signal),
    project.id + retry,
  );
  const data = access?.value;
  const account = accounts.find((a) => a.id === id && !a.disabled);
  const current = (id && data?.grants.get(id)) || "";
  const refresh = () => {
    fail(false);
    set(undefined);
    reload((n) => n + 1);
  };
  return (
    <Popup
      title={msg(t, "settings.editProjectAccess")}
      close={close}
      busy={busy}
    >
      <p>
        {project.name} · {account?.name}
      </p>
      {accounts.length > 1 && (
        <label>
          {msg(t, "settings.member")}
          <select
            className="field"
            value={id}
            disabled={busy}
            onChange={(e) => {
              select(e.target.value);
              set(undefined);
            }}
          >
            {accounts.map((a) => (
              <option key={a.id} value={a.id} disabled={a.disabled}>
                {a.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {!access ? (
        <i className="spin" />
      ) : !data || error ? (
        <div className="banner" role="alert">
          {msg(t, "settings.verifyTheCurrentAccessBeforeContinuing")}
          <button onClick={refresh}>{msg(t, "actions.recheck")}</button>
        </div>
      ) : (
        <>
          <label>
            {msg(t, "settings.accessScope")}
            <select
              className="field"
              disabled={busy || !account}
              value={scope ?? current}
              onChange={(e) => set(e.target.value)}
            >
              {admin.scopes.map((v) => (
                <option value={v} key={v}>
                  {msg(t, scopes[v])}
                </option>
              ))}
              <option value="">{msg(t, "settings.noAccess")}</option>
            </select>
          </label>
          <div className="banner">
            {msg(
              t,
              "settings.executionSharesTheHostEnvironmentRemovingProject",
            )}
          </div>
          <div className="actions">
            <button disabled={busy} onClick={close}>
              {msg(t, "actions.cancel")}
            </button>
            <button
              className="primary"
              disabled={
                !account || busy || scope === undefined || scope === current
              }
              onClick={async () => {
                if (!account || scope === undefined || busy) return;
                wait(true);
                try {
                  await admin.apply(
                    user,
                    {
                      action: "membership",
                      account,
                      project: project.id,
                      name: project.name,
                      revision: data.acl,
                      scope: admin.scopes.find((v) => v === scope) ?? null,
                    },
                    null,
                    ctl.signal,
                  );
                  if (!ctl.signal.aborted) done();
                } catch {
                  fail(true);
                } finally {
                  wait(false);
                }
              }}
            >
              {msg(t, "settings.applyChanges")}
            </button>
          </div>
        </>
      )}
    </Popup>
  );
}
function Audit() {
  const { user, t } = useStudio();
  const [cursor, page] = useState<string | null>(null);
  const [version, retry] = useState(0);
  const result = useLoad(
    (signal) => admin.load(user, { area: "audit" }, cursor, signal),
    JSON.stringify([cursor, version]),
  );
  const view = result?.value;
  function label(code: string) {
    const key = "audit." + code;
    if (key !== "audit.other" && Object.hasOwn(t.strings, key))
      return msg(
        t,
        key as Exclude<Extract<Message, `audit.${string}`>, "audit.other">,
      );
    return msg(t, "audit.other", { code });
  }
  return (
    <>
      <h3>{msg(t, "settings.auditLog")}</h3>
      <p className="info">{msg(t, "settings.recentActionsOnThisHost")}</p>
      {!result ? (
        <i className="spin" />
      ) : view?.area !== "audit" ? (
        <button className="border" onClick={() => retry((n) => n + 1)}>
          {msg(t, "settings.recheckAuditAccess")}
        </button>
      ) : (
        <>
          {!view.items.length && (
            <div className="banner mute">
              {msg(t, "settings.noChangesRecorded")}
            </div>
          )}
          {view.items.map((item) => (
            <details key={item.id}>
              <summary>
                <Pref
                  name={label(item.action)}
                  help={label(item.decision) + " · " + label(item.reason)}
                >
                  <small>{new Date(item.at).toLocaleString(region(t))}</small>
                </Pref>
              </summary>
              <pre className="terminal">{JSON.stringify(item, null, 2)}</pre>
            </details>
          ))}
          {view.next && (
            <button onClick={() => page(view.next)}>
              {msg(t, "inspector.next")}
            </button>
          )}
          {cursor && (
            <button onClick={() => page(null)}>
              {msg(t, "settings.firstPage")}
            </button>
          )}
        </>
      )}
    </>
  );
}
function Administration({ own = false }: { own?: boolean }) {
  const { user, t, expire, refresh: reloadCatalog } = useStudio();
  const [query, open] = useState<admin.Query>(
      own ? { area: "devices", owner: null } : { area: "accounts" },
    ),
    [cursor, page] = useState<string | null>(null),
    [retry, refresh] = useState(0),
    [plan, review] = useState<admin.Plan>(),
    [selected, manage] = useState<Account>(),
    [project, access] = useState<Directory["projects"][number]>();
  const data = useLoad(
    (signal) => admin.load(user, query, cursor, signal),
    JSON.stringify([query, cursor, retry]),
  );
  const view = data?.value;
  function go(query: admin.Query) {
    page(null);
    manage(undefined);
    access(undefined);
    open(query);
    refresh((n) => n + 1);
  }
  return (
    <>
      {!own && <h3>{msg(t, "settings.membersAndProjectAccess")}</h3>}
      {!own && query.area === "devices" && (
        <button className="border" onClick={() => go({ area: "accounts" })}>
          {msg(t, "settings.backToMembers")}
        </button>
      )}
      {!view ? (
        !data ? (
          <i className="spin" />
        ) : (
          <button className="border" onClick={() => go(query)}>
            {msg(t, "settings.checkPermissionsAndRetry")}
          </button>
        )
      ) : view.area === "accounts" ? (
        <>
          {view.items.map((account) => (
            <Pref
              key={account.id}
              name={account.name}
              help={
                account.disabled
                  ? msg(t, "settings.disabled")
                  : account.name === user.username
                    ? msg(t, "settings.signedIn") +
                      " · " +
                      msg(t, roleNames[account.role])
                    : msg(t, roleNames[account.role]) + " · " + location.host
              }
            >
              <button
                className="avatar"
                aria-label={
                  msg(t, "settings.manageAccount") + " · " + account.name
                }
                onClick={() => manage(account)}
              >
                {Array.from(account.name)[0]?.toUpperCase()}
              </button>
            </Pref>
          ))}
          <p className="info mt">
            {msg(t, "settings.projectAccessAndPrivateSessionSharingAre")}
          </p>
          {!view.projects.length && (
            <p className="info">{msg(t, "settings.noProjectsOnThisHost")}</p>
          )}
          {view.projects.map((p) => (
            <Pref
              key={p.id}
              name={p.name}
              help={msg(t, "settings.chooseAMemberToReviewTheirAccess")}
            >
              <button className="border" onClick={() => access(p)}>
                {msg(t, "settings.editAccess")}
              </button>
            </Pref>
          ))}
          <Audit key={retry} />
          {project && (
            <ProjectPermission
              key={project.id}
              project={project}
              accounts={view.items}
              close={() => access(undefined)}
              done={() => {
                go(query);
                void reloadCatalog();
              }}
            />
          )}
          {selected && (
            <Popup title={selected.name} close={() => manage(undefined)}>
              <Pref name={msg(t, "settings.role")} help={selected.id}>
                <select
                  aria-label={msg(t, "settings.role")}
                  value={selected.role}
                  disabled={selected.disabled}
                  onChange={(e) => {
                    manage(undefined);
                    review({
                      action: "role",
                      account: selected,
                      role: admin.roles.find((v) => v === e.target.value)!,
                    });
                  }}
                >
                  {admin.roles.map((role) => (
                    <option key={role} value={role}>
                      {msg(t, roleNames[role])}
                    </option>
                  ))}
                </select>
              </Pref>
              <div className="actions">
                <button
                  className="border"
                  onClick={() => go({ area: "devices", owner: selected })}
                >
                  {msg(t, "settings.devices")}
                </button>
                <button
                  className="red"
                  disabled={selected.disabled}
                  onClick={() => {
                    manage(undefined);
                    review({ action: "disable", account: selected });
                  }}
                >
                  {msg(t, "settings.disable")}
                </button>
              </div>
            </Popup>
          )}
        </>
      ) : view.area === "devices" ? (
        !own && !view.admin ? (
          <div className="banner">
            {msg(t, "settings.onlyAdministratorsCanManageMembersAndView")}
          </div>
        ) : (
          <>
            {view.owner && <h3>{view.owner.name}</h3>}
            {[...view.items]
              .sort((a, b) => Number(b.current) - Number(a.current))
              .map((device) => (
                <Pref
                  key={device.id}
                  name={
                    (device.kind === "web" ? "Web" : "CLI") +
                    " · " +
                    (device.current
                      ? msg(t, "settings.thisDevice")
                      : device.device.slice(0, 12))
                  }
                  help={
                    device.current
                      ? location.host
                      : msg(t, "settings.signedIn2") +
                        " · " +
                        new Date(device.created).toLocaleString(region(t))
                  }
                >
                  {device.current ? (
                    <span className="green small">
                      {msg(t, "settings.online")}
                    </span>
                  ) : (
                    <button
                      className="border"
                      onClick={() =>
                        review({
                          action: "revokeDevice",
                          owner: view.owner,
                          device,
                        })
                      }
                    >
                      {msg(t, "settings.revokeAccess")}
                    </button>
                  )}
                </Pref>
              ))}
          </>
        )
      ) : null}
      {view?.next && (
        <button className="border" onClick={() => page(view.next)}>
          {msg(t, "inspector.next")}
        </button>
      )}
      {cursor && (
        <button onClick={() => page(null)}>
          {msg(t, "settings.firstPage")}
        </button>
      )}
      {plan && (
        <Confirm
          title={msg(t, "settings.reviewAccessChange")}
          proof={plan.action !== "membership"}
          close={() => review(undefined)}
          act={async (fields, signal) => {
            const proof =
              plan.action === "membership"
                ? null
                : await policy.authorize(user, fields, signal, plan.action);
            await admin.apply(user, plan, proof, signal);
            if (plan.action === "revokeDevice" && plan.device.current) expire();
            else go(query);
          }}
        >
          <p>
            {plan.action === "revokeDevice"
              ? [
                  plan.owner?.name ?? user.username,
                  plan.device.kind,
                  plan.device.device,
                  msg(t, "inspector.revoke"),
                ].join(" · ")
              : plan.account.name +
                " → " +
                (plan.action === "role"
                  ? plan.role
                  : plan.action === "disable"
                    ? msg(t, "settings.disable")
                    : plan.name +
                      " · " +
                      (plan.scope ?? msg(t, "settings.noAccess2")))}
          </p>
        </Confirm>
      )}
    </>
  );
}
function Factor() {
  const { user, t, expire, recovery } = useStudio();
  const [open, show] = useState(false),
    [busy, wait] = useState(false),
    [failed, fail] = useState(false),
    [pair, set] = useState<{ id: string; secret: string; uri: string }>();
  const result = useLoad(
    async (signal) =>
      request("auth/factor", user, undefined, undefined, undefined, signal),
    user.deviceId,
  );
  const enabled = result?.value?.enabled;
  function close() {
    if (pair)
      void request("auth/factor", user, {
        action: "cancel",
        challengeId: pair.id,
      }).catch(() => {});
    set(undefined);
    show(false);
    fail(false);
  }
  return (
    <Pref
      name={msg(t, "settings.twoFactorAuthentication")}
      help={
        enabled === true
          ? msg(t, "settings.enabled")
          : msg(t, "settings.authenticatorApp")
      }
    >
      <button
        className="border"
        disabled={
          result?.value?.available !== true || typeof enabled !== "boolean"
        }
        onClick={() => show(true)}
      >
        {enabled ? msg(t, "settings.manage") : msg(t, "settings.setUp")}
      </button>
      {open && (
        <Popup
          title={msg(t, "settings.accountSecurity")}
          busy={busy}
          close={close}
        >
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              if (busy) return;
              const fields = new FormData(e.currentTarget);
              e.currentTarget.reset();
              wait(true);
              try {
                const body = pair
                  ? {
                      action: "verify",
                      challengeId: pair.id,
                      code: text(fields.get("code")),
                    }
                  : enabled
                    ? {
                        action: "disable",
                        password: text(fields.get("password")),
                        code: text(fields.get("code")),
                      }
                    : {
                        action: "enroll",
                        password: text(fields.get("password")),
                      };
                if (pair) recovery(null);
                const data = await request("auth/factor", user, body);
                if (!enabled && !pair) {
                  set({
                    id: text(data.challengeId),
                    ...authenticator(data.provisioningUri),
                  });
                } else if (data.state === "loginRequired") {
                  if (enabled) expire();
                  else if (
                    Array.isArray(data.recoveryCodes) &&
                    data.recoveryCodes.length === 8
                  ) {
                    recovery(data.recoveryCodes.map(text));
                    expire();
                  } else throw Error();
                } else throw Error();
              } catch {
                if (pair) {
                  recovery(undefined);
                  toast(
                    msg(
                      t,
                      "settings.verificationFailedCheckAccountSecurityBeforeRetrying",
                    ),
                  );
                } else fail(true);
              } finally {
                wait(false);
              }
            }}
          >
            <p>{msg(t, "settings.changingThisSettingSignsOutAllDevices")}</p>
            {pair ? (
              <>
                <p>{msg(t, "settings.inYourAuthenticatorAppAddATime")}</p>
                <a className="accent" rel="noreferrer" href={pair.uri}>
                  {msg(t, "access.openAuthenticator")}
                </a>
                <pre className="terminal">{pair.secret}</pre>
              </>
            ) : (
              <label>
                {msg(t, "settings.currentPassword")}
                <input
                  className="field"
                  name="password"
                  type="password"
                  autoComplete="current-password"
                  required
                />
              </label>
            )}
            {(pair || enabled === true) && (
              <label>
                {msg(t, "settings.verificationCode")}
                <input
                  className="field"
                  name="code"
                  autoComplete="one-time-code"
                  required
                />
              </label>
            )}
            {failed && (
              <p role="alert">
                {msg(t, "settings.checkYourCredentialsAndTryAgain")}
              </p>
            )}
            <div className="actions">
              <button className="primary" disabled={busy}>
                {enabled
                  ? msg(t, "settings.disableTwoFactorAuthentication")
                  : msg(t, "settings.continue2")}
              </button>
            </div>
          </form>
        </Popup>
      )}
    </Pref>
  );
}
function DisplayPreference() {
  const { t } = useStudio(),
    { value } = useLook();
  const [expanded, toggle] = useState(false),
    [copy, show] = useState(false);
  const mode = value.thinking,
    open = mode === "fixed" ? !expanded : expanded;
  const status = mode === "status";
  const agent = providers.find(
    (k) => k === (value.preferred?.agent ?? value.agents?.[0]),
  );
  const content = msg(t, "settings.thinkingContentAppearsHereWhenTheAgent");
  const hint =
    mode === "fixed"
      ? msg(t, "settings.followNewLinesScrollUpToPause")
      : status
        ? msg(t, "settings.showStatusUntilThinkingEnds")
        : msg(t, "settings.previewTheLatestLineAndClickTo");
  useEffect(() => toggle(false), [mode]);
  const heading = (
    <>
      <i className="signal" />
      <span className="flowState">{msg(t, "actions.thinking")}</span>
    </>
  );
  return (
    <>
      <h3>{msg(t, "actions.thinkingDisplay")}</h3>
      <p className="info">
        {msg(t, "settings.thinkingFollowsTheCurrentAnswerThisDoes")}
      </p>
      <div className="designPanel">
        <ThinkingChoices />
        <div className="previewWell">
          <div className="row agent">
            <Glyph provider={agent ?? "codex"} />
            <b>{agent ? agentNames[agent] : msg(t, "models.agent")}</b>
            <small>
              {value.preferred?.id} &nbsp;·&nbsp;{" "}
              {msg(t, "settings.stylePreview")}
            </small>
          </div>
          <div id="previewStream">
            <div className="row flowHead">
              {status ? (
                <div className="row flowStatus">{heading}</div>
              ) : (
                <button
                  className="peek"
                  aria-expanded={open}
                  onClick={() => toggle(!expanded)}
                >
                  {heading}
                  {open ? down : more}
                  {!open && <span className="latestFragment">{content}</span>}
                </button>
              )}
              {spacer}
            </div>
            {!status && open && (
              <div className="flowBody" tabIndex={0}>
                {content}
              </div>
            )}
          </div>
        </div>
        <div className="between small mute cluster">
          <span>{hint}</span>
          <button className="border" onClick={() => show(!copy)}>
            <Icon name="spark" />
            {msg(t, "settings.thinkingDisplayDetails")}
          </button>
        </div>
        {copy && (
          <p className="info">
            {msg(t, "settings.onlyPrivateLiveSignalsAreDisplayedThey")}
          </p>
        )}
      </div>
    </>
  );
}
