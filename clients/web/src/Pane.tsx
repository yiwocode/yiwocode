import { reviewInputs } from "./drafts";
import { msg } from "./i18n";
import { region } from "./i18n";
import {
  approvalKind,
  compactTokens,
  contextPercent,
  hostAccess,
  withContext,
} from "./display";
import { Usage } from "./DisplayPanel";
import { retire } from "./drafts";
import { hasEvidence } from "./replay";
import { describeCommand } from "./commandCopy";
import { offered, nativeAction, RunDetails, Defaults } from "./MenuCommands";
import { inspections } from "./claudeSession";
import { downloadBranch } from "./branchExport";
import type { Availability } from "./Capabilities";
import { Answer, Question, printable, copyText, ToolResult } from "./Reading";
import { forkBeforeUser, syntax } from "./MenuCommands";
import { authorizeNew, useGrants } from "./useGrants";
import { ReplyChanges } from "./LineReview";
import { TransferStatus, Handoff, Thinking } from "./Actions";
import { providers } from "./Symbols";
import { useAgents, useLook, tick } from "./UI";
import { viewers } from "./history";
import { treeStatus } from "./git";
import { directory, workspaceStatus, changes } from "./Worktrees";
import {
  capabilities,
  addDevice,
  deviceBytes,
  cleanup,
  lookup,
  limits,
  fitsTurn,
  prepareTurn,
  referenceLabel,
  contextFiles,
  emptyInputs,
  type Pick,
  type Selection,
  selectReference,
  type Audience,
} from "./turnInputs";
import { resolveSlash } from "./slash";
import { reviewPage } from "./workspace";
import { Inspector, BranchMenu, useLoad, RunReadings } from "./Inspector";
import {
  useCallback,
  useMemo,
  useEffect,
  useRef,
  useState,
  useLayoutEffect,
  type ReactNode,
} from "react";
import { useStudio, type Channel } from "./Studio";
import {
  workspaces,
  create,
  snapshot,
  type Snapshot,
  draftScope,
} from "./sessions";
import { useConversation, type Conversation } from "./useConversation";
import { useReading } from "./useReading";
import { useCapabilities, availableModel, reason } from "./Capabilities";
import {
  agentNames,
  openNative,
  validProfile,
  discover,
  type Target,
  type Provider,
} from "./native";
import { Avatar, Icon, logo, Glyph, down, more, spacer } from "./Symbols";
import { Tool, Popup, Option, Section, toast, useText } from "./UI";
import {
  level,
  ModelButtons,
  ThinkingMenu,
  profileOf,
  type ModelChoice,
} from "./Models";
import { errorHint } from "./locale";
import { content, available, validAnswer } from "./commands";
import { transcript, result } from "./messages";
import { Failure } from "./api";
import { changeSession } from "./history";

import type { Permission } from "./presentation";
type Room = Extract<Channel, { room: Snapshot }>;
function Header({
  project,
  title,
  secondary,
  room,
}: {
  project: Target | undefined;
  title: string;
  secondary: boolean;
  room?: Snapshot;
}) {
  const d = useStudio(),
    { t, side, toggle, narrow, menu, panel, showPanel, peer } = d;
  return (
    <header className="topbar row">
      {!secondary && (narrow || !side) && (
        <Tool
          icon={narrow ? "menu" : "panel"}
          label={msg(t, "pane.openSidebar")}
          onClick={toggle}
        />
      )}
      <div className="row grow g0">
        {!secondary && (
          <>
            <button
              className="mute"
              aria-label={msg(t, "pane.switchProject")}
              onClick={(e) => menu("projects", e.currentTarget)}
            >
              <span className="cut">{project?.name ?? location.host}</span>
            </button>
            {more}
          </>
        )}
        <button
          className="title"
          onClick={(e) =>
            room
              ? menu(
                  "session",
                  e.currentTarget,
                  d.entries.find((i) => i.session.id === room.sid),
                )
              : menu("projects", e.currentTarget)
          }
        >
          <span className="cut">
            <span className="tags cut">
              {room?.native?.root ?? project?.name} · {d.serverName}
            </span>
            {room?.shared ? msg(t, "pane.shared") : ""}
            {title}
          </span>
          {down}
        </button>
      </div>
      <div className="row tools">
        {secondary ? (
          <>
            <Tool
              icon="swap"
              label={msg(t, "pane.swapPanes")}
              onClick={d.swap}
            />
            <Tool
              icon="x"
              label={msg(t, "pane.closeParallelSession")}
              onClick={() => d.pair(undefined)}
            />
          </>
        ) : (
          <>
            <Tool
              icon="split"
              label={msg(t, "pane.openAlongside")}
              c={peer ? "on" : ""}
              onClick={() => (peer ? d.pair(undefined) : menu("split"))}
            />
            {!room?.shared && (
              <Tool
                icon="folder"
                label={msg(t, "pane.workspaceFiles")}
                c={"folderAction " + (panel === "files" ? "on" : "")}
                onClick={() => showPanel("files")}
              />
            )}
            <Tool
              icon="terminal"
              label={msg(t, "pane.runOutput")}
              c={"wide " + (panel === "output" ? "on" : "")}
              onClick={() => showPanel("output")}
            />
            {!room?.shared && (
              <Tool
                icon="diff"
                label={msg(t, "linereview.viewChanges")}
                c={panel === "diff" ? "on" : ""}
                onClick={() => showPanel("diff")}
              />
            )}
            <Tool
              icon="edit"
              label={msg(t, "pane.newSession")}
              c="short"
              onClick={(e) =>
                !e.shiftKey && !d.phone && d.catalog.projects.length > 1
                  ? menu("newProject", e.currentTarget)
                  : d.start(project)
              }
            />
          </>
        )}
      </div>
    </header>
  );
}
function Welcome({
  project,
  root,
}: {
  project: Target | undefined;
  root?: string | undefined;
}) {
  const { t, menu, serverName } = useStudio();
  return (
    <div className="empty stack">
      {logo}
      <h2>
        {msg(t, "pane.whatWouldYouLikeToDoIn") +
          (project?.name ?? location.host) +
          msg(t, "pane.today")}
      </h2>
      <button
        className="mute small"
        onClick={(e) => menu("projects", e.currentTarget)}
      >
        <Icon name="folder" />
        <span className="cut">
          {serverName} · {root ?? project?.name}
        </span>
        {down}
      </button>
    </div>
  );
}
function Prompts({ fill }: { fill: (text: string) => void }) {
  const t = useText();
  return (
    <div className="cluster paper" style={{ justifyContent: "center" }}>
      {[
        msg(t, "pane.exploreTheProject"),
        msg(t, "pane.reviewCurrentChanges"),
        msg(t, "pane.planImplementation"),
      ].map((p, i) => (
        <button key={p} className="border mute" onClick={() => fill(p)}>
          <Icon name={(["folder", "diff", "list"] as const)[i]!} />
          {p}
        </button>
      ))}
    </div>
  );
}
export function Pane({
  channel,
  secondary,
}: {
  channel: Channel;
  secondary: boolean;
}) {
  return "room" in channel ? (
    <Reader initial={channel} secondary={secondary} />
  ) : (
    <NewSession project={channel.project} secondary={secondary} />
  );
}
function NewSession({
  project,
  secondary,
}: {
  project: Target;
  secondary: boolean;
}) {
  const { t, user, created, refresh, start, serverName, configure } =
    useStudio();
  const [retry, recheck] = useState(0);
  const spaces = useLoad(
    (signal) => workspaces(user, project.id, signal),
    project.id + retry,
  );
  const here = spaces?.value?.find((w) => w.id === project.workspaceId);
  const [authorized, authorize] = useState<ModelChoice>();
  const { starts } = useStudio();
  const prior = starts.get(project.workspaceId);
  const [opened, rememberRoom] = useState(prior?.opened);
  function hold({ sid, bindingId, epoch, revision, draftReset }: Snapshot) {
    rememberRoom({ sid, bindingId, epoch, revision, draftReset });
  }
  const look = useLook(),
    { preferred, primary, listed } = useAgents();
  const [selectedMode, changePermission] = useState<Permission | undefined>(
    prior?.permission,
  );
  const permission = selectedMode ?? look.value.permission ?? "ask";

  const [selection, choose] = useState<ModelChoice | undefined>(prior?.choice),
    [generation, rediscover] = useState(0),
    [draft, edit] = useState(prior?.draft ?? ""),
    [busy, wait] = useState(false),
    [error, fail] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  const [files, attach] = useState<Selection[]>(prior?.files ?? []);
  const retained = selection?.native.provider;
  const removed = retained && !listed.includes(retained);
  const provider = removed ? primary : (retained ?? primary);
  const discovery = useLoad(
    async (signal) =>
      here?.execute && provider && !removed
        ? discover(user, project, signal, provider)
        : null,
    JSON.stringify([
      user.serverId,
      user.username,
      user.deviceId,
      project.id,
      project.workspaceId,
      project.managed,
      here?.execute,
      provider,
      removed,
      preferred,
      retry,
      generation,
    ]),
  );
  // A remembered choice identifies the intended target. Only a fresh report
  // can supply the current capabilities for the launch controls.
  const launch = useMemo((): { choice?: ModelChoice; error?: string } => {
    if (!provider || removed || !here?.execute || !discovery) return {};
    const native = discovery.value;
    if (!native)
      return {
        error:
          (discovery.error instanceof Failure &&
            errorHint(discovery.error.code, t)) ||
          msg(t, "pane.modelDiscoveryFailedCheckTheHostAnd"),
      };
    if (selection) {
      const { profile, native: previous } = selection;
      if (
        native.host !== previous.host ||
        native.root !== previous.root ||
        native.models.find((m) => m.id === profile.model)?.serviceRevision !==
          previous.models.find((m) => m.id === profile.model)
            ?.serviceRevision ||
        !validProfile(native, profile)
      )
        return { error: msg(t, "pane.launchChanged") };
      return { choice: { native, profile } };
    }
    const pref = preferred?.agent === provider ? preferred : undefined;
    const model = pref
      ? native.models.find((m) => m.id === pref.id)
      : native.models[0];
    if (native.status !== "ready" || !native.models.length)
      return { error: msg(t, "pane.noAvailableModelsCheckTheAgentOn") };
    if (!model)
      return { error: msg(t, "pane.defaultModelUnavailableChooseAModel") };
    const profile =
      pref?.project === project.id && pref.slot
        ? native.profiles.find(
            (p) =>
              p.slot === pref.slot &&
              p.revision === pref.revision &&
              p.model === pref.id &&
              p.effort === pref.effort,
          )
        : profileOf(native, model, pref?.effort);
    if (
      !profile ||
      !validProfile(native, profile) ||
      (pref && pref.effort !== profile.effort)
    )
      return { error: msg(t, "pane.profileChangedSelectAProfileAgain") };
    return { choice: { native, profile } };
  }, [
    removed,
    here?.execute,
    discovery,
    selection,
    preferred,
    provider,
    project.id,
    t,
  ]);
  const { choice, error: discoveryError } = launch;
  const autoChosen =
    !!choice &&
    authorized?.native === choice.native &&
    JSON.stringify(authorized.profile) === JSON.stringify(choice.profile);
  useLayoutEffect(() => {
    if (!selection && choice && (draft || files.length)) choose(choice);
    if (draft || files.length || choice || selection)
      starts.set(project.workspaceId, {
        draft,
        files,
        choice: choice ?? selection,
        opened,
        permission: selectedMode,
        projectId: project.id,
      });
    else starts.delete(project.workspaceId);
  }, [
    draft,
    files,
    choice,
    selection,
    opened,
    selectedMode,
    starts,
    project.workspaceId,
    project.id,
  ]);
  const gitTarget = {
    user,
    project: project.id,
    workspace: project.workspaceId,
  };
  const checkout = useLoad(
    async (signal) =>
      choice?.native.git ? treeStatus(gitTarget, signal) : null,
    JSON.stringify([project.workspaceId, choice?.native.git, retry]),
  );
  const checking =
    !spaces ||
    (!!provider &&
      !removed &&
      !!here?.execute &&
      ((!choice && !discoveryError) || (!!choice?.native.git && !checkout)));
  const canStart =
    !!choice &&
    !discoveryError &&
    !!here?.execute &&
    (!choice?.native.git || !!checkout?.value) &&
    (permission === "ask" ||
      (permission === "plan" &&
        choice?.native.composer?.plan &&
        !files.length));
  const controller = useRef<AbortController | null>(null);
  useEffect(() => () => controller.current?.abort(), []);
  async function send(next: boolean) {
    if (!choice || busy || !draft.trim() || !canStart) return;
    const valid = look.watch(choice.native.provider);
    function withdrawn(room?: Snapshot) {
      if (valid()) return false;
      if (room) {
        hold(room);
        void refresh();
      }
      wait(false);
      fail(msg(t, "pane.launchWithdrawn"));
      return true;
    }
    const ctl = (controller.current = new AbortController());
    wait(true);
    fail("");
    let step: "workspace" | "checkout" | "create" = "workspace";
    try {
      const title = Array.from(draft.trim().split(/\r?\n/)[0] ?? "")
        .slice(0, 96)
        .join("");
      const access = (await workspaces(user, project.id, ctl.signal)).find(
        (w) => w.id === project.workspaceId,
      );
      if (
        !access ||
        access.expectedOid !== here?.expectedOid ||
        access.branch !== here?.branch
      ) {
        recheck((n) => n + 1);
        wait(false);
        fail(msg(t, access ? "pane.branchChanged" : "pane.workspaceGone"));
        return;
      }
      if (!access.execute) {
        recheck((n) => n + 1);
        throw new Failure(403);
      }
      if (choice.native.git) {
        step = "checkout";
        const now = await treeStatus(gitTarget, ctl.signal);
        if (
          now.branch !== checkout?.value?.branch ||
          now.head !== checkout.value.head
        ) {
          recheck((n) => n + 1);
          wait(false);
          fail(msg(t, "pane.branchChanged"));
          return;
        }
      }
      if (ctl.signal.aborted || withdrawn()) return;
      step = "create";
      const room = await openNative(
        user,
        project,
        choice.native,
        choice.profile,
        ctl.signal,
        title,
        opened,
      );
      if (ctl.signal.aborted || withdrawn(room)) return;
      const inputs: Pick[] = [];
      try {
        for (const f of files) {
          if (ctl.signal.aborted || withdrawn(room)) return;
          if (!("pendingPath" in f)) inputs.push(f);
          else {
            const ref = (
              await contextFiles(user, room.sid, [f.pendingPath], ctl.signal)
            )[0]!;
            if (ref.sha256 !== f.sha256 || ref.size !== f.size)
              throw new Failure(409);
            inputs.push(ref);
          }
        }
        limits(inputs);
      } catch {
        if (!ctl.signal.aborted) {
          hold(room);
          wait(false);
          void refresh();
          fail(msg(t, "pane.sessionCreatedRemoveOrReselectStaleFiles"));
          toast(msg(t, "pane.sessionCreatedRecheckTheSelectedFilesBefore"));
        }
        return;
      }
      if (ctl.signal.aborted || withdrawn(room)) return;
      let restore = false;
      if (autoChosen && permission === "ask") {
        try {
          await authorizeNew(user, room, ctl.signal);
        } catch {
          restore = true;
        }
      }
      if (ctl.signal.aborted || withdrawn(room)) return;
      // Keep the launch draft until the created session takes ownership.
      look.remember({
        agent: choice.native.provider,
        id: choice.profile.model,
        effort: choice.profile.effort,
      });
      starts.delete(project.workspaceId);
      created(
        room,
        draft,
        next,
        inputs,
        permission,
        restore,
        secondary,
        input.current?.closest(".compose")?.getBoundingClientRect().top,
      );
      if (restore) toast(msg(t, "pane.autoFailed"));
    } catch (e) {
      if (!ctl.signal.aborted) {
        void refresh();
        fail(
          step === "checkout"
            ? msg(t, "pane.checkoutUnknown")
            : e instanceof Failure && e.status === 403
              ? msg(t, "pane.checkProjectExecutionAccess")
              : step === "workspace"
                ? msg(t, "pane.workspaceFailed")
                : msg(
                    t,
                    opened
                      ? "pane.launchUnavailable"
                      : "pane.couldNotConfirmSessionCreationCheckThe",
                  ),
        );
        wait(false);
      }
    }
  }
  return (
    <div className="pane stack">
      <Header
        project={project}
        title={msg(t, "pane.newSession")}
        secondary={secondary}
      />
      {busy && (
        <div className="creationStatus" role="status">
          <i className="spin" />
          {msg(t, "pane.creatingPrivateSession")}
        </div>
      )}
      <div className="stack grow blank" inert={busy} aria-busy={busy}>
        <div className="log scroll grow" tabIndex={0}>
          <Welcome project={project} root={choice?.native.root ?? here?.root} />
        </div>
        <div className="targetInfo row small">
          <span className="cut">
            {[
              choice?.native.host ?? serverName,
              choice?.native.root ?? here?.root ?? project.name,
              checkout?.value?.branch ?? here?.branch,
              checkout?.value?.head?.slice(0, 10),
              checkout?.value && changes(checkout.value, t),
            ]
              .filter(Boolean)
              .join(" · ")}
          </span>
          {spaces?.value?.length && (spaces.value.length > 1 || !here) ? (
            <select
              aria-label={msg(t, "inspector.worktree")}
              value={here?.id ?? ""}
              onChange={(e) => {
                const w = spaces.value!.find((w) => w.id === e.target.value);
                if (w)
                  start(
                    { ...project, workspaceId: w.id, managed: !!w.branch },
                    secondary,
                  );
              }}
            >
              {!here && (
                <option value="" disabled>
                  {msg(t, "inspector.worktree")}
                </option>
              )}
              {spaces.value.map((w) => (
                <option key={w.id} disabled={!w.execute} value={w.id}>
                  {[
                    w.branch ?? msg(t, "inspector.projectDirectory"),
                    directory(w),
                    workspaceStatus(w, t),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </option>
              ))}
            </select>
          ) : null}
          {here?.execute && (!provider || removed) && (
            <button className="accent" onClick={() => configure("agents")}>
              {retained
                ? msg(t, "agents.required", { agent: agentNames[retained] })
                : msg(t, "agents.first")}
            </button>
          )}
          {provider && checking && (
            <span role="status">
              <i className="spin" />
              {msg(t, "agents.checkTarget", { agent: agentNames[provider] })}
            </span>
          )}
          {here &&
            !here.execute &&
            msg(t, "pane.readOnlyExecutionPermissionRequired")}
          {spaces && !here && (
            <span role="alert">
              {msg(
                t,
                spaces.error !== undefined
                  ? "pane.workspaceFailed"
                  : "pane.workspaceGone",
              )}
            </span>
          )}
          {discoveryError && (
            <button className="accent" onClick={() => configure("agents")}>
              {msg(t, "agents.setup")}
            </button>
          )}
          {checkout?.error !== undefined && (
            <span role="alert">{msg(t, "pane.checkoutUnknown")}</span>
          )}
          {(error ||
            discoveryError ||
            checkout?.error !== undefined ||
            (spaces && !here)) && (
            <button
              onClick={() => {
                fail("");
                recheck((n) => n + 1);
              }}
            >
              {msg(t, "pane.retry")}
            </button>
          )}
        </div>
        {here && (here.busy || here.overlap) && (
          <div className="paper workspaceNotice">
            <div className="banner small" role="status">
              {workspaceStatus(here, t)} · {msg(t, "pane.workspaceWarning")}
            </div>
          </div>
        )}
        <Composer
          secondary={secondary}
          files={files}
          attach={attach}
          project={project}
          transport={choice?.native.composer}
          launchAuto={autoChosen}
          setLaunchAuto={(value) => authorize(value ? choice : undefined)}
          selectedProfile={choice?.profile}
          provider={provider}
          model={choice?.profile.model ?? ""}
          effort={choice?.profile.effort ?? ""}
          select={(c) => {
            if (opened) return toast(msg(t, "pane.useTheCreatedSessionSModel"));
            choose(c);
            rediscover((n) => n + 1);
            fail("");
          }}
          input={input}
          draft={draft}
          edit={edit}
          send={send}
          permission={permission}
          changePermission={(mode) => {
            authorize(undefined);
            changePermission(mode);
          }}
          checking={checking}
          disabled={busy || !choice || !canStart}
          blank
        >
          {(error || discoveryError) && (
            <div className="banner red" role="alert">
              {error || discoveryError}
            </div>
          )}
        </Composer>
        <Prompts
          fill={(s) => {
            edit(s);
            input.current?.focus();
          }}
        />
      </div>
    </div>
  );
}
function Reader({ initial, secondary }: { initial: Room; secondary: boolean }) {
  const d = useStudio(),
    { user, t, drafts } = d;
  const { room } = initial;
  const [preparing, prepare] = useState(false);
  const preparingRef = useRef<AbortController | null>(null);
  useEffect(() => () => preparingRef.current?.abort(), []);
  const [to, transfer] = useState<ModelChoice>(),
    [confirm, ask] = useState<{
      audience: Audience;
      next: boolean;
      draft: string;
      files: Pick[];
    }>();
  const look = useLook();
  const replace = useCallback(
    (next: Snapshot) => (secondary ? d.pair : d.display)({ room: next }),
    [secondary, d.pair, d.display],
  );
  const conversation = useConversation(
    user,
    room,
    drafts,
    replace,
    (e) => d.denied(e, room.sid, secondary),
    initial.permission,
    initial.prepared,
  );
  // A prepared view is for this mount only. A remount must reauthorize it.
  useLayoutEffect(() => {
    if (initial.prepared)
      d.display((old) => (old === initial ? { room } : old));
  }, [initial, room, d.display]);
  const { state, edit, composer, notice, saved, draft, connected, submitted } =
    conversation;
  const { log, unread, latest } = useReading(state, saved, composer);
  const report = useCapabilities(
    user,
    state,
    connected,
    notice?.refused && notice.code === "NOT_FOUND" ? notice.command : undefined,
    initial.access?.report,
  );
  const c = {
    ...conversation,
    metrics: withContext(
      conversation.metrics,
      connected && !state.active && !state.shared && !state.archived
        ? report.report?.grokContext
        : undefined,
    ),
  };
  const grants = useGrants(
    user,
    state,
    c.ready,
    state.native &&
      !state.archived &&
      !state.shared &&
      !report.denied &&
      !report.missing
      ? report.loading || !connected
        ? "waiting"
        : report.report?.composer?.sessionApprovals ||
          report.report?.composer?.optionalReads
      : false,
    initial.access,
  );
  const entry = d.entries.find((e) => e.session.id === room.sid),
    project: Target | undefined =
      entry?.project && entry.session.workspaceId !== entry.project.workspaceId
        ? {
            ...entry.project,
            workspaceId: entry.session.workspaceId,
            managed: true,
          }
        : entry?.project;
  const checkout = useLoad(
    async (signal) =>
      project && !state.shared && !state.archived
        ? treeStatus(
            { user, project: project.id, workspace: project.workspaceId },
            signal,
          )
        : null,
    JSON.stringify([
      project?.id,
      project?.workspaceId,
      state.bindingId,
      state.shared,
      state.archived,
      state.controls.approval,
      state.active?.turnId,
      c.receiving,
    ]),
  );
  useEffect(() => {
    if (!project || state.shared || state.archived || !checkout) return;
    const workspace = project.workspaceId;
    const branch = checkout?.value?.branch;
    d.named((old) => {
      if (old.get(workspace) === (branch ?? undefined)) return old;
      const next = new Map(old);
      if (branch) next.set(workspace, branch);
      else next.delete(workspace);
      return next;
    });
  }, [project?.workspaceId, checkout, state.shared, state.archived, d.named]);
  // Search labels may come from another session. Only this request's read
  // can identify the checkout on a decision card.
  const approvalCheckout =
    [checkout?.value?.branch, checkout?.value?.head?.slice(0, 10)]
      .filter(Boolean)
      .join(" · ") || msg(t, "pane.checkoutUnknown");
  const inputs = saved.data.composition.inputs;
  const files = inputs?.items ?? [];
  function attach(items: Selection[]) {
    const current = saved.data.composition.inputs;
    c.compose({
      inputs:
        items.length || current?.effort
          ? {
              ...emptyInputs,
              ...current,
              items: items.filter((i): i is Pick => !("pendingPath" in i)),
            }
          : undefined,
    });
  }
  const target = state.native,
    provider = target?.provider;
  const { listed } = useAgents();
  const missingAgent = !!provider && !listed.includes(provider);
  const name = provider ? agentNames[provider] : state.profile;
  const chosen = inputs?.effort ? inputs : saved.data.modelChoice;
  const model = chosen?.modelForTurn ?? target?.model ?? "",
    effort = chosen?.effort ?? target?.effort ?? "";
  const title = entry?.title ?? name;
  // Preserve the measured origin across the new-session handoff. A pending
  // first send must not briefly re-center the welcome page without its notices.
  const launching = !!initial.send && !initial.restore;
  const blank =
    !launching &&
    !state.active &&
    !state.through &&
    !state.messages.length &&
    !submitted;
  const launchTop = useRef(launching ? initial.launchTop : undefined);
  useLayoutEffect(() => {
    const compose = composer.current?.closest<HTMLElement>(".compose");
    if (!compose) return;
    if (blank) {
      const measure = () => {
        launchTop.current = compose.getBoundingClientRect().top;
      };
      measure();
      const observer = new ResizeObserver(measure);
      observer.observe(compose);
      window.addEventListener("resize", measure);
      return () => {
        observer.disconnect();
        window.removeEventListener("resize", measure);
      };
    }
    const top = launchTop.current;
    launchTop.current = undefined;
    if (
      top === undefined ||
      matchMedia("(prefers-reduced-motion: reduce)").matches
    )
      return;
    const dy = top - compose.getBoundingClientRect().top;
    if (Math.abs(dy) > 24)
      compose.animate(
        [
          { transform: "translateY(" + dy + "px)" },
          { transform: "translateY(0)" },
        ],
        { duration: 190, easing: "cubic-bezier(.22,1,.36,1)" },
      );
  }, [blank, composer]);
  const [fork, reviewFork] = useState<{
    action: string;
    generation: string;
    position?: number;
  }>();
  const points = report.report?.tree?.nodes.filter((n) =>
    forkBeforeUser(report) ? n.canFork : n.kind === "assistant",
  );
  const start = useRef(initial.send);
  useLayoutEffect(() => {
    if (!missingAgent) return;
    preparingRef.current?.abort();
    ask(undefined);
  }, [missingAgent]);
  useEffect(() => {
    if (!secondary && state.through !== room.through && !state.active)
      void d.refresh();
  }, [state.through, state.active?.turnId]);
  useLayoutEffect(() => {
    if (
      start.current &&
      draftScope(room) === saved.scope &&
      !submitted &&
      !draft
    ) {
      edit(start.current);
      if (initial.files?.length) attach(initial.files);
    }
    if (initial.restore) {
      start.current = undefined;
      (secondary ? d.pair : d.display)({ room });
      if (secondary) composer.current?.focus();
    }
  }, []);
  // A newly created session and a returning tab use the same current binding.
  const needsStart = !!state.native && !state.active && !c.readOnly;
  const checkingStart = needsStart && (!connected || report.loading);
  const [slow, setSlow] = useState(false);
  const waiting = !connected || checkingStart;
  useEffect(() => {
    if (!waiting) {
      setSlow(false);
      return;
    }
    const timer = window.setTimeout(() => setSlow(true), 450);
    return () => window.clearTimeout(timer);
  }, [waiting]);
  const unavailable = needsStart && !report.has("turn.start");
  const blocked =
    missingAgent ||
    checkingStart ||
    unavailable ||
    report.missing ||
    report.denied ||
    (!!report.report && report.report.status !== "ready");
  useEffect(() => {
    if (!start.current || (!c.ready && !missingAgent)) return;
    const unchanged =
      draft === start.current &&
      c.permission === (initial.permission ?? "ask") &&
      !chosen &&
      files.length === (initial.files?.length ?? 0) &&
      files.every((f, i) => f === initial.files?.[i]);
    if (unchanged && checkingStart && !missingAgent) return;
    start.current = undefined;
    (secondary ? d.pair : d.display)({ room });
    // A failed check consumes the automatic intent. Retry only on a new send.
    if (unchanged && !blocked && !state.active && !state.through && !submitted)
      void send(!!initial.next);
  }, [
    draft,
    files,
    c.permission,
    chosen,
    c.ready,
    state.revision,
    checkingStart,
    missingAgent,
    blocked,
  ]);
  const pendingDelivery = saved.data.composition.delivery;
  const liveDelivery =
    pendingDelivery &&
    pendingDelivery.type !== "queue.add" &&
    available(state, pendingDelivery);
  const canQueue =
    !!state.active &&
    (state.controls.platformQueue ||
      (!state.native &&
        !c.readOnly &&
        state.active.state !== "unknown" &&
        state.controls.queue.length < 64));
  const legacy =
    provider === "rpi" &&
    state.profileRevision === 1 &&
    report.report?.status === "unsupported";
  function select(choice: ModelChoice) {
    if (missingAgent || !listed.includes(choice.native.provider)) return;
    if (c.permission !== "ask" && choice.native.provider !== provider)
      return toast(msg(t, "pane.switchToAskWhenNeededBeforeHanding"));
    if (choice.native.provider !== provider) {
      if (state.handoff || !c.ready || state.active) {
        toast(msg(t, "pane.finishTheCurrentOperationBeforeSwitchingAgents"));
        return;
      }
      transfer(choice);
      return;
    }
    const modelForTurn =
      choice.profile.model === target?.model ? undefined : choice.profile.model;
    if (
      !availableModel(
        report.report,
        target?.model ?? "",
        choice.profile.model,
        choice.profile.effort,
      )
    ) {
      toast(msg(t, "pane.modelNotAvailableForThisSessionStart"));
      return;
    }
    saved.save({
      modelChoice:
        !modelForTurn && choice.profile.effort === target?.effort
          ? undefined
          : { effort: choice.profile.effort, modelForTurn },
    });
    edit(draft);
  }
  async function send(next: boolean, approved?: Audience) {
    if (
      !c.ready ||
      !draft.trim() ||
      (submitted && !(liveDelivery && c.canAppend)) ||
      blocked ||
      preparingRef.current
    )
      return;
    if (c.permission === "view") return;
    if (c.permission === "plan") {
      if (
        !offered(provider, report).has("mode") ||
        state.active ||
        pendingDelivery ||
        files.length ||
        chosen ||
        draft.trimStart().startsWith("/")
      ) {
        toast(msg(t, "pane.chooseASupportedAgentAndSendPlain"));
        return;
      }
      const sent = await c.submit({
        type: "turn.start",
        payload: { ...content(draft), overrides: { permissionMode: "plan" } },
      });
      if (sent && next && !secondary) d.start(project);
      return;
    }
    if (
      pendingDelivery &&
      resolveSlash(draft, []).kind === "literal" &&
      !report.report?.literal
    ) {
      toast(msg(t, "pane.literalSlashInputIsUnavailableHereNothing"));
      return;
    }
    if (pendingDelivery) {
      if (!available(state, pendingDelivery)) return;
      if (pendingDelivery.type !== "queue.add") {
        if (inputs || chosen) {
          toast(msg(t, "pane.removeTurnOverridesAndAttachmentsFirst"));
          return;
        }
        await c.submit({
          type: pendingDelivery.type,
          payload: { turnId: pendingDelivery.turnId, ...content(draft) },
        });
        return;
      }
    }
    const branchAction = /^\/(fork|clone|clear)$/.exec(draft.trim())?.[1];
    if (
      branchAction &&
      report.report &&
      offered(provider, report).has(branchAction) &&
      project &&
      !state.active &&
      !files.length
    ) {
      reviewFork({
        action: branchAction,
        generation: report.report.generation,
        ...(branchAction === "fork" && points?.length
          ? { position: points[0]!.position }
          : {}),
      });
      return;
    }
    // The server unescapes a literal leading slash at the native boundary.
    // Keep the original envelope through validation, upload and dispatch.
    const command = resolveSlash(draft, []);
    if (command.kind === "literal" && !report.report?.literal) {
      toast(msg(t, "pane.literalSlashInputIsUnavailableHereNothing"));
      return;
    }
    if (command.kind !== "literal" && command.kind !== "text") {
      const action =
        !state.active && !files.length && nativeAction(provider, draft, report);
      if (action) await c.submit(action);
      else toast(msg(t, "pane.commandUnavailableCheckStatusOrEditThe"));
      return;
    }
    if (
      report.report?.composer?.bang === false &&
      draft.trimStart().startsWith("!")
    ) {
      toast(msg(t, "pane.shellSyntaxIsUnavailableHere"));
      return;
    }
    if (state.active) {
      if (files.length || chosen) {
        toast(msg(t, "pane.removeTurnOverridesAndFilesBeforeQueuing"));
        return;
      }
      const delivery = {
        type: "queue.add",
        turnId: state.active.turnId,
      } as const;
      if (!canQueue || (state.native && !available(state, delivery))) return;
      if (state.native) c.compose({ delivery });
      await c.submit({
        type: "queue.add",
        payload: { bindingId: state.bindingId, ...content(draft) },
      });
      return;
    }
    if (
      !fitsTurn(state, draft, {
        ...emptyInputs,
        ...chosen,
        items: files,
      })
    ) {
      toast(msg(t, "pane.messageTooLargeShortenItAndTry"));
      return;
    }
    if (
      chosen?.effort &&
      (!target ||
        !availableModel(
          report.report,
          target.model,
          chosen.modelForTurn ?? target.model,
          chosen.effort,
        ))
    ) {
      toast(msg(t, "pane.modelNotAvailableForThisSessionStart"));
      return;
    }
    if (files.length || chosen?.effort) {
      const controller = (preparingRef.current = new AbortController());
      prepare(true);
      try {
        const audience = files.length
          ? (approved ?? (await viewers(user, state.sid)))
          : undefined;
        if (controller.signal.aborted) return;
        if (audience?.members.length && !approved) {
          ask({ audience, next, draft, files });
          return;
        }
        const action = await prepareTurn(
          user,
          project,
          state,
          draft,
          { ...emptyInputs, ...chosen, items: files },
          audience,
          controller.signal,
          (items) => attach(items),
        );
        if (
          !controller.signal.aborted &&
          saved.data.composition.draft === draft &&
          (await c.submit(action, undefined, {
            ...emptyInputs,
            ...chosen,
            items: saved.data.composition.inputs?.items ?? files,
          })) &&
          next &&
          !secondary
        )
          d.start(project);
      } catch (e) {
        if (controller.signal.aborted) return;
        toast(
          e instanceof Failure && e.status === 409
            ? msg(t, "pane.fileOrAccessChangedSelectTheFile")
            : msg(t, "pane.checkTheAttachmentModelAndUploadReceipt"),
        );
      } finally {
        prepare(false);
        preparingRef.current = null;
      }
      return;
    }
    const sent = await c.submit({
      type: "turn.start",
      payload: content(draft),
    });
    if (sent && next && !secondary) d.start(project);
  }
  const [creating, setCreating] = useState(false);
  const parallel = useRef<AbortController | null>(null);
  useEffect(() => () => parallel.current?.abort(), []);
  async function branchSession() {
    if (
      !project ||
      !target ||
      !fork ||
      !c.ready ||
      state.active ||
      submitted ||
      parallel.current ||
      state.controls.blocksStart ||
      missingAgent ||
      !offered(provider, report).has(fork.action)
    )
      return;
    const valid = look.watch(target.provider);
    const ctl = (parallel.current = new AbortController());
    setCreating(true);
    try {
      const current = await report.recheck(ctl.signal);
      if (!valid()) return;
      if (current.generation !== fork.generation) throw new Failure(409);
      const sid = await create(
        user,
        project.workspaceId,
        {
          id: state.profile,
          model: target.model,
          revision: state.profileRevision,
        },
        {
          effort: target.effort,
          title: "/" + fork.action + " · " + state.sid.slice(0, 8),
          forkFrom: {
            sessionId: state.sid,
            revision: state.revision,
            bindingId: state.bindingId,
            ...(fork.position ? { position: fork.position } : {}),
            ...(fork.action === "clear" ? { clear: true } : {}),
          },
        },
        ctl.signal,
        project.managed ? project.id : undefined,
      );
      if (ctl.signal.aborted) return;
      if (saved.data.composition.draft === draft) edit("");
      void d.refresh();
      await d.jump(sid, secondary);
    } catch {
      if (!ctl.signal.aborted) {
        void d.refresh();
        toast(msg(t, "pane.sessionCreationNotConfirmedCheckTheSession"));
      }
    } finally {
      parallel.current = null;
      reviewFork(undefined);
      setCreating(false);
    }
  }
  async function alongside(reply: string) {
    if (missingAgent || !target || !project || !c.ready || parallel.current)
      return;
    const ctl = (parallel.current = new AbortController());
    setCreating(true);
    try {
      const sid = await create(
        user,
        project.workspaceId,
        {
          id: state.profile,
          revision: state.profileRevision,
          model: target.model,
        },
        { title: msg(t, "pane.sideQuestion"), effort: target.effort },
        ctl.signal,
        project.managed ? project.id : undefined,
      );
      const next = await snapshot(user, sid);
      if (ctl.signal.aborted) return;
      if (
        next.shared ||
        next.archived ||
        next.profile !== state.profile ||
        next.profileRevision !== state.profileRevision ||
        next.native?.provider !== target.provider ||
        next.native.model !== target.model ||
        next.native.host !== target.host ||
        next.native.root !== target.root
      )
        throw new Failure(409);
      const quote =
        reply
          .split("\n")
          .map((s) => "> " + s)
          .join("\n") + "\n";
      const channel = { room: next, send: quote, restore: true };
      if (d.phone) {
        d.home();
        d.store(sid);
        d.display(channel);
      } else {
        d.inspect(undefined);
        d.pair(channel);
      }
      void d.refresh();
    } catch {
      if (!ctl.signal.aborted) {
        void d.refresh();
        toast(msg(t, "pane.couldNotVerifyTheNewSessionCheck"));
      }
    } finally {
      parallel.current = null;
      setCreating(false);
    }
  }
  const [details, detail] = useState(false);
  function context() {
    if (d.peer) detail(true);
    else d.showPanel("context");
  }
  const signal =
    !state.active || state.active.turnId === c.display?.thinking?.turnId
      ? c.display?.thinking
      : undefined;
  const phases = signal ? c.display?.phases : undefined;
  const rows = useMemo(
    () => transcript(state.messages, state.activity, phases),
    [state.messages, state.activity, phases],
  );
  const sending =
    submitted &&
    !submitted.compact &&
    !submitted.delivery &&
    !state.messages.some(
      (m) => m.role === "user" && m.turnId === submitted.turnId,
    ) &&
    (!state.active || submitted.turnId === state.active.turnId);

  // Editing a long draft must not rebuild every historical message on each keystroke.
  const hasDraft = !!draft;
  const timeline = useMemo(() => {
    const turnModels = new Map<string, string>();
    const timing = new Map<string, { start: number; end?: number }>();
    for (const e of state.native ? state.activity : state.events) {
      if (!e.turnId) continue;
      if (e.turnModel) turnModels.set(e.turnId, e.turnModel);
      const time = Date.parse(e.timestamp);
      if (!Number.isFinite(time)) continue;
      if (!timing.has(e.turnId)) timing.set(e.turnId, { start: time });
      if (
        e.type === "turn.completed" &&
        !("permissionDenied" in e && e.permissionDenied)
      )
        timing.get(e.turnId)!.end = time;
    }
    function duration(id?: string) {
      const m = id ? timing.get(id) : undefined;
      if (!m?.end) return null;
      const seconds = Math.max(0, Math.round((m.end - m.start) / 1000));
      return (
        <small>{msg(t, "pane.tookSecondsSeconds", { seconds: seconds })}</small>
      );
    }
    const replies = new Map<
      string,
      {
        first: (typeof state.messages)[number];
        last: number;
        text: Map<string, string>;
      }
    >();
    rows.forEach((row, i) => {
      if (!("message" in row) || row.message.role === "user") return;
      const m = row.message;
      const reply = replies.get(m.turnId) ?? {
        first: m,
        last: i,
        text: new Map<string, string>(),
      };
      reply.last = i;
      // Presentation boundaries never add whitespace to the original item.
      reply.text.set(m.itemId, (reply.text.get(m.itemId) ?? "") + m.text);
      replies.set(m.turnId, reply);
    });
    const content = rows.map((row, i) => {
      const k = row.seq + "-" + i;
      if ("message" in row) {
        const m = row.message;
        const binding = m.source?.split(" · ")[3];
        const reply = replies.get(m.turnId);
        const whole =
          reply?.last === i ? [...reply.text.values()].join("\n\n") : "";
        const receipt = saved.receipts.get(m.turnId);
        return m.role === "user" ? (
          <div key={k} data-item={m.itemId} data-seq={row.seq} className="user">
            <div className="userBubble">
              <span className="requestText">{printable(m.text)}</span>
              {m.source && (
                <details className="small">
                  <summary>{msg(t, "pane.messageSource")}</summary>
                  <bdi>{printable(m.source)}</bdi>
                </details>
              )}
              {receipt && (
                <details>
                  <summary>
                    {msg(t, "pane.attachmentReceipt")} · {receipt.files.length}
                  </summary>
                  {receipt.files.map((f, i) => (
                    <div key={i}>
                      {f.project
                        ? msg(t, "pane.project")
                        : msg(t, "pane.device")}{" "}
                      · {printable(f.name)}
                      <p>SHA-256 · {f.digest}</p>
                      {f.version && (
                        <p>
                          {msg(t, "pane.version")} · {f.version}
                        </p>
                      )}
                    </div>
                  ))}
                  {state.messages.some(
                    (reply) =>
                      reply.turnId === m.turnId && reply.role !== "user",
                  )
                    ? msg(t, "pane.agentRepliedToThisTurn")
                    : msg(t, "pane.recordedByServerAgentReceiptUnconfirmed")}
                </details>
              )}
            </div>
            <Avatar name={user.username} small />
          </div>
        ) : (
          <div key={k} data-item={m.itemId} data-seq={row.seq}>
            <Answer value={m.text} />
            {whole && !state.shared && (
              <ReplyChanges
                locate={(turn, path) => {
                  if (path) saved.review.patch = { turn, path };
                  else delete saved.review.patch;
                  d.reviewReply(state.sid, turn);
                }}
                activity={state.activity}
                latest={m.turnId}
                t={t}
              />
            )}
            {whole && state.active?.turnId !== m.turnId && (
              <div className="row responseActions">
                <Tool
                  icon="copy"
                  label={msg(t, "pane.copyReply")}
                  onClick={() => copyText(whole, t)}
                />
                {!c.readOnly && (
                  <>
                    <Tool
                      icon="quote"
                      label={msg(t, "pane.quoteInMessage")}
                      onClick={() => {
                        edit(
                          saved.data.composition.draft +
                            whole
                              .split("\n")
                              .map((s) => "> " + s)
                              .join("\n") +
                            "\n",
                        );
                        composer.current?.focus();
                      }}
                    />
                    <Tool
                      icon="retry"
                      label={msg(t, "pane.reviewOriginalRequestInDraft")}
                      disabled={
                        hasDraft || !!files.length || !!submitted || preparing
                      }
                      onClick={() => {
                        const prior = state.messages.find(
                          (x) => x.role === "user" && x.turnId === m.turnId,
                        );
                        if (
                          !prior ||
                          (prior.source?.split(" · ")[3] &&
                            prior.source.split(" · ")[3] !== state.bindingId) ||
                          (binding && binding !== state.bindingId)
                        )
                          return toast(
                            msg(t, "pane.originalRequestUnavailable"),
                          );
                        const record = saved.data.records?.find(
                          (r) => r.turnId === m.turnId,
                        );
                        const annotations =
                          /^(?:\n\[Context: \d+\])?(?:\n\[Model: [^\n]+\])?(?:\n\[Reasoning: [^\n]+\])?$/;
                        const verified =
                          record &&
                          prior.text.length >= record.length &&
                          annotations.test(prior.text.slice(record.length));
                        if (
                          !verified &&
                          /\n\[(?:Context|Model|Reasoning): [^\n]+\]$/.test(
                            prior.text,
                          )
                        )
                          return toast(msg(t, "pane.missingOriginal"));
                        // Restore a single turn, including its lack of overrides.
                        // Never inherit a later model or live delivery selection.
                        if (!verified || !record.inputs.effort)
                          saved.save({ modelChoice: undefined });
                        c.compose({
                          draft: verified
                            ? prior.text.slice(0, record.length)
                            : prior.text,
                          inputs: verified
                            ? reviewInputs(record.inputs)
                            : undefined,
                          delivery: undefined,
                        });
                        composer.current?.focus();
                        toast(
                          msg(
                            t,
                            "pane.checkTheTargetAttachmentsAndTurnSettings",
                          ),
                        );
                      }}
                    />
                    <Tool
                      icon="split"
                      label={msg(t, "pane.continueAlongside")}
                      disabled={
                        missingAgent ||
                        !c.ready ||
                        !target ||
                        !project ||
                        creating
                      }
                      onClick={() => void alongside(whole)}
                    />
                  </>
                )}
                {duration(m.turnId)}
              </div>
            )}
          </div>
        );
      }
      if ("tool" in row)
        return look.value.trace === false ? null : (
          <ToolResult
            key={k}
            run={row.tool}
            active={state.active}
            expanded={saved.data.expanded?.includes(row.seq) ?? false}
            change={(open) => {
              const rest = (saved.data.expanded ?? []).filter(
                (n) => n !== row.seq,
              );
              saved.save({
                expanded: open ? [...rest.slice(-63), row.seq] : rest,
              });
            }}
          />
        );
      const event = "event" in row ? row.event : row.agent;
      if (event.usage?.length)
        return (
          <details className="small mute turnUsage" key={k} data-seq={row.seq}>
            <summary>{msg(t, "pane.turnUsage")}</summary>
            <Usage items={event.usage} t={t} />
          </details>
        );
      if (
        event.type === "turn.completed" &&
        !event.permissionDenied &&
        event.turnId &&
        timing.get(event.turnId)?.end &&
        state.messages.some(
          (m) => m.turnId === event.turnId && m.role !== "user",
        )
      )
        return null;
      const historical = event.source?.split(" · ")[2];
      const agent = providers.find((key) => key === historical);
      const label =
        "agent" in row
          ? [
              event.type === "agent.spawned"
                ? msg(t, "pane.subagentStarted")
                : event.detail.endsWith(" failed")
                  ? msg(t, "pane.subagentFailed")
                  : msg(t, "pane.subagentFinished"),
              event.agentId,
            ]
              .filter(Boolean)
              .join(" · ")
          : result(
              event,
              t,
              agent ? agentNames[agent] : msg(t, "pane.assistant"),
            );
      return label ? (
        <div
          className={
            event.type === "approval.resolved"
              ? "small mute turnDecision"
              : "small mute banner"
          }
          key={k}
          data-seq={row.seq}
        >
          {label}
        </div>
      ) : null;
    });
    // Keep one stable shell when the stream alternates between tools,
    // reasoning and answer fragments. Preserve chronological user messages.
    const rendered: ReactNode[] = [];
    const seen = new Set<string>();
    let turn: string | undefined;
    let parts: ReactNode[] = [];
    let trace: ReactNode[] | undefined;
    // A filtered replacement drops both text and private offsets. Place
    // status after the latest tool in this turn, without reusing old text.
    const lastTool =
      signal && !signal.text && !phases
        ? rows.findLast(
            (row) => "tool" in row && row.tool.start.turnId === signal.turnId,
          )
        : undefined;
    const blocks =
      phases ??
      (signal ? [{ afterSeq: lastTool?.seq ?? -1, thought: signal }] : []);
    let nextBlock = 0;
    function insertThinking(before: number) {
      while (
        turn === signal?.turnId &&
        nextBlock < blocks.length &&
        blocks[nextBlock]!.afterSeq < before
      ) {
        const { thought, afterSeq } = blocks[nextBlock]!;
        // Compare against this block, not the first answer in the turn.
        const reply = replies.get(thought.turnId);
        const answering = !!reply && rows[reply.last]!.seq > afterSeq;
        trace = undefined;
        const timing = saved.data.elapsed;
        parts.push(
          <Thinking
            key={"thinking-" + nextBlock}
            data={thought}
            answering={answering}
            elapsed={
              timing?.turnId === thought.turnId
                ? timing.durations
                  ? (timing.durations[nextBlock] ?? undefined)
                  : nextBlock === 0
                    ? timing.seconds
                    : undefined
                : undefined
            }
          />,
        );
        nextBlock++;
      }
    }
    function begin(id: string, source?: string, at?: string) {
      if (turn === id) return;
      turn = id;
      trace = undefined;
      parts = [];
      const first = !seen.has(id);
      seen.add(id);
      const active = state.active?.turnId === id ? state.active : undefined;
      const message = replies.get(id)?.first;
      const identity = message?.source ?? active?.source ?? source;
      const [, profile, origin, binding] = identity?.split(" · ") ?? [];
      const same = binding === state.bindingId || (!!active && !binding);
      const author =
        providers.find((p) => p === origin) ??
        (same ? target?.provider : undefined);
      const time = timing.get(id)?.start ?? (at ? Date.parse(at) : NaN);
      const replying =
        state.active?.turnId === id &&
        !!replies.get(id) &&
        [...replies.get(id)!.text.values()].some(Boolean);
      rendered.push(
        <article
          key={first ? "turn-" + id : "continued-" + rendered.length}
          className={"answer" + (replying ? " pendingActions" : "")}
          data-turn={id}
        >
          {first && (
            <>
              <div className="row agent">
                {author && <Glyph provider={author} />}
                <b>
                  {author
                    ? agentNames[author]
                    : (origin ?? profile ?? msg(t, "pane.assistant"))}
                </b>
                <small>
                  {message?.turnModel ??
                    active?.turnModel ??
                    turnModels.get(id) ??
                    (same ? target?.model : profile)}
                  {Number.isFinite(time) && (
                    <>
                      {" "}
                      &nbsp;·&nbsp;{" "}
                      {new Date(time).toLocaleTimeString(region(t), {
                        hour: "2-digit",
                        minute: "2-digit",
                      })}
                    </>
                  )}
                </small>
                {active &&
                  active.state !== "unknown" &&
                  signal?.turnId !== id &&
                  !message && <i className="spin" />}
              </div>
              {identity && (
                <details className="small mute messageSource">
                  <summary>{msg(t, "pane.messageSource")}</summary>
                  {printable(identity)}
                </details>
              )}
            </>
          )}
          {parts}
        </article>,
      );
    }
    // A queue notice or a live user message can interrupt an answer
    // before the next assistant delta. Flush the earlier blocks first.
    function placeAnchored(before: number) {
      const marker = blocks[nextBlock];
      if (
        signal &&
        marker &&
        marker.afterSeq >= 0 &&
        marker.afterSeq < before
      ) {
        begin(signal.turnId);
        insertThinking(before);
      }
    }
    rows.forEach((row, i) => {
      const node = content[i];
      if (!node) return;
      const item =
        "message" in row
          ? row.message
          : "tool" in row
            ? row.tool.start
            : "event" in row
              ? row.event
              : row.agent;
      placeAnchored(row.seq);
      if ("event" in row && row.event.type === "queue.dispatched") {
        // Queue dispatch precedes turn.started and the user's message.
        // It is a delivery notice, never the first fragment of an answer.
        rendered.push(node);
        turn = undefined;
        return;
      }
      if (!item.turnId && turn && turn === signal?.turnId) {
        trace = undefined;
        parts.push(node);
        return;
      }
      if (!item.turnId || ("message" in row && row.message.role === "user")) {
        turn = undefined;
        rendered.push(node);
        return;
      }
      begin(item.turnId, item.source ?? undefined, row.timestamp ?? undefined);
      insertThinking(row.seq);
      if ("tool" in row) {
        if (!trace) {
          trace = [];
          parts.push(
            <div className="trace" key={"tools-" + row.seq}>
              {trace}
            </div>,
          );
        }
        trace.push(node);
      } else {
        trace = undefined;
        parts.push(node);
      }
    });
    const current = state.active?.turnId ?? signal?.turnId;
    if (
      current &&
      !seen.has(current) &&
      state.active?.state !== "unknown" &&
      !sending
    )
      begin(current);
    if (!sending) placeAnchored(Infinity);
    insertThinking(Infinity);
    return rendered;
  }, [
    rows,
    state,
    signal,
    look.value.thinking,
    look.value.trace,
    t,
    saved,
    c.readOnly,
    c.ready,
    c.notice,
    hasDraft,
    files.length,
    submitted,
    preparing,
    creating,
    missingAgent,
    secondary,
    project?.workspaceId,
    d.peer,
    user.username,
  ]);
  return (
    <div
      className="pane stack"
      data-pane={state.sid}
      data-through={state.through}
    >
      {details && (
        <Popup
          title={msg(t, "inspector.runDetails")}
          close={() => detail(false)}
        >
          <div className="scroll" data-run={state.sid}>
            <RunReadings c={c} literal={!!report.report?.literal} />
            <RunDetails live={report} c={c} />
          </div>
        </Popup>
      )}
      {fork && (
        <Popup
          title={msg(t, "pane.createASeparateSession") + " · /" + fork.action}
          busy={creating}
          close={() => reviewFork(undefined)}
        >
          <p>
            {name} · {target?.model} · {target?.root}
          </p>
          <p>
            {fork.action === "clear"
              ? msg(t, "pane.startAFreshConversationAndKeepThe")
              : msg(t, "pane.copyTheSelectedHistoryTheNewSession")}
          </p>
          {fork.position && (
            <select
              className="field"
              aria-label={msg(t, "pane.branchPoint")}
              value={fork.position}
              onChange={(e) =>
                reviewFork({ ...fork, position: Number(e.target.value) })
              }
            >
              {points?.map((n) => (
                <option key={n.position} value={n.position}>
                  {forkBeforeUser(report)
                    ? msg(t, "pane.before")
                    : msg(t, "pane.through")}{" "}
                  #{n.position}
                </option>
              ))}
            </select>
          )}
          <div className="actions">
            <button disabled={creating} onClick={() => reviewFork(undefined)}>
              {msg(t, "actions.cancel")}
            </button>
            <button
              className="primary"
              disabled={
                creating ||
                !c.ready ||
                !!state.active ||
                state.controls.blocksStart ||
                report.report?.generation !== fork.generation
              }
              onClick={branchSession}
            >
              {msg(t, "pane.createSession")}
            </button>
          </div>
        </Popup>
      )}
      {to && <Handoff c={c} to={to} close={() => transfer(undefined)} />}
      {confirm && (
        <Popup
          title={msg(t, "pane.checkAttachmentReaders")}
          close={() => ask(undefined)}
        >
          <p>{confirm.audience.members.join(" · ")}</p>
          <p className="banner">
            {msg(t, "pane.onceUploadedFilesMayRemainVisibleTo")}
          </p>
          <div className="actions">
            <button
              disabled={confirm.files !== files || confirm.draft !== draft}
              className="primary"
              onClick={() => {
                ask(undefined);
                void send(confirm.next, confirm.audience);
              }}
            >
              {msg(t, "pane.sendToThisAudience")}
            </button>
          </div>
        </Popup>
      )}
      <Header
        project={project}
        room={state}
        title={title}
        secondary={secondary}
      />
      <div className={"stack grow" + (blank ? " blank" : "")}>
        <div
          ref={log}
          className="log scroll grow"
          tabIndex={0}
          aria-label={title + msg(t, "pane.messages")}
        >
          {blank && !sending ? (
            <Welcome project={project} root={target?.root} />
          ) : (
            <div className="paper conversation">
              {timeline}
              {sending && submitted && (
                <div className="user" data-pending={submitted.command}>
                  <div className="userBubble">
                    {printable(submitted.value)}
                    <small role="status">
                      {" "}
                      ·{" "}
                      {submitted.turnId
                        ? msg(t, "pane.accepted")
                        : c.pending
                          ? msg(t, "pane.sending")
                          : msg(t, "pane.checkingDelivery")}
                    </small>
                  </div>
                  <Avatar name={user.username} small />
                </div>
              )}
              {state.active?.state === "unknown" && (
                <Uncertain
                  c={c}
                  key={JSON.stringify([
                    state.sid,
                    state.bindingId,
                    state.epoch,
                    state.revision,
                    state.through,
                    state.controls.resolution?.attemptId,
                  ])}
                />
              )}
              <Requests c={c} grants={grants} checkout={approvalCheckout} />
            </div>
          )}
        </div>
        {!blank && (
          <div className="jumpAnchor">
            <button
              className={"jump border" + (unread ? "" : " hidden")}
              onClick={latest}
            >
              <Icon name="down" />
              {msg(t, "actions.backToLatest")}
            </button>
          </div>
        )}
        {c.readOnly ? (
          <div className="paper compose">
            <Inspector
              c={c}
              project={project}
              cite={() => toast(msg(t, "pane.readOnly"))}
            />
            <div className="banner">
              {!state.archived && state.profile === "rpi-history"
                ? msg(t, "pane.importedHistoryReadOnly")
                : state.shared
                  ? msg(t, "pane.readOnly")
                  : msg(t, "pane.archivedSession")}
              {!state.archived && (
                <button
                  className="border"
                  aria-label={msg(t, "pane.runDetailsAndContext")}
                  onClick={context}
                >
                  <Icon name="gauge" />
                  {msg(t, "inspector.runDetails")}
                </button>
              )}
              {!state.archived &&
                !state.shared &&
                state.profile === "rpi-history" && (
                  <button
                    onClick={async () => {
                      try {
                        await changeSession(user, state, { action: "resume" });
                        void d.jump(state.sid);
                      } catch {
                        toast(
                          msg(t, "pane.checkHistoryAndAccessBeforeResuming"),
                        );
                      }
                    }}
                  >
                    {msg(t, "pane.resumeHistory")}
                  </button>
                )}
              {state.archived && !state.shared && (
                <button
                  onClick={async () => {
                    if (
                      state.native?.provider === "acp" &&
                      !window.confirm(
                        msg(t, "pane.verifyTheACPHostAndSessionBefore"),
                      )
                    )
                      return;
                    try {
                      await changeSession(user, state, { action: "reopen" });
                    } catch {
                      toast(msg(t, "pane.couldNotReopenRefreshSessionStatus"));
                      return;
                    }
                    void d.jump(state.sid);
                  }}
                >
                  {msg(t, "pane.reopen")}
                </button>
              )}
            </div>
          </div>
        ) : (
          <Composer
            secondary={secondary}
            context={context}
            permission={c.permission}
            changePermission={c.changePermission}
            preparing={preparing}
            live={report}
            grants={grants}
            files={files}
            attach={attach}
            c={c}
            blank={blank}
            provider={provider}
            project={project}
            model={model}
            effort={effort}
            select={select}
            input={composer}
            draft={draft}
            edit={edit}
            send={send}
            disabled={
              preparing ||
              !c.ready ||
              (!!submitted && !(liveDelivery && c.canAppend)) ||
              (!!pendingDelivery && !available(state, pendingDelivery)) ||
              !!blocked ||
              (!state.active && state.controls.blocksStart) ||
              (!!state.active && !canQueue && !liveDelivery)
            }
          >
            {!to && state.handoff && (
              <TransferStatus
                c={c}
                key={JSON.stringify([
                  state.revision,
                  state.handoff.attempt,
                  state.handoff.state,
                ])}
              />
            )}
            {!connected && slow && (
              <div className="banner small">
                {msg(t, "pane.connecting")}
                <button onClick={c.refresh}>
                  {msg(t, "inspector.reconnect")}
                </button>
              </div>
            )}
            {c.unsent.map((item, i) => (
              <details className="banner" key={i}>
                <summary>{msg(t, "pane.unsentMessage")}</summary>
                <pre>
                  {printable(typeof item === "string" ? item : item.value)}
                </pre>
                <button
                  onClick={() =>
                    c.compose({ unsent: c.unsent.filter((_, n) => n !== i) })
                  }
                >
                  {msg(t, "pane.deleteLocalCopy")}
                </button>
                <button
                  disabled={!!draft || !!files.length}
                  onClick={() =>
                    c.compose({
                      draft: typeof item === "string" ? item : item.value,
                      inputs:
                        typeof item === "string" ? undefined : item.inputs,
                      delivery:
                        typeof item === "string" ? undefined : item.delivery,
                      unsent: c.unsent.filter((_, n) => n !== i),
                    })
                  }
                >
                  {msg(t, "pane.restore")}
                </button>
              </details>
            ))}
            {notice && (
              <div role="alert" className="banner small">
                {notice.recovered
                  ? msg(t, "pane.messageNotSentYourDraftWasKept")
                  : notice.grokRefused
                    ? msg(t, "pane.checkTheOriginalGrokServiceAndModel")
                    : errorHint(notice.code, t) ||
                      (notice.refused || notice.conflict
                        ? msg(t, "pane.requestRefused")
                        : msg(
                            t,
                            "pane.outcomeUnknownCheckTheReceiptBeforeRetrying",
                          ))}
                {notice.target && (
                  <button onClick={() => c.checkReceipt("status")}>
                    {msg(t, "inspector.checkReceipt")}
                  </button>
                )}
                <Tool
                  icon="x"
                  label={msg(t, "pane.dismiss")}
                  onClick={c.dismiss}
                />
              </div>
            )}
            {submitted && !submitted.turnId && !c.pending && (
              <div className="banner">
                {msg(t, "pane.deliveryUnknown")} · {submitted.command}
                <pre>{printable(submitted.value)}</pre>
                <button
                  onClick={() => {
                    if (
                      window.confirm(
                        msg(t, "pane.discardThisLocalCopyThisDoesNot"),
                      )
                    )
                      c.compose(retire(saved.data.composition));
                  }}
                >
                  {msg(t, "pane.discardLocalCopy")}
                </button>
                <button onClick={() => c.checkReceipt("draft")}>
                  {msg(t, "inspector.checkReceipt")}
                </button>
              </div>
            )}
            {checkingStart && connected && slow && !missingAgent && (
              <div role="status" className="info small">
                {msg(t, "pane.checkStart")}
              </div>
            )}
            {missingAgent ? (
              <div role="status" className="banner small">
                <button
                  className="accent"
                  onClick={() => d.configure("agents")}
                >
                  {msg(t, "agents.required", { agent: name })}
                </button>
              </div>
            ) : (
              blocked &&
              !checkingStart && (
                <div role="alert" className="banner small">
                  {legacy
                    ? msg(t, "pane.rpiServiceUnverifiedOlderSessionsMayLack")
                    : report.missing
                      ? msg(t, "pane.cannotVerifyTheWorkspaceCheckProjectRoot")
                      : !report.report && !report.denied
                        ? msg(t, "pane.startFailed")
                        : report.report?.status === "ready"
                          ? msg(t, "pane.startUnavailable")
                          : reason(
                              report.denied ? "denied" : report.report?.status,
                              t,
                              name,
                              undefined,
                              report.report?.agyRole?.state,
                            )}
                  <button
                    onClick={() => {
                      report.refresh();
                      composer.current?.focus();
                    }}
                  >
                    {msg(t, "pane.checkAgain")}
                  </button>
                </div>
              )
            )}
          </Composer>
        )}
        {blank && !c.readOnly && (
          <Prompts
            fill={(s) => {
              edit(s);
              composer.current?.focus();
            }}
          />
        )}
      </div>
    </div>
  );
}
type Grants = ReturnType<typeof useGrants>;
function Uncertain({ c }: { c: Conversation }) {
  const { t } = useStudio();
  const { state, ready, pending } = c;
  const attempt = state.controls.resolution;
  const [review, open] = useState(false);
  const [accepted, accept] = useState(false);
  const enabled = ready && !pending && hasEvidence(state);
  function close() {
    open(false);
    accept(false);
  }
  return (
    <section className="decision unresolved">
      <strong>{msg(t, "pane.outcomeUnknown")}</strong>
      <p>{msg(t, "pane.newTurnsArePausedInspectTheHistory")}</p>
      {attempt && (
        <button
          className="border"
          disabled={!enabled}
          onClick={() => open(true)}
        >
          {msg(t, "pane.reviewUnknownAttempt")}
        </button>
      )}
      {attempt && review && (
        <Popup title={msg(t, "pane.reviewUnknownAttempt")} close={close}>
          <p>{msg(t, "pane.thisOperationMayAlreadyHaveRunClosing")}</p>
          <dl>
            {[
              [msg(t, "pane.server"), location.host],
              [msg(t, "displaypanel.session"), state.sid],
              [msg(t, "displaypanel.binding"), state.bindingId],
              [msg(t, "displaypanel.turn"), state.active?.turnId],
              [msg(t, "pane.operation"), attempt.operation],
              [msg(t, "actions.attempt"), attempt.attemptId],
              [msg(t, "inspector.revision"), state.revision],
            ].map(([key, value]) => (
              <div key={key}>
                <dt>{key}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
          <strong>
            {msg(t, "pane.lastConfirmedEventsThrough")} #{state.through}
          </strong>
          <ol>
            {state.events.slice(-5).map((event) => (
              <li key={event.seq}>
                #{event.seq} · {event.type}
              </li>
            ))}
          </ol>
          <p>
            {attempt.child
              ? msg(t, "pane.theMainTurnRemainsFrozenForSeparate")
              : msg(t, "pane.thisClosesTheCurrentTurnBlockedEntries")}
          </p>
          <label>
            <input
              type="checkbox"
              checked={accepted}
              onChange={(e) => accept(e.target.checked)}
            />
            {msg(t, "pane.iCheckedTheEvidenceAndAcceptThe")}
          </label>
          <div className="actions">
            <button onClick={close}>{msg(t, "actions.goBack")}</button>
            <button
              className="primary"
              disabled={!enabled || !accepted}
              onClick={() => {
                if (!enabled || !accepted) return;
                close();
                void c.submit({
                  type: "dispatch.resolve",
                  payload: {
                    attemptId: attempt.attemptId,
                    decision: "closeWithoutRetry",
                    acknowledgeRisk: true,
                  },
                });
              }}
            >
              {msg(t, "pane.closeWithoutRetry")}
            </button>
          </div>
        </Popup>
      )}
    </section>
  );
}

function Requests({
  c,
  grants,
  checkout,
}: {
  c: Conversation;
  grants: Grants;
  checkout: string;
}) {
  const t = useText(),
    { approval, input, detail, canAllow } = c.state.controls;
  const simulated = !detail && /^mock(-[a-z0-9]{1,24})?$/.test(c.state.profile);
  const description =
    detail || msg(t, simulated ? "agents.practiceHelp" : "agents.noDetail");
  function risk() {
    const action = detail ?? "";
    if (!canAllow) return msg(t, "pane.onlyDenialIsAvailableForThisRequest");
    if (simulated) return null;
    if (action.startsWith("Claude Code · ")) {
      if (/^Claude Code · Web(?:Search|Fetch) · /u.test(action))
        return msg(t, "pane.theRequestBelowGoesToAnExternal");
      if (action.startsWith("Claude Code · ReportFindings · "))
        return msg(t, "pane.theRequestingModelWillReceiveThisReport");
      if (action.startsWith("Claude Code · ScheduleWakeup · "))
        return msg(t, "pane.oneScheduledFollowUpWillIncurAdditional");
    }
    if (hostAccess(action))
      return msg(t, "pane.hostCommandsMayAccessOtherFilesAnd");
    if (kind === "read")
      return msg(t, "pane.theRequestingModelWillReceiveTheFile");
    return msg(t, "pane.thisOperationCanExposeFilesOrChange");
  }
  const [later, defer] = useState<string>();
  const turn = c.state.active?.turnId;
  const d = useStudio(),
    target = c.state.native;
  const origin = d.entries.find((e) => e.session.id === c.state.sid);
  const answer = c.saved.answer;
  useEffect(() => {
    if (answer && (answer.id !== input?.id || answer.turnId !== turn))
      delete c.saved.answer;
  }, [turn, input?.id]);
  const exact =
    !!approval &&
    grants.current?.optional === approval &&
    grants.current.actions &&
    !grants.current.automatic;
  const kind = approvalKind(description);
  const command = kind === "command";
  const heading = simulated
    ? msg(t, "agents.practice")
    : !canAllow || !detail
      ? msg(t, "pane.approvalRequired")
      : command
        ? msg(t, "pane.allowCommand")
        : kind === "read"
          ? msg(t, "pane.allowRead")
          : kind === "edit"
            ? msg(t, "pane.allowEdit")
            : msg(t, "pane.allowTool");
  if (c.state.archived) return null;
  return (
    <>
      {approval && later === approval && (
        <button onClick={() => defer(undefined)}>
          {msg(t, "pane.reviewApproval")}
        </button>
      )}
      {approval && later !== approval && (
        <div className="card decision approvalCard" data-request={approval}>
          <div className="row strong">
            <Icon name="shield" c="accent" />
            <span>{heading}</span>
            {spacer}
            <button className="mute" onClick={() => defer(approval)}>
              {msg(t, "pane.later")}
            </button>
          </div>
          <p className="small approvalTarget">
            {[
              d.serverName,
              origin?.project?.name,
              checkout,
              target ? agentNames[target.provider] : c.state.profile,
              c.state.active?.turnModel ?? target?.model,
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
          {target && (
            <p className="small approvalTarget">
              <bdi>
                {target.host} · {target.root}
              </bdi>
            </p>
          )}
          <div className="cmdPreview">
            <Icon name={command ? "terminal" : "file"} />
            <code style={{ whiteSpace: "pre-wrap" }}>
              {printable(description)}
            </code>
          </div>
          <p className="info">
            {risk()}{" "}
            {exact && c.permission === "ask"
              ? msg(t, "pane.exactHelp")
              : grants.current?.automatic
                ? msg(t, "pane.pastRequest")
                : null}
          </p>
          <div className="cluster decide">
            {c.permission !== "ask" && (
              <button
                className="border"
                onClick={() => c.changePermission("ask")}
              >
                {msg(t, "pane.switchToAskWhenNeeded")}
              </button>
            )}
            {canAllow && c.permission === "ask" && (
              <button
                className="primary"
                disabled={!c.mayRespond || (!detail && !simulated)}
                onClick={() =>
                  c.submit({
                    type: "approval.respond",
                    payload: { approvalId: approval, decision: "allow" },
                  })
                }
              >
                {msg(t, "pane.allowOnce")}
              </button>
            )}
            {canAllow && c.permission === "ask" && exact && (
              <button
                className="border"
                disabled={!grants.live || !c.mayRespond}
                onClick={() => grants.change("action")}
              >
                {msg(t, "pane.allowForThisSession")}
              </button>
            )}
            {canAllow &&
              !exact &&
              c.permission === "ask" &&
              grants.current?.pending === approval &&
              grants.current.enabled &&
              !grants.current.workspace && (
                <button
                  className="border"
                  disabled={!grants.live}
                  onClick={() => grants.change("file")}
                >
                  {msg(t, "pane.allowThisFileForThisSession")}
                </button>
              )}
            <button
              className="mute"
              disabled={!c.mayRespond || grants.busy}
              onClick={() =>
                c.submit({
                  type: "approval.respond",
                  payload: { approvalId: approval, decision: "deny" },
                })
              }
            >
              {msg(t, "pane.deny")}
            </button>
          </div>
        </div>
      )}
      {input && later === input.id && (
        <button onClick={() => defer(undefined)}>
          {msg(t, "pane.resumeReply")}
        </button>
      )}
      {input && input.id !== later && (
        <Question
          key={JSON.stringify([turn, input.id])}
          initial={
            answer?.id === input.id && answer.turnId === turn
              ? answer.value
              : ""
          }
          remember={(value) => {
            if (turn) c.saved.answer = { turnId: turn, id: input.id, value };
          }}
          later={() => defer(input.id)}
          enabled={c.mayRespond}
          prompt={input.prompt}
          options={
            input.replyFormat?.kind === "select"
              ? input.replyFormat.options
              : input.replyFormat?.kind === "confirm"
                ? ["yes", "no"]
                : undefined
          }
          accept={(v) => validAnswer(v, input.questionCount, input.replyFormat)}
          submit={(value) =>
            c.submit({
              type: "input.respond",
              payload: { inputId: input.id, value },
            })
          }
        />
      )}
    </>
  );
}
type ComposeProps = {
  secondary: boolean;
  context?: () => void;
  transport?: ModelChoice["native"]["composer"];
  permission: Permission;
  changePermission: (v: Permission) => void;
  launchAuto?: boolean;
  setLaunchAuto?: (v: boolean) => void;
  preparing?: boolean;
  selectedProfile?: ModelChoice["profile"] | undefined;
  live?: Availability;
  grants?: Grants;
  files: Selection[];
  attach: (files: Selection[]) => void;
  c?: Conversation;
  checking?: boolean;
  blank: boolean;
  provider: Provider | undefined;
  project: Target | undefined;
  model: string;
  effort: string;
  select: (choice: ModelChoice) => void;
  input: React.RefObject<HTMLTextAreaElement | null>;
  draft: string;
  edit: (s: string) => void;
  send: (next: boolean) => void;
  disabled: boolean;
  children: ReactNode;
};
let lastComposer: Element | null = null;
function Composer({
  secondary,
  context,
  transport,
  permission,
  changePermission,
  launchAuto,
  setLaunchAuto,
  preparing = false,
  selectedProfile,
  live,
  grants,
  files,
  attach,
  c,
  blank,
  checking,
  provider,
  project,
  model,
  effort,
  select,
  input,
  draft,
  edit,
  send,
  disabled,
  children,
}: ComposeProps) {
  const d = useStudio(),
    { t, user } = d;
  function showPanel(name: Parameters<typeof d.showPanel>[0]) {
    if (name === "context" && context) return context();
    if (c && c.state.sid !== d.sid) d.swap();
    d.showPanel(name);
  }
  const openModels = useRef<
    ((anchor: HTMLElement, effortOnly: boolean) => void) | null
  >(null);
  // Project lookups and device file reads can settle in either order.
  const activeSelection = useRef({ files, attach, draft, accepts: true });
  const [selecting, count] = useState(0);
  useLayoutEffect(() => {
    activeSelection.current = { files, attach, draft, accepts: !preparing };
    return () => {
      activeSelection.current.accepts = false;
    };
  }, [files, attach, draft, preparing]);
  function updateFiles(next: Selection[]) {
    const current = activeSelection.current;
    if (!current.accepts) return;
    if (next.length > 8) throw new Failure(413);
    limits(next);
    current.files = next;
    current.attach(next);
  }
  const [open, set] = useState<{ anchor: HTMLElement; name: string }>(),
    [queued, change] = useState<{
      entryId: string;
      text: string;
      revision: number;
    }>();
  const { listed } = useAgents();
  const look = useLook(),
    device = useRef<HTMLInputElement>(null);
  const [matches, results] = useState<string[]>([]),
    [cursor, move] = useState(0),
    [skip, ignore] = useState(""),
    [ime, composing] = useState(false);
  const [caret, place] = useState(draft.length);
  const [focused, focus] = useState(false);
  const before = draft.slice(0, caret),
    suffix = draft.slice(caret);
  function typed(area: HTMLTextAreaElement) {
    place(area.selectionStart);
    if (c) c.edit(area.value, true);
    else edit(area.value);
    ignore("");
    move(0);
  }
  function insert(prefix: string) {
    edit(prefix + suffix);
    place(prefix.length);
    requestAnimationFrame(() => {
      const el = input.current;
      if (el?.value === prefix + suffix)
        el.setSelectionRange(prefix.length, prefix.length);
    });
  }
  const path = /(?:^|\s)@([^\s]*)$/.exec(before)?.[1];
  const slash = /(?:^|\s)\/([a-z]*)$/.exec(before)?.[1];
  const shortcuts = (
    [
      ["status", "list", msg(t, "pane.viewSessionCapabilities")],
      ["model", "spark", msg(t, "pane.switchSessionModel")],
      ["effort", "gauge", msg(t, "pane.changeThinkingLevel")],
      ["turn", "clock", msg(t, "pane.thisTurnOnly")],
      ["permissions", "shield", msg(t, "pane.sessionPermissionsAndApprovals")],
      ["thinking", "spark", msg(t, "pane.chooseThinkingDisplay")],
      ["context", "gauge", msg(t, "pane.viewRunDetails")],
      ["review", "diff", msg(t, "pane.reviewWorkspace")],
      ["files", "folder", msg(t, "pane.addProjectReference")],
      ["new", "edit", msg(t, "pane.newSessionInThisProject")],
    ] as const
  ).filter(
    ([command]) => provider || !["model", "effort", "turn"].includes(command),
  );
  const commands = [
    ...new Set([
      ...shortcuts.map(([name]) => name),
      ...offered(provider, live),
    ]),
  ].filter((s) => s.startsWith(slash ?? ""));
  const [findCap, filterCap] = useState("");
  const query = findCap.trim().toLowerCase();
  const matched = shortcuts.filter((item) =>
    item.join(" ").toLowerCase().includes(query),
  );
  const descriptions = new Map([
    ["tools.read", msg(t, "pane.readFiles")],
    ["tools.write", msg(t, "pane.modifyFiles")],
    ["tools.shell", msg(t, "pane.runCommands")],
    ["session.tree", msg(t, "pane.sessionTree")],
    ["session.stats", msg(t, "pane.sessionStatistics")],
    ["permission.mode", msg(t, "pane.permissionMode")],
    ["session.compact.start", msg(t, "pane.compactContext")],
    ["agent.delegate", msg(t, "pane.delegateATask")],
    ["output.structured", msg(t, "pane.structuredOutput")],
    ["thinking.level.cycle", msg(t, "models.thinkingLevel")],
    ["read", msg(t, "pane.readFiles")],
    ["edit", msg(t, "pane.modifyFiles")],
    ["bash", msg(t, "pane.runCommands")],
  ]);
  const features =
    open?.name === "caps"
      ? [
          ...Array.from(live?.report?.features ?? [], ([name, state]) => ({
            name,
            label: descriptions.get(name) ?? name,
            note:
              state.effective === "available"
                ? msg(t, "inspector.available")
                : state.effective === "unknown"
                  ? msg(t, "pane.notReported")
                  : msg(t, "menucommands.unavailable"),
            visible: state.effective === "available",
          })),
          ...(live?.report?.observed ?? []).map((name) => ({
            name,
            label: descriptions.get(name) ?? name,
            note: msg(t, "pane.observedInThisSession"),
            visible: true,
          })),
        ].filter(
          (item) =>
            (item.visible || !!query) &&
            [item.name, item.label, item.note]
              .join(" ")
              .toLowerCase()
              .includes(query),
        )
      : [];
  const options =
    !focused || ime || draft === skip
      ? []
      : slash !== undefined
        ? commands
        : path !== undefined
          ? matches
          : [];
  const support = live?.report?.composer ?? transport;
  const accepts = live?.report
    ? live.has("input.projectFile")
    : support?.project !== false;
  const deviceInput = live?.report
    ? live.has("input.file") || live.has("input.image")
    : support?.device !== false;
  const [once, only] = useState(false);
  const canTune =
    !!provider &&
    listed.includes(provider) &&
    (live?.has("reasoning") ||
      live?.has("model.set") ||
      !!support?.catalogModels ||
      !live?.report);
  useEffect(() => {
    if (!canTune) only(false);
  }, [canTune]);
  useEffect(() => {
    move(0);
    results([]);
    if (!project || path === undefined || !accepts || ime) return;
    const ctl = new AbortController();
    const timer = setTimeout(
      () =>
        reviewPage(
          user,
          project.workspaceId,
          c
            ? { sid: c.state.sid }
            : { project: project.id, workspace: project.workspaceId },
          path
            ? { kind: "search", mode: "path", q: path, path: "" }
            : { kind: "tree", path: "" },
          ctl.signal,
        )
          .then((page) => {
            if (
              !ctl.signal.aborted &&
              (page.kind === "search" || page.kind === "tree")
            )
              results(
                page.items
                  .filter((i) => !("directory" in i && i.directory))
                  .slice(0, 8)
                  .map((i) => i.path),
              );
          })
          .catch(() => {}),
      90,
    );
    return () => {
      clearTimeout(timer);
      ctl.abort();
    };
  }, [path, ime, accepts, project?.workspaceId]);
  function cite(file: Selection, returnFocus = true) {
    if (!accepts) {
      toast(msg(t, "pane.thisAgentCannotReceiveReferences"));
      return;
    }
    if (
      activeSelection.current.files.length >= 8 ||
      activeSelection.current.files.some((f) =>
        "pendingPath" in f
          ? "pendingPath" in file && f.pendingPath === file.pendingPath
          : "path" in file &&
            "path" in f &&
            referenceLabel(f) === referenceLabel(file),
      )
    )
      return;
    try {
      updateFiles([...activeSelection.current.files, file]);
    } catch {
      toast(msg(t, "pane.attachmentLimitReached"));
      return;
    }
    if (returnFocus) {
      if (d.narrow) d.inspect(undefined);
      input.current?.focus();
    }
  }
  async function choosePath(item: string, mention: boolean) {
    if (preparing) return;
    const origin = document.activeElement;
    count((n) => n + 1);
    try {
      const file = c
        ? (
            await contextFiles(
              user,
              c.state.sid,
              [item],
              new AbortController().signal,
            )
          )[0]!
        : await selectReference(
            user,
            project!,
            item,
            new AbortController().signal,
          );
      if (!activeSelection.current.accepts) return;
      // A delayed reference belongs to this draft, even after focus moves.
      cite(file, !mention && document.activeElement === origin);
      if (mention && activeSelection.current.draft === draft)
        insert(before.slice(0, before.lastIndexOf("@")));
    } catch {
      toast(msg(t, "pane.unableToCiteFile"));
    } finally {
      count((n) => n - 1);
    }
  }
  async function pick(item: string, shortcut = false) {
    if (!shortcut && slash === undefined) return choosePath(item, true);
    const prefix = shortcut ? before : before.slice(0, before.lastIndexOf("/"));
    insert(prefix);
    ignore("");
    switch (item) {
      case "turn":
        if (c?.state.native && canTune && project) only(true);
        else toast(msg(t, "pane.turnSettingsUnavailable"));
        break;
      case "model":
        if (input.current) openModels.current?.(input.current, false);
        break;
      case "permissions":
      case "thinking":
      case "status":
        filterCap("");
        if (input.current)
          set({
            anchor: input.current,
            name:
              item === "permissions"
                ? "mode"
                : item === "status"
                  ? "caps"
                  : "thinking",
          });
        break;
      case "context":
        showPanel("context");
        break;
      case "files":
        insert(prefix + (prefix && !/\s$/.test(prefix) ? " " : "") + "@");
        break;
      case "review":
      case "diff":
        showPanel("diff");
        break;
      case "new":
        d.start(project);
        break;
      case "settings":
        d.configure("general");
        break;

      case "effort":
        if (input.current) openModels.current?.(input.current, true);
        break;
      case "fork":
      case "clone":
      case "clear":
      case "compact":
        insert(prefix + "/" + item);
        ignore(prefix + "/" + item + suffix);
        break;
      case "export":
        if (c)
          void downloadBranch(
            user,
            c.state,
            "jsonl",
            new AbortController().signal,
          ).catch(() => toast(msg(t, "pane.exportUnavailable")));
        break;
      default:
        if (live?.report?.claude && inspections.some((i) => i.name === item)) {
          live?.inspect(item);
          showPanel("context");
        } else insert(prefix + "/" + item + " ");
    }
  }
  async function removeFile(i: number, verify = false) {
    if (preparing) return;
    count((n) => n + 1);
    const file = files[i];
    try {
      if (c && file && "upload" in file && file.upload) {
        if (verify) {
          const result = await lookup(
            user,
            c.state.sid,
            file,
            new AbortController().signal,
          );
          updateFiles(
            activeSelection.current.files.map((v) => (v === file ? result : v)),
          );
          return;
        }
        await cleanup(user, c.state.sid, file, new AbortController().signal);
      }
      updateFiles(activeSelection.current.files.filter((v) => v !== file));
    } catch {
      toast(msg(t, "pane.unableToVerifyTheUploadReceipt"));
    } finally {
      count((n) => n - 1);
    }
  }
  const [autoReview, confirmAuto] = useState<{
    grant: Grants["current"];
    target: ComposeProps["transport"];
  }>();
  const automatic = launchAuto || grants?.current?.automatic;
  const [confirmGrant, reviewGrant] = useState<Grants["current"]>();
  const planning = c ? !!live?.has("permission.mode") : !!transport?.plan;
  const restricted = permission !== "ask";
  const granted = !!(
    automatic ||
    grants?.current?.action ||
    grants?.current?.workspace ||
    grants?.current?.file
  );
  const grantStatus = grants?.uncertain
    ? msg(t, "pane.grantUncertain")
    : grants?.failed
      ? msg(t, "pane.readFailed")
      : grants?.unverified
        ? msg(t, "pane.readUnverified")
        : grants?.checking
          ? msg(t, "pane.checkPermissions")
          : undefined;
  // While rechecking the same binding, keep a previously verified default
  // caption for a brief read. The menu and mutation gate always use live data.
  const updating = grants?.checking && grants.refreshingDefault;
  const catchingUp =
    c?.receiving &&
    ((c.state.active?.state === "running" && !c.connected) ||
      (!c.synced && !!(c.state.controls.approval || c.state.controls.input)));
  const settling = !!(updating || catchingUp);
  const [delayed, delay] = useState(false);
  useEffect(() => {
    if (!settling) {
      delay(false);
      return;
    }
    const timer = setTimeout(() => delay(true), 160);
    return () => clearTimeout(timer);
  }, [settling]);
  const askSelected = !restricted && !granted && !grantStatus;
  const mode =
    permission === "view"
      ? msg(t, "inspector.readOnly")
      : permission === "plan"
        ? msg(t, "pane.plan")
        : grantStatus && (!updating || delayed)
          ? grantStatus
          : automatic
            ? msg(t, "pane.fullAccess")
            : grants?.current?.action
              ? msg(t, "pane.exactGrant")
              : grants?.current?.workspace
                ? msg(t, "pane.noApprovalForReads")
                : grants?.current?.file
                  ? msg(t, "pane.1FileAllowed")
                  : msg(t, "pane.askWhenNeeded");
  const active = c?.state.active,
    controls = c?.state.controls;
  // Session sums from loaded history belong in details, never in the live readout.
  const reading = (key: string) =>
    c?.metrics.items.find((i) => i.key === key && !c.metrics.sums.includes(i));
  const metric = (key: string) => reading(key)?.value;
  const estimated = (key: string) => reading(key)?.source === "estimated";
  const speedKey = ["rate.output", "rate.average", "rate.elapsed"].find(
    (key) => metric(key) !== undefined,
  );
  const speed = speedKey ? metric(speedKey) : undefined,
    tokens = metric("usage.total"),
    incoming = metric("usage.input"),
    outgoing = metric("usage.output"),
    used = metric("context.used"),
    limit = metric("context.limit");
  const percent =
    metric("context.percent") ??
    (used !== undefined && limit ? (100 * used) / limit : undefined);
  const remaining =
    metric("context.remaining") ??
    (limit !== undefined && used !== undefined && limit >= used
      ? limit - used
      : undefined);
  const derivedEstimate = (key: string) =>
    estimated(key) ||
    (reading(key)?.source !== "native" &&
      (estimated("context.used") || estimated("context.limit")));
  const compact = (value: string, estimate: boolean) =>
    estimate ? "≈" + value : value;
  const hint = (label: string, value: string | undefined, estimate = false) =>
    label +
    " · " +
    (value === undefined
      ? msg(t, "pane.notReported")
      : (estimate ? msg(t, "displaypanel.estimated") + " " : "") + value);
  const contextHint = [
    c?.metrics.previous && msg(t, "pane.previousUsage"),
    c?.progress,
    tokens !== undefined &&
      hint(
        msg(t, "displaypanel.total"),
        tokens + " tok",
        estimated("usage.total"),
      ),
    incoming !== undefined &&
      hint(
        msg(t, "displaypanel.input"),
        incoming + " tok",
        estimated("usage.input"),
      ),
    outgoing !== undefined &&
      hint(
        msg(t, "displaypanel.output"),
        outgoing + " tok",
        estimated("usage.output"),
      ),
    (used !== undefined || percent === undefined) &&
      hint(
        msg(t, "displaypanel.contextUsed"),
        used === undefined ? undefined : used + " tok",
        estimated("context.used"),
      ),
    limit !== undefined &&
      hint(
        msg(t, "displaypanel.capacity"),
        limit + " tok",
        estimated("context.limit"),
      ),
    percent !== undefined &&
      hint(
        msg(t, "displaypanel.contextShare"),
        contextPercent(percent),
        derivedEstimate("context.percent"),
      ),
    remaining !== undefined &&
      hint(
        msg(t, "displaypanel.remaining"),
        remaining + " tok",
        derivedEstimate("context.remaining"),
      ),
    hint(
      msg(
        t,
        speedKey === "rate.elapsed" ? "pane.elapsedRate" : "displaypanel.speed",
      ),
      speed === undefined ? undefined : Number(speed.toFixed(2)) + " tok/s",
      !!speedKey && estimated(speedKey),
    ),
  ]
    .filter(Boolean)
    .join("\n");
  const thinkingHint = msg(
    t,
    !live?.report
      ? "models.thinkingSignalsDependOnTheLiveSession"
      : live.has("thinking.text")
        ? "models.thoughtText"
        : live.has("thinking.status")
          ? "models.thoughtStatus"
          : "models.thoughtNone",
  );
  const branch = project && d.branch.get(project.workspaceId);
  useLayoutEffect(() => {
    const el = input.current;
    if (!el || CSS.supports("field-sizing", "content")) return;
    el.style.height = "0px";
    el.style.height = el.scrollHeight + "px";
  }, [draft, input]);
  useEffect(() => {
    if (!d.narrow && (!c || document.activeElement === document.body))
      input.current?.focus({ preventScroll: true });
  }, [input]);
  function menu(name: string) {
    return (e: React.MouseEvent<HTMLButtonElement>) =>
      set({ anchor: e.currentTarget, name });
  }
  const close = () => set(undefined);
  function suggest(trigger: string) {
    close();
    edit(draft + (draft && !/\s$/.test(draft) ? " " : "") + trigger);
    ignore("");
    input.current?.focus();
  }
  function deliver(type: "turn.steer" | "turn.follow_up") {
    if (selecting || preparing || !active || !c || restricted) return;
    const delivery = { turnId: active.turnId, type };
    if (!available(c.state, delivery)) return;
    c.compose({ delivery });
    input.current?.focus();
  }
  const missingBytes = files.some(
    (f) => "upload" in f && f.upload === null && !f[deviceBytes],
  );
  async function addFiles(raw: File[]) {
    if (!deviceInput || !raw.length) {
      toast(msg(t, "pane.unsupportedAttachment"));
      return;
    }
    if (preparing) return;
    count((n) => n + 1);
    try {
      const next = await addDevice([], raw);
      updateFiles([...activeSelection.current.files, ...next]);
    } catch {
      toast(msg(t, "pane.chooseSmallTextFilesOrPNGImages"));
    } finally {
      count((n) => n - 1);
    }
  }
  useEffect(() => {
    const pane = input.current?.closest(".pane");
    if (!(pane instanceof HTMLElement)) return;
    const remember = () => {
      lastComposer = pane;
    };
    if (pane.contains(document.activeElement)) remember();
    const receive = (e: Event, files: FileList | undefined) => {
      if (!files?.length || e.defaultPrevented) return;
      const target = e.target instanceof Element ? e.target : null;
      const direct = target?.closest(".pane");
      const fallback = lastComposer?.isConnected
        ? lastComposer
        : document.querySelector(".pane:has(.box textarea)");
      const focused = document.activeElement?.closest(".pane");
      if ((direct ?? focused ?? fallback) !== pane) return;
      if (
        e.type === "paste" &&
        target?.closest("input,textarea,[contenteditable]") &&
        target !== input.current
      )
        return;
      e.preventDefault();
      if (
        document.querySelector("#layer [role=dialog]") ||
        pane.closest("[inert]") ||
        c?.readOnly ||
        preparing
      )
        return;
      void addFiles([...files]);
    };
    const drop = (e: DragEvent) => receive(e, e.dataTransfer?.files);
    const paste = (e: ClipboardEvent) => receive(e, e.clipboardData?.files);
    const over = (e: DragEvent) => {
      if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
    };
    pane.addEventListener("focusin", remember);
    pane.addEventListener("pointerdown", remember);
    document.addEventListener("drop", drop);
    document.addEventListener("paste", paste);
    document.addEventListener("dragover", over);
    return () => {
      pane.removeEventListener("focusin", remember);
      pane.removeEventListener("pointerdown", remember);
      document.removeEventListener("drop", drop);
      document.removeEventListener("paste", paste);
      document.removeEventListener("dragover", over);
    };
  }, [deviceInput, preparing, input, c?.readOnly]);
  const [stopping, stop] = useState<string>();
  useLayoutEffect(() => {
    const id = c?.state.sid ?? "";
    d.actions.set(id, {
      run: (item) => void pick(item, true),
      turn: !!c?.state.native && !!project && canTune,
    });
    return () => {
      d.actions.delete(id);
    };
  });
  const delivery = c?.saved.data.composition.delivery;
  const label =
    delivery?.type === "turn.steer"
      ? msg(t, "pane.sendSteeringMessage")
      : delivery?.type === "turn.follow_up"
        ? msg(t, "pane.sendFollowUp")
        : active
          ? msg(t, "pane.queueMessage")
          : msg(t, "pane.sendMessage");
  const sendDisabled =
    disabled ||
    missingBytes ||
    !!selecting ||
    !draft.trim() ||
    permission === "view" ||
    (permission === "plan" && (!planning || !!active || !!files.length));
  // Keep an existing queue slot through brief cursor gaps. The actual
  // buttons are disabled immediately, including for keyboard activation.
  const [lastReady, rememberReady] = useState<{
    turn: string;
    queue: boolean;
  }>();
  const hold = catchingUp && !delayed && lastReady?.turn === active?.turnId;
  useLayoutEffect(() => {
    if (!hold)
      rememberReady(
        active && c?.ready
          ? { turn: active.turnId, queue: !sendDisabled }
          : undefined,
      );
  }, [active?.turnId, c?.ready, sendDisabled, hold]);
  return (
    <section className="compose paper">
      {missingBytes && (
        <div role="alert" className="banner">
          {msg(t, "pane.deviceFilesMustBeRemovedAndReselected")}
        </div>
      )}
      <Inspector
        restricted={restricted}
        c={c}
        project={project}
        live={live}
        cite={(file) =>
          typeof file === "string" ? void choosePath(file, false) : cite(file)
        }
      />
      {/^\s*\/subagent\s/.test(draft) && (
        <div className="banner small">
          {msg(t, "pane.theDelegatedTaskRunsInThisWorkspace")}
        </div>
      )}
      {children}
      {restricted && (
        <div className="banner small">
          {permission === "view"
            ? msg(t, "pane.viewOnlyInThisTabSendingAnd")
            : !planning
              ? msg(t, "pane.planningIsUnavailableForThisAgentNothing")
              : msg(t, "pane.eachPlainTextMessageRequestsNativePlanning")}
          <button onClick={() => changePermission("ask")}>
            {msg(t, "pane.switchToAskWhenNeeded")}
          </button>
        </div>
      )}
      {live?.report?.grokPlan && (
        <div className="banner">
          {msg(t, "pane.grokPlanActiveStartASeparateSession")}
        </div>
      )}
      {stopping && active?.turnId === stopping && c && (
        <Popup
          title={msg(t, "pane.stopThisTurn")}
          close={() => stop(undefined)}
        >
          <p>
            {c.state.profile} · {active.turnModel ?? model} ·{" "}
            {c.state.native?.root}
          </p>
          <p>{msg(t, "pane.stoppingDoesNotUndoCompletedOperationsYour")}</p>
          <div className="actions">
            <button onClick={() => stop(undefined)}>
              {msg(t, "actions.goBack")}
            </button>
            <button
              className="primary"
              disabled={!c.ready}
              onClick={() => {
                stop(undefined);
                void c.submit({
                  type: "turn.interrupt",
                  payload: { turnId: stopping },
                });
              }}
            >
              {msg(t, "pane.confirmStop")}
            </button>
          </div>
        </Popup>
      )}
      {delivery && c && (
        <button
          className="pill"
          onClick={() => c.compose({ delivery: undefined })}
        >
          {available(c.state, delivery)
            ? label
            : msg(t, "pane.originalTurnUnavailableClearDeliveryMode")}{" "}
          <Icon name="x" />
        </button>
      )}
      <div className="queue">
        {controls?.queue.map((q, i) => (
          <div className="row" key={q.entryId}>
            <small>
              {msg(t, "pane.queued")}
              {i + 1}
            </small>
            <span className="cut grow">{q.text ?? q.state}</span>
            <Tool
              icon="edit"
              label={msg(t, "pane.editQueuedMessage")}
              disabled={(!q.text && !!c?.state.native) || q.state !== "queued"}
              onClick={() =>
                change({
                  entryId: q.entryId,
                  text: q.text ?? "",
                  revision: q.revision,
                })
              }
            />
            <Tool
              icon="x"
              label={msg(t, "pane.cancelQueuedMessage")}
              disabled={
                !c?.ready || !["queued", "claimed", "blocked"].includes(q.state)
              }
              onClick={() =>
                c?.submit({
                  type: "queue.cancel",
                  payload: { entryId: q.entryId },
                })
              }
            />
          </div>
        ))}
      </div>
      {options.length > 0 && (
        <div className="suggest" onMouseDown={(e) => e.preventDefault()}>
          {options.map((v, i) => (
            <Option
              key={v}
              label={(slash === undefined ? "" : "/") + v}
              icon={slash === undefined ? "file" : "terminal"}
              detail={
                slash === undefined
                  ? undefined
                  : (shortcuts.find((item) => item[0] === v)?.[2] ??
                    describeCommand(
                      v,
                      draft,
                      t,
                      syntax(live) === "codex" ? live?.has : undefined,
                      provider,
                    ))
              }
              active={cursor === i}
              onClick={() => pick(v)}
            />
          ))}
        </div>
      )}
      <div className="box">
        {once && canTune && c?.state.native && project && (
          <TurnSettings
            key={c.state.bindingId}
            c={c}
            project={project}
            live={live}
            model={model}
            effort={effort}
            close={() => only(false)}
            restore={input.current}
            apply={(next) => {
              if (!provider || !look.joined(provider)) return;
              const items = files.filter(
                (f): f is Pick => !("pendingPath" in f),
              );
              c.compose({
                inputs:
                  next || items.length
                    ? { ...emptyInputs, items, ...next }
                    : undefined,
              });
              only(false);
            }}
          />
        )}
        {c?.saved.data.composition.inputs?.effort && (
          <div className="cluster">
            <button
              className="pill accent"
              disabled={!canTune}
              onClick={() => only(true)}
            >
              <Icon name="clock" />
              {msg(t, "pane.thisTurnOnly2")} · {model} · {level(effort, t)}
            </button>
            <Tool
              icon="x"
              label={msg(t, "pane.cancelTurnSettings")}
              onClick={() => {
                c.compose({
                  inputs: files.length
                    ? {
                        ...emptyInputs,
                        items: files.filter(
                          (f): f is Pick => !("pendingPath" in f),
                        ),
                      }
                    : undefined,
                });
              }}
            />
          </div>
        )}
        {files.length > 0 && (
          <div className="cluster chips">
            {files.map((file, i) => (
              <button className="pill" key={i} onClick={() => removeFile(i)}>
                <Icon name="attach" />
                <span className="cut">
                  {"pendingPath" in file
                    ? file.pendingPath
                    : "path" in file
                      ? referenceLabel(file)
                      : file.name}
                </span>
                <Icon name="x" c="chev" />
              </button>
            ))}
          </div>
        )}
        {files.map(
          (file, i) =>
            "upload" in file &&
            file.upload === "unknown" && (
              <button key={i} onClick={() => removeFile(i, true)}>
                {msg(t, "pane.checkUploadReceipt")} · {file.name}
              </button>
            ),
        )}
        <input
          type="file"
          multiple
          hidden
          ref={device}
          onChange={async (e) => {
            const raw = Array.from(e.currentTarget.files ?? []);
            e.currentTarget.value = "";
            await addFiles(raw);
          }}
        />
        <textarea
          onFocus={(e) => {
            place(e.currentTarget.selectionStart);
            focus(true);
          }}
          onBlur={() => focus(false)}
          onSelect={(e) => {
            place(e.currentTarget.selectionStart);
            focus(
              e.currentTarget === document.activeElement &&
                e.currentTarget.selectionStart === e.currentTarget.selectionEnd,
            );
          }}
          onCompositionStart={() => composing(true)}
          onCompositionEnd={() => composing(false)}
          aria-label={
            d.peer
              ? msg(t, secondary ? "pane.sideMessage" : "pane.mainMessage", {
                  target:
                    d.entries.find((e) => e.session.id === c?.state.sid)
                      ?.title ??
                    project?.name ??
                    msg(t, "pane.newSession"),
                })
              : msg(t, "pane.messageFor")
          }
          ref={input}
          rows={1}
          placeholder={
            active
              ? msg(t, "pane.keepTypingSendToQueue")
              : blank
                ? msg(t, "pane.describeYourTaskForFilesForCommands")
                : msg(t, "pane.followUpForFilesForCommands")
          }
          value={draft}
          onChange={(e) => typed(e.currentTarget)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.keyCode === 229 || ime) return;
            const mod = e.ctrlKey || e.metaKey;
            if (e.key === "Enter" && mod && (look.value.enter || e.shiftKey)) {
              e.preventDefault();
              const area = e.currentTarget;
              area.setRangeText(
                "\n",
                area.selectionStart,
                area.selectionEnd,
                "end",
              );
              typed(area);
              return;
            }
            if (options.length) {
              if (e.key === "Escape") {
                e.preventDefault();
                ignore(draft);
                return;
              }
              if (["ArrowUp", "ArrowDown"].includes(e.key)) {
                e.preventDefault();
                move(
                  (cursor + options.length + (e.key === "ArrowUp" ? -1 : 1)) %
                    options.length,
                );
                return;
              }
              if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey) {
                e.preventDefault();
                void pick(options[cursor] ?? options[0]!);
                return;
              }
            }
            if (
              e.key === "Enter" &&
              !e.shiftKey &&
              (look.value.enter || mod || e.altKey)
            ) {
              e.preventDefault();
              if (checking) return toast(msg(t, "agents.waitTarget"));
              if (!disabled && !selecting && !missingBytes) send(e.altKey);
              else if (draft.trim())
                toast(msg(t, "pane.messageNotSentYourDraftWasKept"));
            }
          }}
        />
        <div className="row bar" data-syncing={hold || undefined}>
          <Tool
            icon="plus"
            label={msg(t, "pane.attachOrReference")}
            onClick={menu("attach")}
          />
          {!provider && c && (
            <span className="small">{printable(c.state.profile)}</span>
          )}
          {provider && !listed.includes(provider) && (
            <span className="small">
              {agentNames[provider]} · {model}
            </span>
          )}
          {project && provider && listed.includes(provider) && (
            <ModelButtons
              trigger={openModels}
              {...{ user, project, model, provider, effort, selectedProfile }}
              select={select}
              existing={!!c}
              checking={live?.loading}
              recheck={live?.refresh}
              handoffTargets={
                !active && !restricted && !c?.state.handoff && c?.ready
                  ? live?.report?.composer?.handoffTargets
                  : undefined
              }
              allowed={(id, level, agent) =>
                agent !== provider
                  ? (live?.report?.composer?.handoffTargets?.includes(agent) ??
                    !c)
                  : !c ||
                    availableModel(
                      live?.report,
                      c.state.native?.model ?? "",
                      id,
                      level,
                    )
              }
              restore={input.current}
            />
          )}
          {spacer}
          {active && (
            <>
              {controls?.steer && !restricted && (
                <button
                  className="mute small"
                  disabled={!c?.ready}
                  onClick={() => deliver("turn.steer")}
                >
                  {msg(t, "menucommands.steer")}
                </button>
              )}
              {controls?.followUp && !restricted && (
                <button
                  className="mute small"
                  disabled={!c?.ready}
                  onClick={() => deliver("turn.follow_up")}
                >
                  {msg(t, "menucommands.followUp")}
                </button>
              )}
              <Tool
                icon="stop"
                c="send stop"
                label={msg(t, "pane.stopRun")}
                disabled={!c?.ready}
                onClick={() => stop(active.turnId)}
              />
            </>
          )}
          {(!active ||
            !sendDisabled ||
            (hold && lastReady?.queue && draft.trim())) && (
            <button
              className="send"
              aria-label={label}
              data-hint={label}
              disabled={sendDisabled}
              onClick={() => send(false)}
            >
              <Icon name={active ? "list" : "up"} />
            </button>
          )}
        </div>
      </div>
      <div className="row meta">
        <button
          data-act="branch"
          aria-label={msg(t, "inspector.branchesAndWorktrees")}
          onClick={project ? menu("branches") : () => showPanel("trees")}
        >
          <Icon name="branch" />
          <span className="cut">{branch ?? msg(t, "inspector.workspace")}</span>
          {down}
        </button>
        <button
          data-act="mode"
          aria-busy={grants?.checking}
          data-hint={msg(t, "pane.sessionPermissions") + " · " + mode}
          aria-expanded={open?.name === "mode"}
          className={granted ? "elevated" : ""}
          aria-label={msg(t, "pane.sessionPermissions")}
          onClick={menu("mode")}
        >
          <Icon name="shield" />
          <span>{mode}</span>
          {down}
        </button>
        <button
          className="thinkPref"
          aria-expanded={open?.name === "thinking"}
          data-hint={
            msg(t, "actions.thinkingDisplay") +
            " · " +
            msg(
              t,
              look.value.thinking === "compact"
                ? "actions.compact"
                : look.value.thinking === "fixed"
                  ? "actions.full"
                  : "models.statusOnly",
            ) +
            "\n" +
            thinkingHint
          }
          aria-description={thinkingHint}
          aria-label={msg(t, "actions.thinkingDisplay")}
          onClick={menu("thinking")}
        >
          <Icon name="spark" />
          <span>{msg(t, "actions.thinkingDisplay")}</span>
          {down}
        </button>
        {spacer}
        <button
          className="runDetails"
          aria-label={msg(t, "pane.runDetailsAndContext")}
          data-hint={contextHint}
          aria-description={contextHint}
          onClick={() => showPanel("context")}
        >
          {c?.metrics.previous && <span>{msg(t, "pane.previousUsage")}</span>}
          {c?.progress && <span>{c.progress}</span>}
          {speed !== undefined && (
            <i>
              {compact(
                Number(speed.toFixed(2)) + " tok/s",
                !!speedKey && estimated(speedKey),
              )}
            </i>
          )}
          {(tokens !== undefined ||
            incoming !== undefined ||
            outgoing !== undefined) && (
            <span className="tokenCount">
              {tokens !== undefined
                ? compact(
                    compactTokens(tokens) + " tok",
                    estimated("usage.total"),
                  )
                : [
                    incoming !== undefined
                      ? "↑" +
                        compact(
                          compactTokens(incoming),
                          estimated("usage.input"),
                        )
                      : "",
                    outgoing !== undefined
                      ? "↓" +
                        compact(
                          compactTokens(outgoing),
                          estimated("usage.output"),
                        )
                      : "",
                  ]
                    .filter(Boolean)
                    .join(" ")}
            </span>
          )}
          <span
            className="meter"
            style={
              {
                "--used": Math.max(0, Math.min(100, percent ?? 0)) + "%",
              } as React.CSSProperties
            }
          />
          {percent == null
            ? used !== undefined
              ? compact(compactTokens(used) + " tok", estimated("context.used"))
              : active
                ? null
                : "—"
            : compact(
                contextPercent(percent),
                derivedEstimate("context.percent"),
              )}
          <span className={active ? undefined : "detailText"}>
            {msg(t, "inspector.runDetails")}
          </span>
        </button>
      </div>
      {open?.name === "branches" && project ? (
        <BranchMenu
          project={project}
          sid={c?.state.sid}
          anchor={open.anchor}
          restricted={restricted}
          manage={() => showPanel("trees")}
          close={close}
        />
      ) : (
        open && (
          <Popup
            title={
              open.name === "refs"
                ? msg(t, "pane.reviewAttachmentsAndReferences")
                : open.name === "caps"
                  ? msg(t, "pane.sessionCapabilities")
                  : open.name === "attach"
                    ? msg(t, "pane.attach")
                    : open.name === "thinking"
                      ? msg(t, "actions.thinkingDisplay")
                      : msg(t, "pane.sessionPermissions")
            }
            anchor={open.anchor}
            width={
              open.name === "thinking" ? 318 : open.name === "mode" ? 336 : 286
            }
            close={close}
            kind={["caps", "refs"].includes(open.name) ? "modal" : "menu"}
            restore={input.current}
          >
            {open.name === "thinking" ? (
              <ThinkingMenu close={close} />
            ) : open.name === "attach" ? (
              <>
                <Option
                  icon="clock"
                  label={msg(t, "pane.thisTurnOnly")}
                  detail={msg(t, "pane.resetAfterSending")}
                  disabled={!c?.state.native || !canTune || !project}
                  onClick={() => {
                    close();
                    only(true);
                  }}
                />
                <Option
                  icon="list"
                  label={msg(t, "pane.sessionCapabilitiesAndTools")}
                  onClick={() => {
                    filterCap("");
                    set({ ...open, name: "caps" });
                  }}
                />
                <Option
                  icon="pass"
                  label={msg(t, "pane.reviewAttachmentsAndReferences")}
                  detail={files.length + msg(t, "pane.items")}
                  onClick={() => set({ ...open, name: "refs" })}
                />
                <Option
                  icon="attach"
                  label={msg(t, "pane.attachLocalFiles")}
                  detail={msg(t, "pane.chooseFromThisDevice")}
                  disabled={!deviceInput}
                  onClick={() => {
                    close();
                    device.current?.click();
                  }}
                />
                <Option
                  icon="file"
                  label={msg(t, "pane.referenceAProjectFile")}
                  detail={msg(t, "pane.typeToChoose")}
                  disabled={!accepts}
                  onClick={() => suggest("@")}
                />
                <Option
                  icon="terminal"
                  label={msg(t, "pane.viewCommands")}
                  detail={msg(t, "pane.typeToChoose2")}
                  onClick={() => suggest("/")}
                />
              </>
            ) : open.name === "refs" ? (
              <>
                <p>{msg(t, "pane.checkTheFilesBeforeSendingNoFiles")}</p>
                <p className="small">
                  {location.origin} · {c?.state.native?.host ?? project?.name} ·{" "}
                  {c?.state.sid ?? msg(t, "pane.newSession2")} ·{" "}
                  {provider ? agentNames[provider] : c?.state.profile} · {model}
                </p>
                {!files.length && (
                  <p className="mute">{msg(t, "pane.noReferences")}</p>
                )}
                {files.map((file, i) => (
                  <div className="resultLine row" key={i}>
                    <Icon name="file" />
                    <span className="grow">
                      {"pendingPath" in file
                        ? file.pendingPath
                        : "path" in file
                          ? referenceLabel(file)
                          : file.name}
                    </span>
                    <small
                      className="mute"
                      style={{ overflowWrap: "anywhere" }}
                    >
                      {"upload" in file
                        ? msg(t, "pane.device2") +
                          " · " +
                          (file.upload === "unknown"
                            ? msg(t, "pane.verifyReceipt")
                            : file.upload
                              ? msg(t, "pane.uploaded")
                              : msg(t, "pane.notUploaded"))
                        : msg(t, "pane.project")}
                      {" · "}
                      {file.size} B · SHA-256 {file.sha256}
                      {"version" in file && (
                        <>
                          {" "}
                          · {msg(t, "pane.version")} {file.version}
                        </>
                      )}
                    </small>
                    <Tool
                      icon="x"
                      label={msg(t, "pane.remove")}
                      onClick={() => removeFile(i)}
                    />
                  </div>
                ))}
              </>
            ) : open.name === "caps" ? (
              <>
                <div className="row">
                  {provider && <Glyph provider={provider} />}
                  <strong>
                    {provider ? agentNames[provider] : c?.state.profile}
                  </strong>
                  <small>{model}</small>
                  {spacer}
                  {live?.report?.status === "ready" && (
                    <span className="row green small">
                      <i className="dot" />
                      {msg(t, "capabilities.ready")}
                    </span>
                  )}
                </div>
                <p className="info mt">
                  {c?.state.profile ?? msg(t, "pane.defaultProfile")} ·{" "}
                  {location.host} ·{" "}
                  {live?.report?.state ?? msg(t, "pane.notConnected")}
                </p>
                <input
                  className="field"
                  id="findCap"
                  placeholder={msg(
                    t,
                    "pane.searchCapabilitiesCommandsAndTools",
                  )}
                  aria-label={msg(t, "pane.searchCapabilities")}
                  value={findCap}
                  onChange={(e) => filterCap(e.target.value)}
                />
                {live && (
                  <>
                    <Defaults live={live} />
                    <button className="border small" onClick={live.refresh}>
                      {msg(t, "menucommands.recheckCapabilities")}
                    </button>
                  </>
                )}
                <div id="matches">
                  {!!matched.length && (
                    <Section>{msg(t, "pane.workspaceShortcuts")}</Section>
                  )}
                  {matched.map(([name, icon, label]) => (
                    <Option
                      key={name}
                      label={"/" + name}
                      detail={label}
                      icon={icon}
                      tail={more}
                      disabled={name === "turn" && (!c || !canTune)}
                      onClick={() => {
                        close();
                        void pick(name, true);
                      }}
                    />
                  ))}
                  {!!features.length && (
                    <Section>{msg(t, "pane.capabilitiesAndTools")}</Section>
                  )}
                  {features.map(({ name, label, note }, i) => (
                    <div className="pref" key={i}>
                      <div className="grow">
                        <b>{label}</b>
                        <p>
                          {note}
                          {label !== name && " · " + name}
                        </p>
                      </div>
                      <Icon name="shield" c="mute" />
                    </div>
                  ))}
                  {!features.length && !matched.length && (
                    <p className="banner">
                      {msg(t, "pane.noMatchesTryAnotherKeyword")}
                    </p>
                  )}
                </div>
                <div className="actions">
                  <button
                    className="border"
                    disabled={!live}
                    onClick={() => live?.refresh()}
                  >
                    <Icon name="retry" />
                    {msg(t, "actions.recheck")}
                  </button>
                  <button className="neutral" onClick={close}>
                    {msg(t, "pane.done")}
                  </button>
                </div>
              </>
            ) : (
              <>
                <Section>
                  {msg(t, "pane.sessionPermissions")} ·{" "}
                  {c
                    ? (d.entries.find((e) => e.session.id === c.state.sid)
                        ?.title ?? c.state.sid)
                    : msg(t, "pane.newSession2")}
                </Section>
                <Option
                  icon="shield"

                  tail={tick(askSelected)}
                  label={msg(t, "pane.askWhenNeeded")}
                  detail={
                    grantStatus ??
                    msg(t, "pane.askForEachOperationRequiringApproval")
                  }
                  onClick={() => {
                    close();
                    changePermission("ask");
                    if (granted && grants?.current) void grants.change("ask");
                  }}
                />
                <Option
                  icon="file"
                  label={msg(t, "inspector.readOnly")}
                  detail={
                    granted
                      ? msg(t, "pane.revokeReadAccessFirst")
                      : msg(t, "pane.viewOnlyInThisTabPauseSends")
                  }

                  tail={tick(permission === "view")}
                  disabled={granted || !!preparing}
                  onClick={() => {
                    changePermission("view");
                    close();
                  }}
                />
                <Option
                  icon="list"
                  label={msg(t, "pane.plan")}
                  detail={
                    planning
                      ? msg(t, "pane.requestNativePlanningForEachMessage")
                      : msg(t, "pane.unavailableForThisAgent")
                  }

                  tail={tick(permission === "plan")}
                  disabled={!planning || granted || !!preparing}
                  onClick={() => {
                    changePermission("plan");
                    close();
                  }}
                />
                {(transport?.sessionApprovals ||
                  live?.report?.composer?.sessionApprovals ||
                  grants?.current?.actions) && (
                  <Option
                    icon="spark"
                    label={msg(t, "pane.fullAccess")}

                    tail={tick(!!automatic)}
                    detail={
                      grantStatus ??
                      (c && !grants?.current?.actions
                        ? msg(t, "pane.autoUnavailable")
                        : msg(t, "pane.autoHelp"))
                    }
                    disabled={
                      !!automatic ||
                      !!preparing ||
                      restricted ||
                      !!(c && (!grants?.current?.actions || !grants.live))
                    }
                    onClick={() => {
                      close();
                      confirmAuto({
                        grant: grants?.current,
                        target: transport,
                      });
                    }}
                  />
                )}
                {granted && (
                  <>
                    <div className="rule" />
                    <Section>{msg(t, "pane.grantedNow")}</Section>
                  </>
                )}
                {grants?.unverified && (
                  <Option
                    icon="retry"
                    label={msg(t, "pane.recheckPermissions")}
                    detail={msg(t, "pane.readUnknown")}
                    onClick={() => {
                      grants.retry();
                      live?.refresh();
                      close();
                    }}
                  />
                )}
                {grants?.enabled && (
                  <>
                    {granted && (
                      <Option
                        icon="x"
                        label={msg(t, "pane.revokeThisGrant")}
                        detail={
                          automatic
                            ? msg(t, "pane.fullAccess")
                            : grants.current?.action
                              ? msg(t, "pane.exactGrant")
                              : (grants.current?.file ??
                                msg(t, "pane.workspaceReads"))
                        }
                        disabled={!grants.live}
                        onClick={() => {
                          close();
                          void grants.change("ask");
                        }}
                      />
                    )}
                    {grants.current?.file && (
                      <Section>{grants.current.file}</Section>
                    )}
                    {grants.failed || grants.uncertain ? (
                      <Option
                        icon="retry"
                        label={msg(t, "pane.recheckPermissions")}
                        onClick={() => {
                          close();
                          grants.retry();
                        }}
                      />
                    ) : (
                      grants.current?.enabled &&
                      !automatic &&
                      !grants.current.action && (
                        <Option
                          icon="spark"
                          tail={tick(!!grants.current?.workspace)}
                          label={msg(t, "pane.noApprovalForSandboxFileReads")}
                          disabled={
                            restricted ||
                            !grants.current?.enabled ||
                            !grants.live ||
                            grants.current.workspace
                          }
                          detail={msg(t, "pane.thisSessionAndLoginOnly")}
                          onClick={() => {
                            close();
                            reviewGrant(grants.current);
                          }}
                        />
                      )
                    )}
                  </>
                )}
                {controls?.approval && (
                  <>
                    <div className="rule" />
                    <Option
                      icon="shield"
                      label={msg(t, "pane.openApproval")}
                      detail={msg(t, "pane.stillPending")}
                      onClick={() => {
                        close();
                        requestAnimationFrame(() =>
                          input.current
                            ?.closest("[data-pane]")
                            ?.querySelector(".approvalCard")
                            ?.scrollIntoView({ block: "nearest" }),
                        );
                      }}
                    />
                  </>
                )}
              </>
            )}
          </Popup>
        )
      )}
      {grants?.uncertain && (
        <div className="banner">
          {msg(t, "pane.approvalOutcomeUnknownRecheckPermissions")}
        </div>
      )}
      {autoReview && (
        <Popup
          title={msg(t, "pane.autoTitle")}
          close={() => confirmAuto(undefined)}
        >
          <p className="approvalTarget">
            {[
              d.serverName,
              project?.name,
              c?.state.native?.root,
              branch,
              c
                ? d.entries.find((e) => e.session.id === c.state.sid)?.title
                : msg(t, "pane.newSession2"),
              provider && agentNames[provider],
              model,
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
          <div className="banner decision">{msg(t, "pane.autoRisk")}</div>
          <p className="info">{msg(t, "pane.autoLimits")}</p>
          <div className="actions">
            <button onClick={() => confirmAuto(undefined)}>
              {msg(t, "actions.cancel")}
            </button>
            <button
              className="primary"
              disabled={
                restricted ||
                (c
                  ? !grants?.live || grants.current !== autoReview.grant
                  : !setLaunchAuto || transport !== autoReview.target)
              }
              onClick={() => {
                confirmAuto(undefined);
                if (c) void grants?.change("automatic");
                else setLaunchAuto?.(true);
              }}
            >
              {msg(t, "pane.autoConfirm")}
            </button>
          </div>
        </Popup>
      )}
      {confirmGrant && (
        <Popup
          title={msg(t, "pane.allowSandboxFileReads")}
          close={() => reviewGrant(undefined)}
        >
          <p>
            {c?.state.native?.host} · {c?.state.native?.root} ·{" "}
            {c?.state.native?.model}
          </p>
          <div className="banner">
            {msg(t, "pane.futureReadsInThisLoginAndSession")}
          </div>
          <div className="actions">
            <button onClick={() => reviewGrant(undefined)}>
              {msg(t, "actions.cancel")}
            </button>
            <button
              className="primary"
              disabled={!grants?.live || grants.current !== confirmGrant}
              onClick={() => {
                reviewGrant(undefined);
                void grants?.change("workspace");
              }}
            >
              {msg(t, "pane.allowForThisSession")}
            </button>
          </div>
        </Popup>
      )}
      {queued && (
        <Popup
          close={() => change(undefined)}
          title={msg(t, "pane.editQueuedMessage")}
        >
          <textarea
            className="field"
            aria-label={msg(t, "pane.replacementText")}
            value={queued.text}
            onChange={(e) => change({ ...queued, text: e.target.value })}
          />
          <button
            className="primary"
            disabled={
              !c?.ready ||
              !queued.text.trim() ||
              !controls?.queue.some(
                (q) =>
                  q.entryId === queued.entryId &&
                  q.revision === queued.revision &&
                  q.state === "queued",
              )
            }
            onClick={() => {
              void c?.submit({
                type: "queue.update",
                payload: { entryId: queued.entryId, ...content(queued.text) },
              });
              change(undefined);
            }}
          >
            {msg(t, "pane.save")}
          </button>
        </Popup>
      )}
    </section>
  );
}

function TurnSettings({
  c,
  project,
  live,
  model,
  effort,
  restore,
  close,
  apply,
}: {
  c: Conversation;
  project: Target;
  live: Availability | undefined;
  model: string;
  effort: string;
  restore: HTMLElement | null;
  close: () => void;
  apply: (next?: { modelForTurn: string | undefined; effort: string }) => void;
}) {
  const { user, t } = useStudio();
  const target = c.state.native!;
  const defaults = c.saved.data.modelChoice;
  const [name, choose] = useState(model),
    [strength, adjust] = useState(effort);
  const list = useLoad(
    (signal) => capabilities(user, project, c.state, signal),
    c.state.bindingId,
  );
  const loading = !list || live?.loading;
  const models =
    !loading && list?.value
      ? list.value.models.flatMap((m) => {
          const efforts = m.efforts.filter((v) =>
            availableModel(live?.report, target.model, m.id, v),
          );
          return efforts.length ? [{ ...m, efforts }] : [];
        })
      : [];
  const selected = models.find((m) => m.id === name);
  const efforts = selected?.efforts ?? [];
  const value = efforts.includes(strength) ? strength : efforts[0];
  return (
    <Popup title={msg(t, "pane.thisTurnOnly3")} close={close} restore={restore}>
      <p className="row">
        <Glyph provider={target.provider} tiny />
        {agentNames[target.provider]} ·{" "}
        {msg(t, "pane.sessionSettingsResumeAfterYourNextMessage")}
      </p>
      <div className="pref">
        <div className="grow">
          <b>{msg(t, "pane.turnModel")}</b>
          <p>
            {msg(t, "pane.sessionDefault")} ·{" "}
            {defaults?.modelForTurn ?? target.model}
          </p>
        </div>
        <select
          id="onceModel"
          aria-label={msg(t, "pane.turnModel")}
          aria-busy={loading}
          value={selected?.id ?? ""}
          onChange={(e) => {
            choose(e.target.value);
            adjust(
              models.find((m) => m.id === e.target.value)?.defaultEffort ?? "",
            );
          }}
        >
          {!selected && (
            <option disabled value="">
              {msg(t, loading ? "agents.checking" : "models.chooseModel")}
            </option>
          )}
          {models.map((m) => (
            <option key={m.id}>{m.id}</option>
          ))}
        </select>
      </div>
      <div className="pref">
        <div className="grow">
          <b>{msg(t, "models.thinkingLevel")}</b>
          <p>
            {msg(t, "pane.sessionDefault")} ·{" "}
            {level(defaults?.effort ?? target.effort, t)}
          </p>
        </div>
        <select
          id="onceEffort"
          aria-label={msg(t, "pane.turnThinkingLevel")}
          disabled={!value}
          value={value ?? ""}
          onChange={(e) => adjust(e.target.value)}
        >
          {efforts.map((v) => (
            <option key={v} value={v}>
              {level(v, t)}
            </option>
          ))}
        </select>
      </div>
      {!loading && !value && (
        <p className="banner">{msg(t, "pane.checkModelAvailability")}</p>
      )}
      <div className="actions">
        <button onClick={() => apply()}>
          {msg(t, "pane.restoreDefaults")}
        </button>
        <button
          className="primary"
          disabled={!value || !c.ready}
          onClick={() =>
            value &&
            apply({
              effort: value,
              modelForTurn: name === target.model ? undefined : name,
            })
          }
        >
          {msg(t, "pane.applyToNextMessage")}
        </button>
      </div>
    </Popup>
  );
}
