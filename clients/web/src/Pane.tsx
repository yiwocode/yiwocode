import { hasEvidence } from "./replay";
import { describeCommand } from "./commandCopy";
import { offered, nativeAction } from "./MenuCommands";
import { inspections } from "./claudeSession";
import { downloadBranch } from "./branchExport";
import type { Availability } from "./Capabilities";
import { Answer, Question, printable } from "./Reading";
import { useGrants } from "./useGrants";
import { ReplyChanges } from "./LineReview";
import { TransferStatus, Handoff, Thinking } from "./Actions";
import { providers } from "./Symbols";
import { useLook, tick } from "./UI";
import { viewers } from "./history";
import { treeStatus } from "./git";
import {
  capabilities,
  addDevice,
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
import { Inspector, BranchMenu, useLoad } from "./Inspector";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useLayoutEffect,
  type ReactNode,
} from "react";
import { useStudio, type Channel } from "./Studio";
import { create, snapshot, type Snapshot, draftScope } from "./sessions";
import { useConversation, type Conversation } from "./useConversation";
import { useReading } from "./useReading";
import { useCapabilities, reason } from "./Capabilities";
import {
  agentNames,
  createNative,
  discover,
  type Target,
  type Provider,
} from "./native";
import { Icon, logo, Glyph, down, more, spacer } from "./Symbols";
import { Tool, Popup, Option, Section, toast, useText } from "./UI";
import {
  level,
  ModelButtons,
  ThinkingChoices,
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
          label={t("Open sidebar", "展开侧栏")}
          onClick={toggle}
        />
      )}
      <div className="row grow g0">
        {!secondary && (
          <>
            <button
              className="mute"
              aria-label={t("Switch project", "切换项目")}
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
              {project?.name} · {location.host}
            </span>
            {room?.shared ? t("Shared · ", "已分享 · ") : ""}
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
              label={t("Swap panes", "与主窗口交换")}
              onClick={d.swap}
            />
            <Tool
              icon="x"
              label={t("Close parallel session", "关闭并排会话")}
              onClick={() => d.pair(undefined)}
            />
          </>
        ) : (
          <>
            <Tool
              icon="split"
              label={t("Open alongside", "并排打开会话")}
              c={peer ? "on" : ""}
              onClick={() => (peer ? d.pair(undefined) : menu("split"))}
            />
            {!room?.shared && (
              <Tool
                icon="folder"
                label={t("Workspace files", "工作区文件")}
                c={"folderAction " + (panel === "files" ? "on" : "")}
                onClick={() => showPanel("files")}
              />
            )}
            <Tool
              icon="terminal"
              label={t("Run output", "运行输出")}
              c={"wide " + (panel === "output" ? "on" : "")}
              onClick={() => showPanel("output")}
            />
            {!room?.shared && (
              <Tool
                icon="diff"
                label={t("View changes", "查看变更")}
                c={panel === "diff" ? "on" : ""}
                onClick={() => showPanel("diff")}
              />
            )}
            <Tool
              icon="edit"
              label={t("New session", "新建会话")}
              c="short"
              onClick={() => d.start(project)}
            />
          </>
        )}
      </div>
    </header>
  );
}
function Welcome({ project }: { project: Target | undefined }) {
  const { t, menu } = useStudio();
  return (
    <div className="empty stack">
      {logo}
      <h2>
        {t("What would you like to do in ", "今天想在 ") +
          (project?.name ?? location.host) +
          t(" today?", " 做什么？")}
      </h2>
      <button
        className="mute small"
        onClick={(e) => menu("projects", e.currentTarget)}
      >
        <Icon name="folder" />
        <span className="cut">
          {location.hostname} · {project?.name}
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
        t("Explore the project", "了解项目结构"),
        t("Review current changes", "审阅当前变更"),
        t("Plan implementation", "制定实现计划"),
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
    <NewSession project={channel.project} />
  );
}
function NewSession({ project }: { project: Target }) {
  const { t, user, created } = useStudio();
  const { starts } = useStudio();
  const prior = starts.get(project.workspaceId);
  const look = useLook(),
    preferred = look.value.preferred;
  const [selectedMode, changePermission] = useState<Permission | undefined>(
    prior?.permission,
  );
  const permission = selectedMode ?? look.value.permission ?? "ask";

  const [choice, choose] = useState<ModelChoice | undefined>(prior?.choice),
    [draft, edit] = useState(prior?.draft ?? ""),
    [busy, wait] = useState(false),
    [error, fail] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  const [files, attach] = useState<Selection[]>(prior?.files ?? []);
  useLayoutEffect(() => {
    if (draft || files.length || choice)
      starts.set(project.workspaceId, {
        draft,
        files,
        choice,
        permission: selectedMode,
        projectId: project.id,
      });
    else starts.delete(project.workspaceId);
  }, [draft, files, choice, selectedMode, starts, project.workspaceId]);
  const canStart =
    permission === "ask" ||
    (permission === "plan" &&
      (choice?.native.provider === "grok" ||
        choice?.native.provider === "agy") &&
      !files.length);
  const provider =
    choice?.native.provider ??
    providers.find((p) => p === preferred?.agent) ??
    "codex";
  const controller = useRef<AbortController | null>(null);
  useEffect(() => {
    const ctl = new AbortController();
    discover(user, project, ctl.signal, provider)
      .then((native) => {
        const model =
          native.models.find((m) => m.id === preferred?.id) ?? native.models[0];
        if (ctl.signal.aborted) return;
        if (
          preferred?.agent === provider &&
          !native.models.some((m) => m.id === preferred.id)
        ) {
          fail(
            t(
              "Default model unavailable. Choose a model.",
              "默认模型不可用，请选择模型。",
            ),
          );
          return;
        }
        if (
          preferred?.project === project.id &&
          preferred.agent === provider &&
          preferred.slot
        ) {
          const saved = native.profiles.find(
            (p) =>
              p.slot === preferred.slot &&
              p.revision === preferred.revision &&
              p.model === preferred.id &&
              p.effort === preferred.effort,
          );
          if (saved) choose((c) => c ?? { native, profile: saved });
          else
            fail(
              t(
                "Profile changed. Select a profile again.",
                "配置已变化，请重新选择。",
              ),
            );
          return;
        }
        if (model)
          choose(
            (c) =>
              c ?? {
                native,
                profile: profileOf(native, model, preferred?.effort),
              },
          );
      })
      .catch(() => {});
    return () => {
      ctl.abort();
      controller.current?.abort();
    };
  }, [user, project]);
  async function send(next: boolean) {
    if (!choice || busy || !draft.trim() || !canStart) return;
    const ctl = (controller.current = new AbortController());
    wait(true);
    fail("");
    try {
      const title = Array.from(draft.trim().split(/\r?\n/)[0] ?? "")
        .slice(0, 96)
        .join("");
      const room = await createNative(
        user,
        project,
        choice.native,
        choice.profile,
        ctl.signal,
        title,
      );
      if (ctl.signal.aborted) return;
      const inputs: Pick[] = [];
      try {
        for (const f of files) {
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
          created(room, draft, false, [], permission, true);
          toast(
            t(
              "Session created. Recheck the selected files before sending.",
              "会话已创建。请检查所选文件后再发送。",
            ),
          );
        }
        return;
      }
      if (!ctl.signal.aborted) {
        look.save({
          ...look.value,
          preferred: {
            agent: choice.native.provider,
            id: choice.profile.model,
            effort: choice.profile.effort,
          },
        });
        starts.delete(project.workspaceId);
        created(room, draft, next, inputs, permission);
      }
    } catch (e) {
      if (!ctl.signal.aborted) {
        fail(
          e instanceof Failure && e.status === 403
            ? t("Check project execution access.", "请检查项目执行权限。")
            : t(
                "Could not confirm session creation. Check the sidebar and your model selection.",
                "无法确认会话是否已创建。请检查侧栏和模型选择。",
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
        title={t("New session", "新建会话")}
        secondary={false}
      />
      <div className="stack grow blank" inert={busy} aria-busy={busy}>
        <div className="log scroll grow" tabIndex={0}>
          <Welcome project={project} />
        </div>
        <Composer
          files={files}
          attach={attach}
          project={project}
          selectedProfile={choice?.profile}
          provider={provider}
          model={choice?.profile.model ?? ""}
          effort={choice?.profile.effort ?? ""}
          select={(c) => {
            choose(c);
            fail("");
          }}
          input={input}
          draft={draft}
          edit={edit}
          send={send}
          permission={permission}
          changePermission={changePermission}
          disabled={busy || !choice || !canStart}
          blank
        >
          {error && (
            <div className="banner red" role="alert">
              {error}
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
  const c = useConversation(
    user,
    room,
    drafts,
    replace,
    (e) => d.denied(e, room.sid, secondary),
    initial.permission,
  );
  const { state, edit, composer, notice, saved, draft, connected, submitted } =
    c;
  const grants = useGrants(user, state, c.ready);
  const { log, unread, latest } = useReading(state, saved, composer);
  const report = useCapabilities(
    user,
    state,
    connected,
    notice?.refused && notice.code === "NOT_FOUND" ? notice.command : undefined,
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
    provider = target?.provider ?? "codex";
  const name = target ? agentNames[provider] : state.profile;
  const chosen = inputs?.effort ? inputs : saved.data.modelChoice;
  const model = chosen?.modelForTurn ?? target?.model ?? "",
    effort = chosen?.effort ?? target?.effort ?? "";
  const title = entry?.title ?? name;
  const blank = !state.active && !state.through && !state.messages.length;
  const [fork, reviewFork] = useState<{
    action: string;
    generation: string;
    position?: number;
  }>();
  const points = report.report?.tree?.nodes.filter((n) =>
    provider === "rpi" ? n.canFork : n.kind === "assistant",
  );
  const start = useRef(initial.send);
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
  useEffect(() => {
    if (
      start.current &&
      draft === start.current &&
      ((c.permission !== "plan" &&
        provider !== "grok" &&
        !draft.trimStart().startsWith("/")) ||
        !report.loading) &&
      c.ready &&
      !state.active &&
      !state.through &&
      !submitted
    ) {
      start.current = undefined;
      (secondary ? d.pair : d.display)({ room });
      void send(!!initial.next);
    }
  }, [draft, c.ready, state.revision, report.loading]);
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
  const blocked =
    (provider === "grok" && !state.active && !report.has("turn.start")) ||
    report.missing ||
    report.denied ||
    (report.report && report.report.status !== "ready");
  const legacy =
    provider === "rpi" &&
    state.profileRevision === 1 &&
    report.report?.status === "unsupported";
  function select(choice: ModelChoice) {
    if (c.permission !== "ask" && choice.native.provider !== provider)
      return toast(
        t(
          "Switch to Ask when needed before handing off.",
          "交接前请切回需要时询问。",
        ),
      );
    if (choice.native.provider !== provider) {
      if (state.handoff || !c.ready || state.active) {
        toast(
          t(
            "Finish the current operation before switching agents.",
            "请先完成当前操作，再切换 Agent。",
          ),
        );
        return;
      }
      transfer(choice);
      return;
    }
    const modelForTurn =
      choice.profile.model === target?.model ? undefined : choice.profile.model;
    if (
      modelForTurn &&
      provider !== "codex" &&
      (!report.report?.turnCycle?.some(
        (m) =>
          m.id === modelForTurn && m.efforts.includes(choice.profile.effort),
      ) ||
        modelForTurn.split("/")[0] !== target?.model.split("/")[0])
    ) {
      toast(
        t(
          "Model not available for this session. Start a separate session.",
          "当前会话不可切换到该模型，请另开会话。",
        ),
      );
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
        toast(
          t(
            "Choose a supported agent and send plain text without other options.",
            "规划模式需要受支持的 Agent 和不带其他选项的普通文本。",
          ),
        );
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
      toast(
        t(
          "Literal slash input is unavailable here. Nothing sent.",
          "此处不支持斜杠原文输入。未发送。",
        ),
      );
      return;
    }
    if (pendingDelivery) {
      if (!available(state, pendingDelivery)) return;
      if (pendingDelivery.type !== "queue.add") {
        if (inputs || chosen) {
          toast(
            t(
              "Remove turn overrides and attachments first.",
              "请先移除本轮设置和附件。",
            ),
          );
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
      toast(
        t(
          "Literal slash input is unavailable here. Nothing sent.",
          "此处不支持斜杠原文输入。未发送。",
        ),
      );
      return;
    }
    if (command.kind !== "literal" && command.kind !== "text") {
      const action =
        !state.active && !files.length && nativeAction(provider, draft, report);
      if (action) await c.submit(action);
      else
        toast(
          t(
            "Command unavailable. Check /status or edit the draft. Nothing sent.",
            "此处无法执行该命令，请核对 /status 或修改草稿。未发送。",
          ),
        );
      return;
    }
    if (
      (provider === "grok" || provider === "acp") &&
      draft.trimStart().startsWith("!")
    ) {
      toast(
        t("Shell syntax is unavailable here.", "当前会话不支持 shell 指令。"),
      );
      return;
    }
    if (state.active) {
      if (files.length || chosen) {
        toast(
          t(
            "Remove turn overrides and files before queuing.",
            "排队前请移除本轮设置和附件。",
          ),
        );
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
      toast(
        t(
          "Message too large. Shorten it and try again.",
          "消息过长，请缩短后重试。",
        ),
      );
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
          (await c.submit(action)) &&
          next &&
          !secondary
        )
          d.start(project);
      } catch (e) {
        toast(
          e instanceof Failure && e.status === 409
            ? t(
                "File or access changed. Select the file again.",
                "文件或权限有变化，请重新选择。",
              )
            : t(
                "Check the attachment, model and upload receipt.",
                "请检查附件、模型和上传回执。",
              ),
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
      !offered(provider, report).has(fork.action)
    )
      return;
    const ctl = (parallel.current = new AbortController());
    setCreating(true);
    try {
      const current = await report.recheck(ctl.signal);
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
        toast(
          t(
            "Session creation not confirmed. Check the session list.",
            "未确认会话创建结果，请核对会话列表。",
          ),
        );
      }
    } finally {
      parallel.current = null;
      reviewFork(undefined);
      setCreating(false);
    }
  }
  async function alongside(reply: string) {
    if (!target || !project || !c.ready || parallel.current) return;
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
        { title: t("Side question", "旁路提问"), effort: target.effort },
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
        next.native?.provider !== provider ||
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
        toast(
          t(
            "Could not verify the new session. Check the session list.",
            "无法核实新会话，请检查会话列表。",
          ),
        );
      }
    } finally {
      parallel.current = null;
      setCreating(false);
    }
  }
  const rows = transcript(state.messages, state.activity);
  const timing = new Map<string, { start: number; end?: number }>();
  for (const e of state.native ? state.activity : state.events) {
    if (!e.turnId) continue;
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
      <small>
        {t("Took " + seconds + " seconds", "用时 " + seconds + " 秒")}
      </small>
    );
  }
  return (
    <div
      className="pane stack"
      data-pane={state.sid}
      data-through={state.through}
    >
      {fork && (
        <Popup
          title={
            t("Create a separate session", "新建独立会话") +
            " · /" +
            fork.action
          }
          busy={creating}
          close={() => reviewFork(undefined)}
        >
          <p>
            {name} · {target?.model} · {target?.root}
          </p>
          <p>
            {fork.action === "clear"
              ? t(
                  "Start a fresh conversation and keep the original.",
                  "从空白会话开始，原会话保留。",
                )
              : t(
                  "Copy the selected history. The new session will use the same workspace.",
                  "复制所选历史，新会话仍使用同一工作区。",
                )}
          </p>
          {fork.position && (
            <select
              className="field"
              aria-label={t("Branch point", "分支位置")}
              value={fork.position}
              onChange={(e) =>
                reviewFork({ ...fork, position: Number(e.target.value) })
              }
            >
              {points?.map((n) => (
                <option key={n.position} value={n.position}>
                  {provider === "rpi"
                    ? t("Before", "之前")
                    : t("Through", "截至")}{" "}
                  #{n.position}
                </option>
              ))}
            </select>
          )}
          <div className="actions">
            <button disabled={creating} onClick={() => reviewFork(undefined)}>
              {t("Cancel", "取消")}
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
              {t("Create session", "创建会话")}
            </button>
          </div>
        </Popup>
      )}
      {to && <Handoff c={c} to={to} close={() => transfer(undefined)} />}
      {confirm && (
        <Popup
          title={t("Check attachment readers", "核对附件可见范围")}
          close={() => ask(undefined)}
        >
          <p>{confirm.audience.members.join(" · ")}</p>
          <p className="banner">
            {t(
              "Once uploaded, files may remain visible to these readers even if sending fails. If sending fails, check the receipt and remove the unused upload from the draft.",
              "上传后，即使消息发送失败，上述成员也可能看到文件。发送失败时，请核对回执，并在草稿中移除未使用的上传文件。",
            )}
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
              {t("Send to this audience", "确认发送")}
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
          aria-label={title + t(" messages", " 的消息")}
        >
          {blank ? (
            <Welcome project={project} />
          ) : (
            <div className="paper conversation">
              {rows.map((row, i) => {
                const k = row.seq + "-" + i;
                if ("message" in row) {
                  const m = row.message;
                  return m.role === "user" ? (
                    <div
                      key={k}
                      data-item={m.itemId}
                      data-seq={row.seq}
                      className="user"
                    >
                      {m.text}
                    </div>
                  ) : (
                    <article
                      key={k}
                      data-item={m.itemId}
                      data-seq={row.seq}
                      className="answer"
                    >
                      <div className="row agent">
                        <Glyph provider={provider} />
                        <b>{name}</b>
                        <small>
                          {m.turnModel ?? target?.model} &nbsp;·&nbsp;{" "}
                          {row.timestamp &&
                            new Date(row.timestamp).toLocaleTimeString([], {
                              hour: "2-digit",
                              minute: "2-digit",
                            })}
                        </small>
                      </div>
                      <Answer value={m.text} />
                      {!state.shared && (
                        <ReplyChanges
                          reopen={() => d.inspect("diff")}
                          activity={state.activity}
                          latest={m.turnId}
                          href={"#session/" + state.sid + "/review/turn/"}
                          t={t}
                        />
                      )}
                      <div className="row responseActions">
                        <Tool
                          icon="copy"
                          label={t("Copy reply", "复制回答")}
                          onClick={() => navigator.clipboard.writeText(m.text)}
                        />
                        {!c.readOnly && (
                          <>
                            <Tool
                              icon="quote"
                              label={t("Quote in message", "引用到输入框")}
                              onClick={() => {
                                edit(
                                  draft +
                                    m.text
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
                              label={t("Regenerate", "重新生成")}
                              disabled={
                                !c.ready ||
                                !!state.active ||
                                !!submitted ||
                                state.controls.blocksStart ||
                                !!blocked
                              }
                              onClick={() => {
                                const prior = rows
                                  .slice(0, i)
                                  .reverse()
                                  .find(
                                    (x) =>
                                      "message" in x &&
                                      x.message.role === "user",
                                  );
                                if (prior && "message" in prior) {
                                  const text = prior.message.text;
                                  if (
                                    !text.trim() ||
                                    resolveSlash(text, []).kind !== "text" ||
                                    text.trimStart().startsWith("!") ||
                                    (target &&
                                      (!prior.message.source?.endsWith(
                                        " · " + state.bindingId,
                                      ) ||
                                        (prior.message.turnModel &&
                                          prior.message.turnModel !==
                                            target.model)))
                                  ) {
                                    toast(
                                      t(
                                        "Review this request and its original target before sending again.",
                                        "请先核对原请求及其目标后再发送。",
                                      ),
                                    );
                                    return;
                                  }
                                  void c.submit(
                                    {
                                      type: "turn.start",
                                      payload: content(text),
                                    },
                                    text,
                                  );
                                }
                              }}
                            />
                            <Tool
                              icon="split"
                              label={t("Continue alongside", "在旁边继续提问")}
                              disabled={
                                !c.ready || !target || !project || creating
                              }
                              onClick={() => void alongside(m.text)}
                            />
                          </>
                        )}
                        {duration(m.turnId)}
                      </div>
                    </article>
                  );
                }
                if ("tool" in row)
                  return look.value.trace === false ? null : (
                    <div className="trace" data-seq={row.seq} key={k}>
                      <details>
                        <summary>
                          <Icon name="terminal" />
                          <span className="cut">
                            {row.tool.start.detail || row.tool.start.label}
                          </span>
                          {more}
                        </summary>
                        <pre>{row.tool.output}</pre>
                      </details>
                    </div>
                  );
                const event = "event" in row ? row.event : row.agent;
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
                const label =
                  "agent" in row
                    ? [event.label, event.detail].filter(Boolean).join(" · ")
                    : result(event, t, name);
                return label ? (
                  <div className="small mute banner" key={k} data-seq={row.seq}>
                    {label}
                  </div>
                ) : null;
              })}
              <Thinking
                key={look.value.thinking + state.active?.turnId}
                c={c}
              />
              {state.active?.state === "unknown" ? (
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
              ) : (
                state.active &&
                (!c.display?.thinking ||
                  ["ended", "idle"].includes(c.display.thinking.status)) && (
                  <div className="row mute">
                    <i className="spin" />
                    {name}
                  </div>
                )
              )}
              <Requests c={c} grants={grants} />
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
              {t("Back to latest", "回到最新")}
            </button>
          </div>
        )}
        {c.readOnly ? (
          <div className="paper compose">
            <Inspector
              c={c}
              project={project}
              cite={() => toast(t("Read only", "只读会话"))}
            />
            <div className="banner">
              {!state.archived && state.profile === "rpi-history"
                ? t("Imported history · Read only", "导入历史 · 只读")
                : state.shared
                  ? t("Read only", "只读会话")
                  : t("Archived session", "已归档会话")}
              {!state.archived && (
                <button
                  className="border"
                  aria-label={t(
                    "Run details and context",
                    "运行详情与上下文用量",
                  )}
                  onClick={() => {
                    if (secondary) d.swap();
                    d.showPanel("context");
                  }}
                >
                  <Icon name="gauge" />
                  {t("Run details", "运行详情")}
                </button>
              )}
              {state.archived && !state.shared && (
                <button
                  onClick={async () => {
                    await changeSession(user, state, { action: "reopen" });
                    void d.jump(state.sid);
                  }}
                >
                  {t("Reopen", "取消归档")}
                </button>
              )}
            </div>
          </div>
        ) : (
          <Composer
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
            {!connected && (
              <div className="banner small">
                {t("Connecting…", "正在连接…")}
                <button onClick={c.refresh}>
                  {t("Reconnect", "重新连接")}
                </button>
              </div>
            )}
            {c.unsent.map((item, i) => (
              <details className="banner" key={i}>
                <summary>{t("Unsent message", "未发送消息")}</summary>
                <pre>{typeof item === "string" ? item : item.value}</pre>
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
                  {t("Restore", "恢复")}
                </button>
              </details>
            ))}
            {notice && (
              <div role="alert" className="banner small">
                {notice.recovered
                  ? t(
                      "Message not sent. Your draft was kept.",
                      "消息未发送，已保留草稿。",
                    )
                  : notice.grokRefused
                    ? t(
                        "Check the original Grok service and model.",
                        "请核对原 Grok 服务与模型。",
                      )
                    : errorHint(notice.code, t) ||
                      (notice.refused || notice.conflict
                        ? t("Request refused.", "请求被拒绝。")
                        : t(
                            "Outcome unknown. Check the receipt before retrying.",
                            "结果未知，重试前请核对回执。",
                          ))}
                {notice.target && (
                  <button onClick={() => c.checkReceipt("status")}>
                    {t("Check receipt", "核对回执")}
                  </button>
                )}
                <Tool
                  icon="x"
                  label={t("Dismiss", "关闭提示")}
                  onClick={c.dismiss}
                />
              </div>
            )}
            {submitted && !submitted.turnId && !c.pending && (
              <div className="banner">
                {t("Delivery unknown", "投递结果未知")}
                <button onClick={() => c.checkReceipt("draft")}>
                  {t("Check receipt", "核对回执")}
                </button>
              </div>
            )}
            {blocked && (
              <div role="alert" className="banner small">
                {legacy
                  ? t(
                      "RPi service unverified. Older sessions may lack a service address. Verify the original API and address with the host administrator.",
                      "无法核实 RPi 服务。旧会话可能未记录服务地址，请管理员核对原 API 和地址。",
                    )
                  : report.missing
                    ? t(
                        "Cannot verify the workspace. Check --project-root on the server.",
                        "无法核实工作区。请检查服务启动时的 --project-root 是否指向原项目根目录。",
                      )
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
                  {t("Check again", "重新检查")}
                </button>
              </div>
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
    <section className="decision">
      <strong>{t("Outcome unknown", "执行结果未知")}</strong>
      <p>
        {t(
          "New turns are paused. Inspect the history and workspace before deciding whether to end tracking.",
          "已暂停新轮次。请先检查历史和工作区，再决定是否结束跟踪。",
        )}
      </p>
      {attempt && (
        <button
          className="border"
          disabled={!enabled}
          onClick={() => open(true)}
        >
          {t("Review unknown attempt", "核对未知尝试")}
        </button>
      )}
      {attempt && review && (
        <Popup
          title={t("Review unknown attempt", "核对未知尝试")}
          close={close}
        >
          <p>
            {t(
              "This operation may already have run. Closing ends tracking without claiming success or sending again.",
              "此操作可能已经执行。关闭只结束跟踪，不标记成功，也不重发。",
            )}
          </p>
          <dl>
            {[
              [t("Server", "服务"), location.host],
              [t("Session", "会话"), state.sid],
              [t("Binding", "绑定"), state.bindingId],
              [t("Turn", "轮次"), state.active?.turnId],
              [t("Operation", "操作"), attempt.operation],
              [t("Attempt", "尝试"), attempt.attemptId],
              [t("Revision", "版本"), state.revision],
            ].map(([key, value]) => (
              <div key={key}>
                <dt>{key}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
          <strong>
            {t("Last confirmed events through", "最近确认至事件")} #
            {state.through}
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
              ? t(
                  "The main turn remains frozen for separate review.",
                  "主轮次保持冻结，须单独核对。",
                )
              : t(
                  "This closes the current turn. Blocked entries stay blocked.",
                  "将关闭当前轮次。队列中受阻的消息仍保持阻塞。",
                )}
          </p>
          <label>
            <input
              type="checkbox"
              checked={accepted}
              onChange={(e) => accept(e.target.checked)}
            />
            {t(
              "I checked the evidence and accept the risk of an unknown outcome.",
              "我已核对证据并接受结果未知的风险。",
            )}
          </label>
          <div className="actions">
            <button onClick={close}>{t("Go back", "返回")}</button>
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
              {t("Close without retry", "关闭跟踪且不重试")}
            </button>
          </div>
        </Popup>
      )}
    </section>
  );
}

function Requests({ c, grants }: { c: Conversation; grants: Grants }) {
  const t = useText(),
    { approval, input, detail, canAllow } = c.state.controls;
  function risk() {
    const agent = c.state.native?.provider;
    const action = detail ?? "";
    if (!canAllow)
      return t(
        "Only denial is available for this request.",
        "此请求只能拒绝。",
      );
    if (agent === "claude") {
      if (/^Claude Code · Web(?:Search|Fetch) · /u.test(action))
        return t(
          "The request below goes to an external service.",
          "下方请求将发送到外部服务。",
        );
      if (action.startsWith("Claude Code · ReportFindings · "))
        return t(
          "The requesting model will receive this report.",
          "发起请求的模型将收到这份报告。",
        );
      if (action.startsWith("Claude Code · ScheduleWakeup · "))
        return t(
          "One scheduled follow-up will incur additional model usage.",
          "本轮将安排一次后续请求，产生额外模型用量。",
        );
    }
    if (
      (agent === "rpi" || agent === "pi") &&
      action.includes("\nHost access · ")
    )
      return t(
        "Host commands may access other files and the network.",
        "主机命令可能访问其他文件和网络。",
      );
    if (
      (agent === "claude" && action.startsWith("Claude Code · Read\n")) ||
      (agent === "rpi" && action.startsWith("RPi · read\n")) ||
      (agent === "pi" && action.split("\n")[1]?.startsWith("Read "))
    )
      return t(
        "The requesting model will receive the file contents.",
        "请求读取的文件内容将发送给该模型。",
      );
    return t(
      "This operation can expose files or change the workspace.",
      "此操作可能读取文件或更改工作区。",
    );
  }
  const [later, defer] = useState<string>();
  const turn = c.state.active?.turnId;
  const answer = c.saved.answer;
  useEffect(() => {
    if (answer && (answer.id !== input?.id || answer.turnId !== turn))
      delete c.saved.answer;
  }, [turn, input?.id]);
  if (c.state.archived) return null;
  return (
    <>
      {approval && later === approval && (
        <button onClick={() => defer(undefined)}>
          {t("Review approval", "继续审批")}
        </button>
      )}
      {approval && later !== approval && (
        <div className="card decision" data-request={approval}>
          <div className="row strong">
            <Icon name="shield" c="accent" />
            {t("Approval required", "需要审批")} {spacer}
            <button onClick={() => defer(approval)}>
              {t("Later", "稍后处理")}
            </button>
          </div>
          <p className="small">
            {c.state.native?.host} · {c.state.native?.root} ·{" "}
            {c.state.active?.turnModel ?? c.state.native?.model}
            <br />
            {c.state.active?.source}
          </p>
          <p className="small">{risk()}</p>
          <div className="cmdPreview">
            <Icon name="terminal" />
            <code style={{ whiteSpace: "pre-wrap" }}>
              {printable(detail ?? "")}
            </code>
          </div>
          <div className="cluster decide">
            {c.permission !== "ask" && (
              <button
                className="border"
                onClick={() => c.changePermission("ask")}
              >
                {t("Switch to Ask when needed", "切回需要时询问")}
              </button>
            )}
            {canAllow && c.permission === "ask" && (
              <button
                className="primary"
                disabled={!c.mayRespond}
                onClick={() =>
                  c.submit({
                    type: "approval.respond",
                    payload: { approvalId: approval, decision: "allow" },
                  })
                }
              >
                {t("Allow once", "允许一次")}
              </button>
            )}
            {canAllow &&
              c.permission === "ask" &&
              grants.current?.pending === approval &&
              grants.current.enabled &&
              !grants.current.workspace && (
                <button
                  className="border"
                  disabled={!grants.live}
                  onClick={() => grants.change("file")}
                >
                  {t(
                    "Allow this file for this session",
                    "允许当前会话读取此文件",
                  )}
                </button>
              )}
            <button
              className="mute"
              disabled={!c.mayRespond}
              onClick={() =>
                c.submit({
                  type: "approval.respond",
                  payload: { approvalId: approval, decision: "deny" },
                })
              }
            >
              {t("Deny", "拒绝")}
            </button>
          </div>
        </div>
      )}
      {input && later === input.id && (
        <button onClick={() => defer(undefined)}>
          {t("Resume reply", "继续回答")}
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
  permission: Permission;
  changePermission: (v: Permission) => void;
  preparing?: boolean;
  selectedProfile?: ModelChoice["profile"] | undefined;
  live?: Availability;
  grants?: Grants;
  files: Selection[];
  attach: (files: Selection[]) => void;
  c?: Conversation;
  blank: boolean;
  provider: Provider;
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
function Composer({
  permission,
  changePermission,
  preparing = false,
  selectedProfile,
  live,
  grants,
  files,
  attach,
  c,
  blank,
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
  const look = useLook(),
    device = useRef<HTMLInputElement>(null);
  const [matches, results] = useState<string[]>([]),
    [cursor, move] = useState(0),
    [skip, ignore] = useState(""),
    [ime, composing] = useState(false);
  const path = /(?:^|\s)@([^\s]*)$/.exec(draft)?.[1];
  const slash = /(?:^|\s)\/([a-z]*)$/.exec(draft)?.[1];
  const shortcuts = [
    ["status", "list", t("View session capabilities", "查看会话能力")],
    ["model", "spark", t("Switch session model", "切换会话模型")],
    ["effort", "gauge", t("Change thinking level", "调整思考强度")],
    ["turn", "clock", t("This turn only", "仅本轮参数")],
    [
      "permissions",
      "shield",
      t("Session permissions and approvals", "会话权限与审批"),
    ],
    ["thinking", "spark", t("Choose thinking display", "选择思考显示方式")],
    ["context", "gauge", t("View run details", "查看运行详情")],
    ["review", "diff", t("Review workspace", "审阅工作区")],
    ["files", "folder", t("Add project reference", "添加项目引用")],
    ["new", "edit", t("New session in this project", "同项目新建会话")],
  ] as const;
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
    ["tools.read", t("Read files", "读取文件")],
    ["tools.write", t("Modify files", "修改文件")],
    ["tools.shell", t("Run commands", "运行命令")],
    ["session.tree", t("Session tree", "会话树")],
    ["session.stats", t("Session statistics", "会话统计")],
    ["permission.mode", t("Permission mode", "权限模式")],
    ["session.compact.start", t("Compact context", "压缩上下文")],
    ["agent.delegate", t("Delegate a task", "委派任务")],
    ["output.structured", t("Structured output", "结构化输出")],
    ["thinking.level.cycle", t("Thinking level", "思考强度")],
    ["read", t("Read files", "读取文件")],
    ["edit", t("Modify files", "修改文件")],
    ["bash", t("Run commands", "运行命令")],
  ]);
  const features =
    open?.name === "caps"
      ? [
          ...Array.from(live?.report?.features ?? [], ([name, state]) => ({
            name,
            label: descriptions.get(name) ?? name,
            note:
              state.effective === "available"
                ? t("Available", "可用")
                : state.effective === "unknown"
                  ? t("Not reported", "未报告")
                  : t("Unavailable", "不可用"),
            visible: state.effective === "available",
          })),
          ...(live?.report?.observed ?? []).map((name) => ({
            name,
            label: descriptions.get(name) ?? name,
            note: t("Observed in this session", "本会话已使用"),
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
    ime || draft === skip
      ? []
      : slash !== undefined
        ? commands
        : path !== undefined
          ? matches
          : [];
  const accepts = ["codex", "pi", "rpi", "claude"].includes(provider);
  useEffect(() => {
    if (!project || branch) return;
    const ctl = new AbortController();
    void treeStatus(
      { user, project: project.id, workspace: project.workspaceId },
      ctl.signal,
    )
      .then((res) => {
        if (res.branch && !ctl.signal.aborted)
          d.named((old) => new Map(old).set(project.workspaceId, res.branch!));
      })
      .catch(() => {});
    return () => ctl.abort();
  }, [project?.workspaceId]);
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
  function cite(file: Selection) {
    if (!accepts) {
      toast(
        t("This agent cannot receive references.", "当前 Agent 不支持引用。"),
      );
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
      toast(t("Attachment limit reached.", "已达到附件上限。"));
      return;
    }
    if (d.narrow) d.inspect(undefined);
    input.current?.focus();
  }
  async function choosePath(item: string, mention: boolean) {
    if (preparing) return;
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
      cite(file);
      if (mention && activeSelection.current.draft === draft)
        edit(draft.slice(0, draft.lastIndexOf("@")));
    } catch {
      toast(t("Unable to cite file", "无法引用文件"));
    } finally {
      count((n) => n - 1);
    }
  }
  async function pick(item: string, shortcut = false) {
    if (!shortcut && slash === undefined) return choosePath(item, true);
    const prefix = shortcut ? draft : draft.slice(0, draft.lastIndexOf("/"));
    edit(prefix);
    ignore("");
    switch (item) {
      case "turn":
        if (c?.state.native && accepts && project) only(true);
        else toast(t("Turn settings unavailable", "当前会话不支持本轮参数"));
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
        edit(prefix + (prefix && !/\s$/.test(prefix) ? " " : "") + "@");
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
        edit(prefix + "/" + item);
        ignore(prefix + "/" + item);
        break;
      case "export":
        if (c)
          void downloadBranch(
            user,
            c.state,
            "jsonl",
            new AbortController().signal,
          ).catch(() => toast(t("Export unavailable", "无法导出")));
        break;
      default:
        if (provider === "claude" && inspections.some((i) => i.name === item)) {
          live?.inspect(item);
          d.inspect("context");
        } else edit(prefix + "/" + item + " ");
    }
  }
  const [once, only] = useState(false);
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
      toast(t("Unable to verify the upload receipt.", "无法核实上传回执。"));
    } finally {
      count((n) => n - 1);
    }
  }
  const [confirmGrant, reviewGrant] = useState<Grants["current"]>();
  const planning =
    (provider === "grok" || provider === "agy") &&
    (!c || !!live?.has("permission.mode"));
  const restricted = permission !== "ask";
  const granted = !!(grants?.current?.workspace || grants?.current?.file);
  const mode =
    permission === "view"
      ? t("Read only", "只读")
      : permission === "plan"
        ? t("Plan", "规划模式")
        : grants?.enabled &&
            (!grants.current || grants.failed || grants.uncertain)
          ? t("Check permissions", "核实权限")
          : grants?.current?.workspace
            ? t("No approval for reads", "读取免审批")
            : grants?.current?.file
              ? t("1 file allowed", "已授权 1 项")
              : t("Ask when needed", "需要时询问");
  const active = c?.state.active,
    controls = c?.state.controls;
  const percent = c?.display?.items.find(
    (i) => i.key === "context.percent",
  )?.value;
  const branch = project && d.branch.get(project.workspaceId);
  useLayoutEffect(() => {
    const el = input.current;
    if (el) {
      el.style.height = "0px";
      el.style.height = el.scrollHeight + "px";
    }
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
  async function addFiles(raw: File[]) {
    if (!accepts || provider === "claude" || !raw.length) {
      toast(t("Unsupported attachment", "不支持此附件"));
      return;
    }
    if (preparing) return;
    count((n) => n + 1);
    try {
      const next = await addDevice([], raw);
      updateFiles([...activeSelection.current.files, ...next]);
    } catch {
      toast(
        t(
          "Choose small text files or PNG images.",
          "请选择较小的文本文件或 PNG 图片。",
        ),
      );
    } finally {
      count((n) => n - 1);
    }
  }
  const [stopping, stop] = useState<string>();
  useLayoutEffect(() => {
    const id = c?.state.sid ?? "";
    d.actions.set(id, {
      run: (item) => void pick(item, true),
      turn: !!c?.state.native && !!project && accepts,
    });
    return () => {
      d.actions.delete(id);
    };
  });
  const delivery = c?.saved.data.composition.delivery;
  const label =
    delivery?.type === "turn.steer"
      ? t("Send steering message", "发送引导消息")
      : delivery?.type === "turn.follow_up"
        ? t("Send follow-up", "发送补充消息")
        : active
          ? t("Queue message", "排队发送")
          : t("Send message", "发送消息");
  return (
    <section className="compose paper">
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
          {t(
            "The delegated task runs in this workspace and may use additional model quota. Only the task after /subagent will be delegated.",
            "子任务将在当前工作区运行，可能消耗额外模型额度。仅委派 /subagent 后的任务。",
          )}
        </div>
      )}
      {children}
      {restricted && (
        <div className="banner small">
          {permission === "view"
            ? t(
                "View only in this tab. Sending and approving are paused. Existing work continues.",
                "当前标签页仅供查看，不发送消息或同意审批。已启动的任务仍会继续。",
              )
            : !planning
              ? t(
                  "Planning is unavailable for this agent. Nothing will be sent.",
                  "此 Agent 不支持原生规划模式，不会发送。",
                )
              : t(
                  "Each plain text message requests native planning. Host permissions still apply.",
                  "每条纯文本消息均请求原生规划模式，实际权限遵循主机策略。",
                )}
          <button onClick={() => changePermission("ask")}>
            {t("Switch to Ask when needed", "切回需要时询问")}
          </button>
        </div>
      )}
      {live?.report?.grokPlan && (
        <div className="banner">
          {t(
            "Grok plan active. Start a separate session for edits.",
            "Grok 规划模式已启用。要编辑文件，请新建会话。",
          )}
        </div>
      )}
      {stopping && active?.turnId === stopping && c && (
        <Popup
          title={t("Stop this turn?", "停止本轮运行？")}
          close={() => stop(undefined)}
        >
          <p>
            {c.state.profile} · {active.turnModel ?? model} ·{" "}
            {c.state.native?.root}
          </p>
          <p>
            {t(
              "Stopping does not undo completed operations. Your draft will remain.",
              "停止不会撤销已执行的操作，草稿会保留。",
            )}
          </p>
          <div className="actions">
            <button onClick={() => stop(undefined)}>
              {t("Go back", "返回")}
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
              {t("Confirm stop", "确认停止")}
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
            : t(
                "Original turn unavailable. Clear delivery mode",
                "原轮次不可用，清除投递方式",
              )}{" "}
          <Icon name="x" />
        </button>
      )}
      <div className="queue">
        {controls?.queue.map((q, i) => (
          <div className="row" key={q.entryId}>
            <small>
              {t("Queued ", "排队 ")}
              {i + 1}
            </small>
            <span className="cut grow">{q.text ?? q.state}</span>
            <Tool
              icon="edit"
              label={t("Edit queued message", "编辑排队消息")}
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
              label={t("Cancel queued message", "取消排队")}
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
      <div
        className="box"
        onDragOver={(e) => {
          if (e.dataTransfer.types.includes("Files")) e.preventDefault();
        }}
        onDrop={(e) => {
          if (e.dataTransfer.files.length) {
            e.preventDefault();
            void addFiles([...e.dataTransfer.files]);
          }
        }}
        onPaste={(e) => {
          if (e.clipboardData.files.length) {
            e.preventDefault();
            void addFiles([...e.clipboardData.files]);
          }
        }}
      >
        {once && c?.state.native && project && (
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
            <button className="pill accent" onClick={() => only(true)}>
              <Icon name="clock" />
              {t("This turn only", "仅本轮")} · {model} · {level(effort, t)}
            </button>
            <Tool
              icon="x"
              label={t("Cancel turn settings", "取消本轮设置")}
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
                {t("Check upload receipt", "核对上传回执")} · {file.name}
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
        {options.length > 0 && (
          <div className="float suggestions">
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
                        provider === "codex" ? live?.has : undefined,
                        provider,
                      ))
                }
                active={cursor === i}
                onClick={() => pick(v)}
              />
            ))}
          </div>
        )}
        <textarea
          onCompositionStart={() => composing(true)}
          onCompositionEnd={() => composing(false)}
          aria-label={t("Message", "给 " + agentNames[provider] + " 的消息")}
          ref={input}
          rows={1}
          placeholder={
            active
              ? t("Keep typing, send to queue…", "继续输入，发送后排队…")
              : blank
                ? t(
                    "Describe your task, @ for files, / for commands",
                    "描述你的任务，@ 引用文件，/ 查看命令",
                  )
                : t(
                    "Follow up, @ for files, / for commands",
                    "继续追问，输入 @ 引用文件，/ 查看命令",
                  )
          }
          value={draft}
          onChange={(e) => {
            edit(e.target.value);
            ignore("");
            move(0);
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.keyCode === 229 || ime) return;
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
              if (e.key === "Enter" || e.key === "Tab") {
                e.preventDefault();
                void pick(options[cursor] ?? options[0]!);
                return;
              }
            }
            const mod = e.ctrlKey || e.metaKey;
            if (
              e.key === "Enter" &&
              !e.shiftKey &&
              (look.value.enter || mod || e.altKey)
            ) {
              e.preventDefault();
              if (!disabled && !selecting)
                send((look.value.enter && mod) || e.altKey);
            }
          }}
        />
        <div className="row bar">
          <Tool
            icon="plus"
            label={t("Attach or reference", "添加附件或引用")}
            onClick={menu("attach")}
          />
          {project && (
            <ModelButtons
              trigger={openModels}
              {...{ user, project, model, provider, effort, selectedProfile }}
              select={select}
              existing={!!c}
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
                  {t("Steer", "引导")}
                </button>
              )}
              {controls?.followUp && !restricted && (
                <button
                  className="mute small"
                  disabled={!c?.ready}
                  onClick={() => deliver("turn.follow_up")}
                >
                  {t("Follow up", "补充")}
                </button>
              )}
              <Tool
                icon="stop"
                c="send stop"
                label={t("Stop run", "停止运行")}
                disabled={!c?.ready}
                onClick={() => stop(active.turnId)}
              />
            </>
          )}
          <button
            className="send"
            aria-label={label}
            data-hint={label}
            disabled={
              disabled ||
              !!selecting ||
              !draft.trim() ||
              permission === "view" ||
              (permission === "plan" &&
                (!planning || !!active || !!files.length))
            }
            onClick={() => send(false)}
          >
            <Icon name={active ? "list" : "up"} />
          </button>
        </div>
      </div>
      <div className="row meta">
        <button
          aria-label={t("Branches and worktrees", "分支与工作树")}
          onClick={project ? menu("branches") : () => showPanel("trees")}
        >
          <Icon name="branch" />
          <span className="cut">{branch ?? t("Workspace", "工作区")}</span>
          {down}
        </button>
        <button
          aria-label={t("Session permissions", "会话权限")}
          onClick={menu("mode")}
        >
          <Icon name="shield" />
          <span>{mode}</span>
          {down}
        </button>
        <button className="thinkPref" onClick={menu("thinking")}>
          <Icon name="spark" />
          {t("Thinking display", "思考显示")}
          {down}
        </button>
        {spacer}
        <button
          className="runDetails"
          aria-label={t("Run details and context", "运行详情与上下文用量")}
          onClick={() => showPanel("context")}
        >
          <span
            className="meter"
            style={{ "--used": (percent ?? 0) + "%" } as React.CSSProperties}
          />
          {percent == null ? (blank ? "0%" : "—") : Math.round(percent) + "%"}
          <span className="detailText">{t("Run details", "运行详情")}</span>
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
                ? t("Review attachments and references", "核对附件与引用")
                : open.name === "caps"
                  ? t("Session capabilities", "会话能力")
                  : open.name === "attach"
                    ? t("Attach", "添加附件")
                    : open.name === "thinking"
                      ? t("Thinking display", "思考显示")
                      : t("Session permissions", "会话权限")
            }
            anchor={open.anchor}
            width={open.name === "mode" ? 336 : 286}
            close={close}
            kind={["caps", "refs"].includes(open.name) ? "modal" : "menu"}
            restore={input.current}
          >
            {open.name === "thinking" ? (
              <>
                <Section>{t("Thinking display", "思考显示")}</Section>
                <ThinkingChoices />
              </>
            ) : open.name === "attach" ? (
              <>
                <Option
                  icon="clock"
                  label={t("This turn only", "仅本轮参数")}
                  detail={t("Reset after sending", "发送后自动恢复")}
                  disabled={!c?.state.native || !accepts || !project}
                  onClick={() => {
                    close();
                    only(true);
                  }}
                />
                <Option
                  icon="list"
                  label={t("Session capabilities and tools", "会话能力与工具")}
                  onClick={() => {
                    filterCap("");
                    set({ ...open, name: "caps" });
                  }}
                />
                <Option
                  icon="pass"
                  label={t(
                    "Review attachments and references",
                    "核对附件与引用",
                  )}
                  detail={files.length + t(" items", " 项")}
                  onClick={() => set({ ...open, name: "refs" })}
                />
                <Option
                  icon="attach"
                  label={t("Attach local files", "添加本机附件")}
                  detail={t("Choose from this device", "从当前设备选择")}
                  disabled={!accepts || provider === "claude"}
                  onClick={() => {
                    close();
                    device.current?.click();
                  }}
                />
                <Option
                  icon="file"
                  label={t("Reference a project file", "引用项目文件")}
                  detail={t("Type @ to choose", "输入 @ 选择")}
                  disabled={!accepts}
                  onClick={() => suggest("@")}
                />
                <Option
                  icon="terminal"
                  label={t("View commands", "查看命令")}
                  detail={t("Type / to choose", "输入 / 选择")}
                  onClick={() => suggest("/")}
                />
              </>
            ) : open.name === "refs" ? (
              <>
                <p>
                  {t(
                    "Check the files before sending. No files will be sent now.",
                    "发送前核对文件。此处不会发送文件。",
                  )}
                </p>
                <p className="small">
                  {location.origin} · {c?.state.native?.host ?? project?.name} ·{" "}
                  {c?.state.sid ?? t("New session", "新会话")} ·{" "}
                  {agentNames[provider]} · {model}
                </p>
                {!files.length && (
                  <p className="mute">{t("No references", "暂无附件与引用")}</p>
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
                        ? t("Device", "本机") +
                          " · " +
                          (file.upload === "unknown"
                            ? t("Verify receipt", "待核实")
                            : file.upload
                              ? t("Uploaded", "已上传")
                              : t("Not uploaded", "未上传"))
                        : t("Project", "项目")}
                      {" · "}
                      {file.size} B · SHA-256 {file.sha256}
                      {"version" in file && (
                        <>
                          {" "}
                          · {t("Version", "版本")} {file.version}
                        </>
                      )}
                    </small>
                    <Tool
                      icon="x"
                      label={t("Remove", "移除")}
                      onClick={() => removeFile(i)}
                    />
                  </div>
                ))}
              </>
            ) : open.name === "caps" ? (
              <>
                <div className="row">
                  <Glyph provider={provider} />
                  <strong>{agentNames[provider]}</strong>
                  <small>{model}</small>
                  {spacer}
                  {live?.report?.status === "ready" && (
                    <span className="row green small">
                      <i className="dot" />
                      {t("Ready", "就绪")}
                    </span>
                  )}
                </div>
                <p className="info mt">
                  {c?.state.profile ?? t("Default profile", "默认配置")} ·{" "}
                  {location.host} ·{" "}
                  {live?.report?.state ?? t("Not connected", "尚未连接")}
                </p>
                <input
                  className="field"
                  id="findCap"
                  placeholder={t(
                    "Search capabilities, commands and tools",
                    "搜索能力、命令和工具",
                  )}
                  aria-label={t("Search capabilities", "搜索能力")}
                  value={findCap}
                  onChange={(e) => filterCap(e.target.value)}
                />
                <div id="matches">
                  {!!matched.length && (
                    <Section>
                      {t("Workspace shortcuts", "工作台快捷操作")}
                    </Section>
                  )}
                  {matched.map(([name, icon, label]) => (
                    <Option
                      key={name}
                      label={"/" + name}
                      detail={label}
                      icon={icon}
                      tail={more}
                      disabled={name === "turn" && (!c || !accepts)}
                      onClick={() => {
                        close();
                        void pick(name, true);
                      }}
                    />
                  ))}
                  {!!features.length && (
                    <Section>
                      {t("Capabilities and tools", "能力说明与工具")}
                    </Section>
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
                      {t(
                        "No matches. Try another keyword.",
                        "没有匹配项，请换个关键词。",
                      )}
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
                    {t("Recheck", "重新检查")}
                  </button>
                  <button className="neutral" onClick={close}>
                    {t("Done", "完成")}
                  </button>
                </div>
              </>
            ) : (
              <>
                <Section>
                  {t("Session permissions", "会话权限")} ·{" "}
                  {c
                    ? (d.entries.find((e) => e.session.id === c.state.sid)
                        ?.title ?? c.state.sid)
                    : t("New session", "新会话")}
                </Section>
                <Option
                  icon="shield"
                  active={!restricted && !granted}
                  tail={tick(!restricted && !granted)}
                  label={t("Ask when needed", "需要时询问")}
                  detail={t(
                    "Ask for each operation requiring approval.",
                    "遇到需审批的操作时逐次询问",
                  )}
                  onClick={() => {
                    close();
                    changePermission("ask");
                    if (grants?.current?.workspace || grants?.current?.file)
                      void grants.change("ask");
                  }}
                />
                <Option
                  icon="file"
                  label={t("Read only", "只读")}
                  detail={
                    granted
                      ? t("Revoke read access first", "请先撤销读取授权")
                      : t(
                          "View only in this tab. Pause sends and approvals.",
                          "本标签页仅供查看，暂停发送和同意审批",
                        )
                  }
                  active={permission === "view"}
                  tail={tick(permission === "view")}
                  disabled={granted || !!preparing}
                  onClick={() => {
                    changePermission("view");
                    close();
                  }}
                />
                <Option
                  icon="list"
                  label={t("Plan", "规划模式")}
                  detail={
                    planning
                      ? t(
                          "Request native planning for each message",
                          "每轮请求原生规划模式",
                        )
                      : t("Unavailable for this agent", "此 Agent 暂不支持")
                  }
                  active={permission === "plan"}
                  tail={tick(permission === "plan")}
                  disabled={!planning || granted || !!preparing}
                  onClick={() => {
                    changePermission("plan");
                    close();
                  }}
                />
                {grants?.enabled && (
                  <>
                    {granted && (
                      <Option
                        icon="x"
                        label={t("Revoke this grant", "撤销这条授权")}
                        detail={
                          grants.current?.file ??
                          t("Workspace reads", "工作区读取")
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
                        label={t("Recheck permissions", "重新核对权限")}
                        onClick={() => {
                          close();
                          grants.retry();
                        }}
                      />
                    ) : (
                      <Option
                        icon="spark"
                        tail={tick(!!grants.current?.workspace)}
                        label={t(
                          "No approval for sandbox file reads",
                          "无审批 · 沙箱文件读取",
                        )}
                        disabled={
                          restricted ||
                          !grants.current?.enabled ||
                          !grants.live ||
                          grants.current.workspace
                        }
                        detail={t(
                          "This Pi session and login only",
                          "仅当前 Pi 会话及本次登录",
                        )}
                        onClick={() => {
                          close();
                          reviewGrant(grants.current);
                        }}
                      />
                    )}
                  </>
                )}
              </>
            )}
          </Popup>
        )
      )}
      {grants?.uncertain && (
        <div className="banner">
          {t(
            "Approval outcome unknown. Recheck permissions.",
            "授权结果未确认，请重新核对权限。",
          )}
        </div>
      )}
      {confirmGrant && (
        <Popup
          title={t("Allow sandbox file reads", "允许沙箱文件读取")}
          close={() => reviewGrant(undefined)}
        >
          <p>
            {c?.state.native?.host} · {c?.state.native?.root} ·{" "}
            {c?.state.native?.model}
          </p>
          <div className="banner">
            {t(
              "Future Pi reads in this login and session can share project data with the model. This replaces any previous path. Pending requests remain separate.",
              "当前登录和会话中，后续 Pi 读取可能向模型发送项目数据。此授权会替换已有路径，待处理请求仍需单独决定。",
            )}
          </div>
          <div className="actions">
            <button onClick={() => reviewGrant(undefined)}>
              {t("Cancel", "取消")}
            </button>
            <button
              className="primary"
              disabled={!grants?.live || grants.current !== confirmGrant}
              onClick={() => {
                reviewGrant(undefined);
                void grants?.change("workspace");
              }}
            >
              {t("Allow for this session", "允许当前会话")}
            </button>
          </div>
        </Popup>
      )}
      {queued && (
        <Popup
          close={() => change(undefined)}
          title={t("Edit queued message", "编辑排队消息")}
        >
          <textarea
            className="field"
            aria-label={t("Replacement text", "替换全文")}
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
            {t("Save", "保存")}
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
  const models =
    list?.value?.models.filter(
      (m) =>
        m.id === target.model ||
        target.provider === "codex" ||
        (["rpi", "pi"].includes(target.provider) &&
          m.id.split("/")[0] === target.model.split("/")[0] &&
          live?.report?.turnCycle?.some((v) => v.id === m.id)),
    ) ?? [];
  const selected = models.find((m) => m.id === name);
  const efforts =
    selected?.efforts.filter(
      (v) =>
        name === target.model ||
        target.provider === "codex" ||
        live?.report?.turnCycle?.some(
          (m) => m.id === name && m.efforts.includes(v),
        ),
    ) ?? [];
  const value = efforts.includes(strength) ? strength : efforts[0];
  return (
    <Popup
      title={t("This turn only", "仅本轮生效")}
      close={close}
      restore={restore}
    >
      <p className="row">
        <Glyph provider={target.provider} tiny />
        {agentNames[target.provider]} ·{" "}
        {t(
          "Session settings resume after your next message.",
          "下一条消息发送后，自动恢复会话设置。",
        )}
      </p>
      <div className="pref">
        <div className="grow">
          <b>{t("Turn model", "本轮模型")}</b>
          <p>
            {t("Session default", "会话默认")} ·{" "}
            {defaults?.modelForTurn ?? target.model}
          </p>
        </div>
        <select
          id="onceModel"
          aria-label={t("Turn model", "本轮模型")}
          aria-busy={!list}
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
              {name}
            </option>
          )}
          {models.map((m) => (
            <option key={m.id}>{m.id}</option>
          ))}
        </select>
      </div>
      <div className="pref">
        <div className="grow">
          <b>{t("Thinking level", "思考强度")}</b>
          <p>
            {t("Session default", "会话默认")} ·{" "}
            {level(defaults?.effort ?? target.effort, t)}
          </p>
        </div>
        <select
          id="onceEffort"
          aria-label={t("Turn thinking level", "本轮思考强度")}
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
      {list && !value && (
        <p className="banner">
          {t("Check model availability.", "请核对模型是否可用。")}
        </p>
      )}
      <div className="actions">
        <button onClick={() => apply()}>
          {t("Restore defaults", "恢复默认")}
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
          {t("Apply to next message", "应用到下一条")}
        </button>
      </div>
    </Popup>
  );
}
