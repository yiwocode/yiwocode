import { PermissionMenu } from "./ReadGrants";
import { ModelPicker, ThinkingModes, type Model } from "./ModelPicker";
import { Icon } from "./Workbench";
import { downloadBranch } from "./branchExport";
import {
  commandHint,
  jsonHint,
  reviewUnavailable,
  fetchUnavailable,
} from "./commandHint";
import {
  turn,
  choices,
  textOnlyCommand,
  codexCommands,
  codexArgument,
  piCommands,
  piPart,
} from "./structured";
import { matchesResource } from "./promptResource";
import { describeCommand } from "./commandCopy";
import { inspections } from "./claudeSession";
import { CapabilityDetails, reason, type Availability } from "./Capabilities";
import { delegation, resolveSlash, slashQuery, type SlashEntry } from "./slash";
import { useTurnControl } from "./useTurnControl";
import { EnterSends } from "./Preferences";
import {
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import {
  available,
  content,
  fitsCommand,
  plainMessage,
  type Action,
  type Delivery,
} from "./commands";
import { deliveryLabel, DeliveryPicker, QueuePanel } from "./NativeDelivery";
import { ContextPicker } from "./ContextPicker";
import { printable } from "./Markdown";
import { Modal } from "./Navigator";
import type { SessionDraft } from "./drafts";
import { viewers } from "./history";
import { agentNames, type Target } from "./native";
import { create, type Snapshot } from "./sessions";
import {
  capabilities,
  addDevice,
  cleanup,
  emptyInputs,
  referenceLabel,
  deviceBytes,
  lookup,
  fitsTurn,
  prepareTurn,
  type Audience,
  type Device,
  type TurnInputs,
} from "./turnInputs";

const compactHint = Symbol();
const piStatusHint = Symbol();

export type BranchPreview = {
  generation: string;
  name: "fork" | "clear" | "clone";
  position?: number;
  source: "palette" | "draft";
};
type Props = {
  title: string;
  availability: Availability;
  branches: BranchPreview["name"][];
  fork: BranchPreview | undefined;
  details: boolean | string;
  inspect: (value: boolean | string) => void;
  previewFork: (request: BranchPreview | undefined) => void;
  queueNotice: ReactNode;
  onModelRepair: (() => void) | undefined;
  transferPicker: import("./Handoff").TransferPicker;
  user: Identity;
  t: Copy;
  state: Snapshot;
  project: Target | undefined;
  target: NonNullable<Snapshot["native"]>;
  composer: RefObject<HTMLTextAreaElement | null>;
  edit: (draft: string) => void;
  saved: SessionDraft;
  submit: (action: Action) => void;
  ready: boolean;
  blocked: boolean;
  workState: { busy: boolean; wait: (value: boolean) => void };
  children: ReactNode;
};

export function NativeComposer({
  availability,
  branches,
  fork,
  previewFork,
  details,
  inspect,
  title,
  queueNotice,
  onModelRepair,
  transferPicker,
  user,
  t,
  state,
  project,
  target,
  composer,
  edit,
  saved,
  submit,
  ready,
  blocked,
  workState,
  children,
}: Props) {
  const { sid, active, archived, shared } = state;
  const readOnly = shared || archived;
  const frozen =
    (target.provider === "acp" ||
      target.provider === "claude" ||
      target.provider === "grok" ||
      target.provider === "agy" ||
      target.provider === "pi") &&
    active?.state === "unknown";
  const agent = agentNames[target.provider];
  const piFamily = target.provider === "pi" || target.provider === "rpi";
  const legacyService =
    target.provider === "rpi" &&
    state.profileRevision === 1 &&
    availability.report?.status === "unsupported";
  const needsCheck =
    !readOnly && !active && (availability.missing || legacyService);
  const grokDraftOnly =
    target.provider === "grok" &&
    !active &&
    state.through > 0 &&
    !availability.has("turn.start");
  const deviceFiles =
    target.provider === "codex" ||
    target.provider === "pi" ||
    (target.provider === "rpi" && availability.has("input.file"));
  const projectFiles =
    target.provider === "codex" ||
    ((target.provider === "claude" ||
      target.provider === "pi" ||
      target.provider === "rpi") &&
      availability.has("input.projectFile"));
  const {
    draft,
    inputs: explicit = emptyInputs,
    submitted,
    delivery,
  } = saved.data.composition;
  const [pickerChoice, pick] = useState<Delivery>();
  const [queueOpen, openQueue] = useState(false);
  const choice =
    !frozen && active && delivery && available(state, delivery)
      ? delivery
      : undefined;
  const action: Action | undefined =
    choice &&
    (choice.type === "queue.add"
      ? {
          type: choice.type,
          payload: { bindingId: state.bindingId, ...content(draft) },
        }
      : {
          type: choice.type,
          payload: { turnId: choice.turnId, ...content(draft) },
        });
  const [caret, move] = useState<number>();
  const [dismissed, dismiss] = useState<string>();
  const [selection, select] = useState<{ scope: string; index: number }>();
  const waitingForPi = !!submitted?.admitted && choice?.type === "queue.add";
  const choiceScope = JSON.stringify([
    state.bindingId,
    state.revision,
    availability.report?.generation,
    caret,
    draft,
  ]);
  const index = selection?.scope === choiceScope ? selection.index : -1;
  const highlight = (index: number) => select({ scope: choiceScope, index });
  const generation = availability.report?.generation ?? state.bindingId;
  const offered: SlashEntry[] = [
    { id: "status", source: "platform", name: "status", generation },
  ];
  if (target.provider === "rpi")
    offered.push({ id: "mcp", source: "platform", name: "mcp", generation });
  // An expired delivery still blocks Enter-to-send. It must not hide
  // the current idle actions when the user explicitly starts a new turn.
  const idle =
    ready &&
    !blocked &&
    !active &&
    !submitted &&
    !state.controls.blocksStart &&
    !workState.busy;
  if (idle) {
    if (availability.report?.claude)
      for (const { name, feature } of inspections) {
        if (
          name === "history" || name === "records"
            ? availability.report.claude.historyProbe
            : availability.has(feature)
        )
          offered.push({ id: name, name, source: "native", generation });
      }
    for (const name of branches)
      offered.push({ id: name, name, source: "native", generation });
    if (
      (target.provider === "agy" || target.provider === "grok") &&
      availability.has("permission.mode")
    )
      offered.push({ id: "mode", name: "mode", generation, source: "native" });
    if (
      (target.provider === "agy" || target.provider === "grok") &&
      availability.has("output.structured")
    )
      offered.push({ id: "json", name: "json", generation, source: "native" });
    if (target.provider === "grok" && availability.has("tools.select"))
      offered.push({
        id: "tools",
        name: "tools",
        generation,
        source: "native",
      });
    if (target.provider === "grok" && availability.has("prompt.append"))
      offered.push({
        id: "append",
        name: "append",
        generation,
        source: "native",
      });
    if (target.provider === "claude" && availability.report?.claude)
      for (const { name, feature, gate } of choices) {
        if (!availability.has(feature)) continue;
        const info = availability.report.claude;
        const visible =
          gate === "available" ||
          (gate === "title" && availability.has("session.metadata.update")) ||
          ((gate === "tagged" || gate === "untagged") &&
            info.listing?.kind === "history" &&
            info.listing.tagged === (gate === "tagged")) ||
          (gate === "guide" && info.projectGuide) ||
          (gate === "session" && info.sessionActions.includes(name)) ||
          (gate === "resumed" && info.resumed);
        if (visible)
          offered.push({ id: name, name, generation, source: "native" });
      }
    if (
      (target.provider === "claude" || piFamily) &&
      availability.has("reasoning")
    )
      offered.push({
        id: "effort",
        name: "effort",
        source: "native",
        generation,
      });
    if (target.provider === "codex" && availability.has("agent.delegate"))
      offered.push({
        id: "subagent",
        name: "subagent",
        source: "native",
        generation,
      });
    if (target.provider === "codex")
      for (const { name, feature } of codexCommands) {
        if (availability.has(feature) && !offered.some((e) => e.name === name))
          offered.push({ id: name, name, source: "native", generation });
      }
    if (piFamily) {
      for (const { name, feature, kind } of piCommands) {
        if (!availability.has(feature)) continue;
        if (kind === "cycle" && !availability.report?.turnCycle) continue;
        if (kind === "tree" && !availability.report?.tree) continue;
        if (
          kind === "resource" &&
          !availability.report?.resources?.some((r) => r.kind === name)
        )
          continue;
        offered.push({ id: name, name, source: "native", generation });
      }
    }
    if (
      (target.provider === "claude" ||
        target.provider === "codex" ||
        target.provider === "grok" ||
        piFamily) &&
      availability.has("session.compact.start")
    )
      offered.push({
        id: "compact",
        name: "compact",
        source: "native",
        generation,
      });
  }
  const typed =
    readOnly || dismissed === draft || caret === undefined
      ? undefined
      : slashQuery(draft, caret);
  const visible =
    typed === undefined ? [] : offered.filter((e) => e.name.startsWith(typed));
  const route = resolveSlash(draft, offered);
  const ordinary =
    (route.kind === "text" &&
      !(
        (target.provider === "acp" || target.provider === "grok") &&
        draft.trimStart().startsWith("!")
      )) ||
    (route.kind === "literal" && availability.report?.literal);
  const valid =
    action && ordinary && plainMessage(draft) && fitsCommand(state, action);
  // A binding-scoped default applies only to a new ordinary message.
  // Queues and native actions have their own immutable delivery contracts.
  const preference = saved.data.modelChoice;
  const currentChoice = explicit.effort ? explicit : preference;
  const inherited = ordinary && !active && !explicit.effort && preference;
  const inputs = inherited ? { ...explicit, ...inherited } : explicit;
  const { items } = inputs;
  const upload = items.some((p) => "key" in p && p.upload === null);
  const [audience, show] = useState<Audience>();
  const [retry, refresh] = useState(0);
  const [notice, warn] = useState<
    string | typeof compactHint | typeof piStatusHint
  >("");
  const stale = t(
    "Project file changed. Remove it and select it again.",
    "项目文件已更改，请移除后重新选择。",
  );
  useEffect(() => {
    warn((message) => (message === stale ? "" : message));
  }, [items, stale]);
  useEffect(() => {
    if (submitted?.compact || !draft) warn("");
    else if (draft.trim() !== "/compact")
      warn((current) => (current === compactHint ? "" : current));
  }, [submitted?.compact, draft]);
  useEffect(() => {
    if (availability.report?.status === "ready")
      warn((current) => (current === piStatusHint ? "" : current));
  }, [availability.report]);
  const { busy, wait } = workState;
  const work = useRef<AbortController | null>(null);
  const enter = useContext(EnterSends);
  const sendButton = useRef<HTMLButtonElement>(null);
  const sendControl = useTurnControl(composer, sendButton);
  const composing = useRef(false);
  const lastComposition = useRef(-Infinity);
  const picker = useRef<HTMLInputElement>(null);
  const hasItems = items.length > 0;
  const child =
    (target.provider === "pi" || target.provider === "codex") &&
    draft.startsWith("/subagent ") &&
    !active;
  const blockedDelegation =
    child && (hasItems || !!inputs.effort || !delegation(draft));
  const resources =
    piFamily && route.kind === "action"
      ? availability.report?.resources?.filter(
          (r) => r.kind === route.entry.name,
        )
      : undefined;
  const resource = resources?.find((r) => matchesResource(r, draft));
  const unavailableCommand = t(
    "Command unavailable here. Check /status or edit the draft. Nothing sent.",
    "此处无法执行该命令。请用 /status 核对或修改草稿。未发送。",
  );
  useEffect(() => {
    if (resource)
      warn((current) => (current === unavailableCommand ? "" : current));
  }, [resource, unavailableCommand]);
  const mode =
    route.kind === "action" &&
    (target.provider === "claude" ||
      (target.provider === "grok" &&
        ((route.entry.id === "tools" && availability.has("tools.select")) ||
          (route.entry.id === "append" &&
            availability.has("prompt.append")))) ||
      ((target.provider === "agy" || target.provider === "grok") &&
        ((route.entry.id === "json" && availability.has("output.structured")) ||
          (route.entry.id === "mode" &&
            availability.has("permission.mode"))))) &&
    choices.some(({ name }) => name === route.entry.id)
      ? route.entry.id
      : undefined;
  const info = availability.report?.claude;
  const mcp = info?.listing?.kind === "mcp" ? info.listing.tools : [];
  const piRoute =
    piFamily && route.kind === "action"
      ? piCommands.find((item) => item.name === route.entry.id)
      : undefined;
  const selected = piRoute && piPart(piRoute.name, draft);
  const argument = route.kind === "action" ? route.arguments.slice(1) : "";
  const shell = piRoute?.action === "bash";
  const report = piRoute?.action === "bugSummary";
  const extension = piRoute?.action === "extension";
  const listing = extension && argument === "list";
  const exporting = piRoute?.kind === "export";
  const format =
    exporting && draft.trimStart() === "/export html"
      ? "html"
      : exporting && draft.trimStart() === "/export jsonl"
        ? "jsonl"
        : undefined;
  const naming = piRoute?.action === "rename";
  const navigating =
    piRoute?.kind === "tree" &&
    route.kind === "action" &&
    !!route.arguments.trim();
  const permitted =
    selected &&
    (!piRoute?.invoke || listing || availability.has(piRoute.invoke));
  const tree = availability.report?.tree;
  const destination =
    navigating &&
    permitted &&
    tree?.nodes.find(
      (n) =>
        n.kind === "assistant" &&
        n.position === parseInt(argument, 10) &&
        n.position !== tree.current,
    );
  const emptySummary =
    destination && argument.endsWith(" summary") && !destination.canSummarize;
  const codexRoutes =
    target.provider === "codex" && route.kind === "action"
      ? codexCommands.filter(
          (e) => e.name === route.entry.id && availability.has(e.feature),
        )
      : [];
  const codexArg = draft.trimStart().slice(1);
  const codexAction = codexRoutes.length ? codexArgument(codexArg) : undefined;
  const output =
    codexAction && availability.has(codexAction.feature)
      ? {
          native: {
            type: "native_command",
            name: "codex",
            argument: codexArg,
          } as const,
        }
      : selected && permitted && (!navigating || (destination && !emptySummary))
        ? { native: selected }
        : mode
          ? turn(draft, info, availability.has("tools.shell"), mcp)
          : undefined;
  const unavailableFetch = fetchUnavailable(
    draft,
    !mode &&
      target.provider === "claude" &&
      idle &&
      !availability.loading &&
      !availability.denied &&
      availability.report?.status === "ready" &&
      !!info &&
      !info.pending,
    info?.fetchPage,
    t,
  );
  const unavailableReview =
    target.provider === "claude" &&
    textOnlyCommand(draft) === "code-review" &&
    !mode;
  const unavailableName =
    target.provider === "claude" &&
    idle &&
    availability.report?.status === "ready" &&
    route.kind === "unknown"
      ? draft.trimStart().slice(1).split(/\s/u)[0]
      : undefined;
  const directoryUnavailable =
    target.provider === "grok" &&
    mode === "tools" &&
    availability.report?.features.get("tools.listDirectory")?.integration !==
      "available";
  const outputBlocked =
    (directoryUnavailable &&
      /^\/tools list_dir(?:\s|$)/u.test(draft.trimStart())) ||
    (exporting &&
      (!format ||
        !availability.has("session.export." + format) ||
        hasItems ||
        !!inputs.effort)) ||
    (!!resources?.length && (!resource || hasItems || !!inputs.effort)) ||
    !!unavailableName ||
    !!unavailableFetch ||
    unavailableReview ||
    ((codexRoutes.length > 0 ||
      !!mode ||
      extension ||
      report ||
      shell ||
      naming ||
      navigating) &&
      (!output ||
        hasItems ||
        !!inputs.effort ||
        ("native" in output &&
          output.native.name === "goal" &&
          output.native.argument !== undefined &&
          !availability.has(
            output.native.argument === "clear"
              ? "session.goal.clear"
              : "session.goal.set",
          ))));
  const payload = resource
    ? { ...content(draft), overrides: { resource } }
    : output
      ? "native" in output
        ? { content: [output.native] }
        : { ...content(output.prompt), overrides: output.choice }
      : child
        ? { ...content(draft), overrides: { subagent: true as const } }
        : content(draft);
  const oversized =
    !readOnly &&
    !!draft &&
    (child || resource || output
      ? !fitsCommand(state, { type: "turn.start", payload })
      : !fitsTurn(state, draft, inputs));
  const [query, choose] = useState<string>();
  const [menu, showModels] = useState<{ models: Model[]; once: boolean }>();
  const [deletion, confirmDelete] = useState<Device>();
  const [deleted, reportDelete] = useState("");
  function focus() {
    queueMicrotask(() => composer.current?.focus({ preventScroll: true }));
  }
  function closeDelivery() {
    pick(undefined);
    openQueue(false);
    focus();
  }
  function selectDelivery(delivery: Delivery) {
    if (!available(state, delivery)) return;
    saved.save({ composition: { ...saved.data.composition, delivery } });
    warn("");
    closeDelivery();
  }
  const turnControl = useTurnControl(composer);
  const method = !frozen && active && (
    <button
      ref={turnControl}
      key={"choose-" + active.turnId}
      disabled={busy}
      className={choice ? undefined : "primary"}
      aria-haspopup="dialog"
      onClick={() =>
        pick(choice ?? { type: "queue.add", turnId: active.turnId })
      }
    >
      {t("Choose delivery", "选择发送方式")}
    </button>
  );
  function configure(once = true) {
    void run(async (signal) => {
      const candidates = piFamily
        ? (await availability.recheck(signal)).turnCycle
        : target.provider === "codex"
          ? (await capabilities(user, project, state, signal)).models
          : [await capabilities(user, project, state, signal)];
      signal.throwIfAborted();
      const initial =
        candidates?.find(
          (m) => m.id === (inputs.modelForTurn ?? target.model),
        ) ?? candidates?.[0];
      if (!candidates || !initial) throw new Failure(422);
      showModels({ models: candidates, once });
    });
  }

  useEffect(() => {
    const input = picker.current;
    const cancel = () => composer.current?.focus();
    input?.addEventListener("cancel", cancel);
    return () => input?.removeEventListener("cancel", cancel);
  }, [composer]);
  useEffect(() => {
    let current = true;
    show(undefined);
    if (hasItems && !readOnly)
      void viewers(user, sid).then(
        (readers) => {
          if (current) show(readers);
        },
        () => {
          if (current)
            warn(
              t(
                "Check reader access before sending.",
                "发送前请核对查看权限。",
              ),
            );
        },
      );
    return () => {
      current = false;
    };
  }, [user, sid, hasItems, readOnly, retry, t]);
  useLayoutEffect(() => () => work.current?.abort(), []);
  function save(next: TurnInputs) {
    if (
      inherited &&
      next.modelForTurn === inherited.modelForTurn &&
      next.effort === inherited.effort
    )
      next = { ...next, effort: "", modelForTurn: undefined };
    const inputs =
      next.items.length || next.effort || next.invalid ? next : undefined;
    saved.save({
      composition: {
        ...saved.data.composition,
        inputs,
      },
    });
  }
  async function run(task: (signal: AbortSignal) => Promise<void>) {
    if (work.current || readOnly) return;
    const controller = new AbortController();
    work.current = controller;
    wait(true);
    reportDelete("");
    warn("");
    try {
      await task(controller.signal);
    } catch (error) {
      if (controller.signal.aborted) return;
      const failure = error instanceof Failure ? error : undefined;
      warn(
        failure?.status === 404
          ? t(
              "Could not verify this file. Check access and upload status before selecting it again.",
              "未能核对文件。请先核对权限和上传状态，再重新选择。",
            )
          : failure?.code === "READERS"
            ? t(
                "Readers changed. Review access before sending.",
                "查看者已变化，请核对后再发送。",
              )
            : failure?.code === "STALE"
              ? stale
              : failure?.status === 422
                ? t(
                    "This target or file type is unsupported. Check the model and selection.",
                    "目标或文件类型不支持。请检查模型和所选文件。",
                  )
                : failure?.status === 413
                  ? t(
                      "Choose up to 8 files, 256 KiB each and 512 KiB total.",
                      "最多 8 个文件，每个 256 KiB，共 512 KiB。",
                    )
                  : t(
                      "Could not complete this action. Check access, file status and your connection.",
                      "操作未完成。请核对权限、文件状态和连接。",
                    ),
      );
      refresh((n) => n + 1);
    } finally {
      work.current = null;
      if (!controller.signal.aborted) {
        wait(false);
        composer.current?.focus({ preventScroll: true });
      }
    }
  }
  function add(files: File[]) {
    void run(async (signal) => {
      save({ ...inputs, invalid: true });
      if (!deviceFiles) throw new Failure(422);
      const next = await addDevice(items, files);
      signal.throwIfAborted();
      save({ ...inputs, items: next, invalid: false });
    });
  }
  function remove(index: number) {
    save({ ...inputs, items: items.filter((_, i) => i !== index) });
    warn("");
    composer.current?.focus();
  }
  function manage(file: Device, index: number) {
    void run(async (signal) => {
      if (file.upload === "unknown") {
        const stored = await lookup(user, sid, file, signal);
        signal.throwIfAborted();
        save({
          ...inputs,
          items: items.map((p, i) => (i === index ? stored : p)),
        });
      } else {
        save({
          ...inputs,
          items: items.map((p) =>
            p === file ? { ...p, upload: "unknown" } : p,
          ),
        });
        await cleanup(user, sid, file, signal);
        signal.throwIfAborted();
        remove(index);
        reportDelete(
          t(
            "Deleted from server and removed from draft",
            "已从服务删除并从草稿移除",
          ) +
            " · " +
            file.name,
        );
      }
    });
  }
  const branchPoints =
    availability.report?.tree?.nodes.filter((n) =>
      target.provider === "rpi" ? n.canFork : n.kind === "assistant",
    ) ?? [];
  const position =
    piFamily && fork?.name === "fork"
      ? (fork.position ?? branchPoints[0]?.position)
      : undefined;
  function branch() {
    previewFork(undefined);
    if (
      !project ||
      !fork ||
      (piFamily &&
        fork.name === "fork" &&
        !branchPoints.some((n) => n.position === position)) ||
      fork.generation !== generation ||
      !offered.some((entry) => entry.name === fork.name)
    ) {
      warn(
        t(
          "Session changed. Check /status and choose again.",
          "会话已变化。请用 /status 检查后重新选择。",
        ),
      );
      return;
    }
    void run(async (signal) => {
      try {
        const next = await create(
          user,
          project.workspaceId,
          {
            id: state.profile,
            model: target.model,
            revision: state.profileRevision,
          },
          {
            effort: target.effort,
            title:
              (fork.name === "clone"
                ? t("Copy", "副本")
                : fork.name === "clear"
                  ? t("Fresh session", "新会话")
                  : t("Branch", "分支")) +
              " · " +
              state.sid.slice(0, 8) +
              " · " +
              (piFamily
                ? position
                  ? target.provider === "rpi"
                    ? t(`Before #${position}`, `节点 #${position} 之前`)
                    : t(`Through #${position}`, `截至 #${position}`)
                  : t("Full history", "全部历史")
                : state.revision),
            forkFrom: {
              ...(position ? { position } : {}),
              ...(fork.name === "clear" ? { clear: true } : {}),
              sessionId: state.sid,
              bindingId: state.bindingId,
              revision: state.revision,
            },
          },
          signal,
          project.managed ? project.id : undefined,
        );
        if (!signal.aborted) {
          if (fork.source === "draft") edit("");
          location.hash = "#session/" + next;
        }
      } catch (error) {
        if (!signal.aborted)
          warn(
            fork.name === "clear"
              ? t(
                  "Reset unconfirmed. Check Sessions and /status before trying again. The original session remains available.",
                  "无法确认清空结果。重试前请检查会话列表和 /status。原会话仍可使用。",
                )
              : error instanceof Failure &&
                  [400, 403, 404, 409, 422].includes(error.status)
                ? t(
                    "Branch refused. Check access and /status, then choose again. Nothing sent.",
                    "分叉被拒绝。请核对权限和 /status 后重新选择。未发送。",
                  )
                : t(
                    "Branch unconfirmed. Check Sessions before trying again. Nothing sent.",
                    "分叉结果未知。请重试前核对会话列表。未发送。",
                  ),
          );
      }
    });
  }
  function selectCommand(entry: SlashEntry, completeOnly = false) {
    move(undefined);
    highlight(-1);
    warn("");
    if (
      !completeOnly &&
      (entry.name === "clone" ||
        entry.name === "fork" ||
        entry.name === "clear") &&
      !/\s/u.test(draft.trim())
    ) {
      previewFork({ generation, name: entry.name, source: "draft" });
      return;
    }
    if (
      !completeOnly &&
      (entry.name === "effort" || (piFamily && entry.name === "model")) &&
      !draft.trim().match(/\s/u)
    ) {
      configure();
      return;
    }
    if (
      !completeOnly &&
      (entry.name === "tree" ||
        (target.provider === "claude" &&
          inspections.some(({ name }) => name === entry.name))) &&
      !/\s/u.test(draft.trim())
    ) {
      if (entry.name !== "tree") availability.inspect(entry.name);
      inspect(entry.name);
      return;
    }
    if (
      !completeOnly &&
      target.provider === "rpi" &&
      entry.name === "mcp" &&
      !draft.trim().match(/\s/u)
    ) {
      availability.refresh();
      inspect("mcp");
      return;
    }
    if (!completeOnly && entry.name === "status") {
      inspect(true);
      return;
    }
    const match =
      /^([\p{White_Space}\uFEFF]*)\/[^\p{White_Space}\uFEFF]*/u.exec(draft);
    if (!match) return;
    const tail = draft.slice(match[0].length);
    if (
      !completeOnly &&
      entry.name === "compact" &&
      draft.trim() === "/compact" &&
      route.kind === "action" &&
      route.entry.id === "compact"
    ) {
      submit({
        type: "turn.start",
        payload: { content: [{ type: "native_command", name: "compact" }] },
      });
    } else {
      edit(
        (entry.name === "subagent" ? "" : match[1]) +
          "/" +
          entry.name +
          ((entry.name === "subagent" ||
            entry.name === "extension" ||
            entry.name === "bug-summary" ||
            entry.name === "bash" ||
            entry.name === "export" ||
            entry.name === "template" ||
            (entry.name === "skill" && piFamily) ||
            choices.some(({ name }) => name === entry.name)) &&
          !tail.startsWith(" ")
            ? " "
            : "") +
          tail,
      );
    }
    focus();
  }
  function send() {
    if (
      route.kind === "action" &&
      (route.entry.id === "clone" ||
        route.entry.id === "fork" ||
        route.entry.id === "clear") &&
      !route.arguments.trim()
    ) {
      previewFork({ generation, name: route.entry.id, source: "draft" });
      return;
    }
    if (
      route.kind === "action" &&
      (route.entry.id === "tree" ||
        (target.provider === "claude" &&
          inspections.some(({ name }) => name === route.entry.id))) &&
      !route.arguments.trim()
    ) {
      if (route.entry.id !== "tree") availability.inspect(route.entry.name);
      inspect(route.entry.name);
      return;
    }
    if (
      route.kind === "action" &&
      target.provider === "rpi" &&
      route.entry.id === "mcp" &&
      !route.arguments.trim()
    ) {
      availability.refresh();
      inspect("mcp");
      return;
    }
    if (
      route.kind === "action" &&
      route.entry.id === "status" &&
      !route.arguments.trim()
    ) {
      inspect(true);
      return;
    }
    if (
      route.kind === "action" &&
      (route.entry.id === "effort" ||
        (piFamily && route.entry.id === "model")) &&
      !route.arguments.trim()
    ) {
      configure();
      return;
    }
    if (grokDraftOnly || outputBlocked) return;
    if (exporting) {
      if (format)
        void run(async (signal) => {
          try {
            await downloadBranch(user, state, format, signal);
            if (saved.data.composition.draft === draft) edit("");
          } catch (error) {
            if (!signal.aborted)
              warn(
                error instanceof Failure && error.status === 413
                  ? t(
                      "Export exceeds the 3 MiB download limit.",
                      "导出内容超过约 3 MiB 的下载限制。",
                    )
                  : t(
                      "Download failed. Check access and refresh /status before retrying.",
                      "下载失败。请检查权限并刷新 /status 后重试。",
                    ),
              );
          }
        });
      return;
    }
    if (draft.trim() === "/compact" && route.kind === "action") {
      warn(compactHint);
      return;
    }
    if (
      !ordinary &&
      !resource &&
      !output &&
      !(child && route.kind === "action" && route.entry.id === "subagent")
    ) {
      warn(
        availability.loading
          ? t(
              "Checking capabilities. Nothing sent. Draft kept.",
              "正在检查能力，未发送。草稿已保留。",
            )
          : route.kind === "literal"
            ? t(
                "Literal delivery is unavailable here. Nothing sent.",
                "此处无法保证按原文发送，未发送。",
              )
            : unavailableCommand,
      );
      return;
    }
    if (availability.denied) {
      warn(reason("denied", t));
      return;
    }
    if (availability.report && availability.report.status !== "ready") {
      if (
        target.provider === "codex" &&
        ordinary &&
        !hasItems &&
        !inputs.effort &&
        availability.report.status === "unsupported"
      ) {
        // A host repair can leave the client with stale discovery. The
        // server checks the original recipient and grant on every attempt.
        submit({ type: "turn.start", payload });
        return;
      }
      warn(
        piFamily
          ? piStatusHint
          : reason(
              availability.report.status,
              t,
              agent,
              undefined,
              availability.report.agyRole?.state,
            ),
      );
      return;
    }

    if (oversized || blockedDelegation) return;
    if (!hasItems && !inputs.effort) {
      reportDelete("");
      warn("");
      submit({ type: "turn.start", payload });
      composer.current?.focus();
      return;
    }
    void run(async (signal) => {
      const action = await prepareTurn(
        user,
        project,
        state,
        draft,
        inputs,
        audience,
        signal,
        (items) => {
          signal.throwIfAborted();
          save({ ...inputs, items });
        },
      );
      signal.throwIfAborted();
      if (saved.data.composition.draft === draft) submit(action);
    });
  }
  const missing = items.some(
    (p) =>
      "key" in p &&
      (p.upload === "unknown" || (!p[deviceBytes] && p.upload === null)),
  );
  return (
    <>
      {details && !readOnly && (
        <CapabilityDetails
          initialSearch={typeof details === "string" ? details : ""}
          filterText={
            typeof details === "string" ? details : (unavailableName ?? "")
          }
          availability={availability}
          agent={agent}
          model={target.model}
          t={t}
          cancel={() => {
            inspect(false);
            focus();
          }}
        />
      )}
      {!readOnly && !frozen && pickerChoice && (
        <DeliveryPicker
          turnControl={turnControl}
          title={title}
          ready={ready}
          state={state}
          draft={draft}
          initial={pickerChoice}
          select={selectDelivery}
          t={t}
          close={closeDelivery}
        />
      )}
      {!readOnly && queueOpen && (
        <QueuePanel
          literal={availability.report?.literal === true}
          turnControl={turnControl}
          title={title}
          ready={ready}
          state={state}
          submit={submit}
          t={t}
          close={closeDelivery}
          notice={queueNotice}
        >
          {children}
        </QueuePanel>
      )}
      {query !== undefined && (
        <ContextPicker
          claude={target.provider === "claude"}
          projectOnly={!deviceFiles}
          recipient={`${agent} · ${inputs.modelForTurn ?? target.model}`}
          user={user}
          sid={sid}
          t={t}
          root={target.host + " / " + target.root}
          draft={draft}
          items={items}
          term={query}
          close={(next) => {
            if (
              next &&
              saved.data.composition.inputs ===
                (explicit === emptyInputs ? undefined : explicit)
            ) {
              save({ ...inputs, items: next });
              warn("");
            }
            choose(undefined);
            focus();
          }}
        />
      )}
      {deletion && (
        <Modal
          label={t("Delete stored file", "删除已上传文件")}
          cancel={() => {
            confirmDelete(undefined);
            focus();
          }}
        >
          <div className="palette-content">
            <h2>
              {t("Delete this file from the server?", "从服务删除此文件？")}
            </h2>
            <p>
              {location.host} · <bdi>{deletion.name}</bdi> · {deletion.size} B ·{" "}
              {deletion.sha256.slice(0, 8)}
            </p>
            <p>
              {t(
                "Removes it from this draft and stops downloads by all session readers. Previous downloads are unaffected.",
                "将从草稿移除，所有会话成员都不能再下载该文件。已下载的副本不受影响。",
              )}
            </p>
            <div className="foot">
              <button
                onClick={() => {
                  confirmDelete(undefined);
                  focus();
                }}
              >
                {t("Cancel", "取消")}
              </button>
              <button
                className="primary"
                disabled={!items.includes(deletion) || busy}
                onClick={() => {
                  confirmDelete(undefined);
                  manage(deletion, items.indexOf(deletion));
                }}
              >
                {t("Confirm deletion", "确认删除")}
              </button>
            </div>
          </div>
        </Modal>
      )}
      {fork && (
        <Modal
          label={
            fork.name === "clear"
              ? t("Clear context", "清空上下文")
              : fork.name === "clone"
                ? t("New private copy", "新建私有副本")
                : t("New private branch", "新建私有分支")
          }
          cancel={() => {
            previewFork(undefined);
            focus();
          }}
        >
          <div className="palette-content">
            <h2>
              {target.provider === "rpi"
                ? fork.name === "clone"
                  ? t("Copy all RPi history?", "复制全部 RPi 历史？")
                  : t("Branch before a user message?", "在用户消息之前分叉？")
                : target.provider === "pi"
                  ? fork.name === "clone"
                    ? t("Copy all Pi history?", "复制全部 Pi 历史？")
                    : t("Branch from a Pi answer?", "从 Pi 回复处分叉？")
                  : fork.name === "clear"
                    ? t("Start with empty context?", "使用空白上下文开始？")
                    : t(
                        "Branch from the last completed turn?",
                        "从上次完成的轮次分叉？",
                      )}
            </h2>
            <p>
              <bdi>{title}</bdi> · {agent} · {target.model} · {target.host} /{" "}
              {target.root}
            </p>
            {piFamily && fork.name === "fork" && (
              <label>
                {target.provider === "rpi"
                  ? t("Before user entry", "在用户消息之前")
                  : t("Through session tree entry", "截至会话树节点")}
                <select
                  value={position}
                  onChange={(e) =>
                    previewFork({ ...fork, position: Number(e.target.value) })
                  }
                >
                  {branchPoints.map((n, index) => (
                    <option key={n.position} value={n.position}>
                      {target.provider === "rpi"
                        ? t("Before message", "消息之前")
                        : index === 0
                          ? t("Latest answer", "最近回复")
                          : index === 1
                            ? t("Previous answer", "上一条回复")
                            : t(
                                `${index} replies earlier`,
                                `往前 ${index} 条回复`,
                              )}{" "}
                      · #{n.position}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <p>
              {target.provider === "grok"
                ? t(
                    "Grok will copy the current history when you send the first message in the new private session. Both sessions share files. Plan mode carries over. If the original changes first, create a new branch. Nothing is sent now.",
                    "在新私有会话中首次发送消息时，Grok 会复制当前历史。两个会话共用文件，规划模式会保留。如果原会话先有变化，请重新创建分支。本次不发送消息。",
                  )
                : piFamily || target.provider === "codex"
                  ? t(
                      "The new private session shares this worktree and model. History is copied locally. Your original, draft and files stay unchanged.",
                      "新私有会话共用当前工作树和模型。历史在本地复制。原会话、草稿和文件保持不变。",
                    )
                  : fork.name === "clear"
                    ? t(
                        "Claude Code will run /clear on a private copy of the last completed turn. Your original session and files stay available. The new session shares the worktree. No draft or files will be sent.",
                        "Claude Code 将在上次完成轮次的私有副本中执行 /clear。原会话和文件保留，新会话共用工作树。本次不发送草稿或文件。",
                      )
                    : t(
                        "Claude Code will use this history in a new private session on the same worktree. Files stay shared. The first message saves the native branch. Your draft and files are not sent.",
                        "Claude Code 将在同一工作树的新私有会话中使用此处的历史。工作文件仍共用。发送首条消息时保存原生分支。本次不发送草稿或文件。",
                      )}
            </p>
            <button
              onClick={() => {
                previewFork(undefined);
                focus();
              }}
            >
              {t("Cancel", "取消")}
            </button>
            <button
              onClick={branch}
              disabled={
                busy ||
                fork.generation !== generation ||
                !offered.some((e) => e.name === fork.name)
              }
            >
              {fork.name === "clone"
                ? t("Create private copy", "创建私有副本")
                : fork.name === "clear"
                  ? t("Clear in new session", "在新会话中清空")
                  : t("Create private branch", "创建私有分支")}
            </button>
            {fork.generation !== generation && (
              <p role="status">
                {t(
                  "Session changed. Cancel and choose again.",
                  "会话已变化。请取消并重新选择。",
                )}
              </p>
            )}
          </div>
        </Modal>
      )}
      {availability.report?.tree && state.through === 0 && (
        <p role="status">
          {t("Native history copied.", "已复制原生历史。")}{" "}
          <button type="button" onClick={() => inspect("tree")}>
            {t("View tree", "查看会话树")}
          </button>
        </p>
      )}
      {availability.report?.claude?.pending && (
        <p role="status">
          {t(
            "Branch prepared. Send the first message to save it in Claude Code.",
            "分支已准备。发送首条消息后 Claude Code 将保存分支。",
          )}
        </p>
      )}
      {menu && !readOnly && (
        <ModelPicker
          models={menu.models}
          agent={agent}
          t={t}
          once={menu.once}
          model={
            (menu.once ? currentChoice : preference)?.modelForTurn ??
            target.model
          }
          effort={
            (menu.once ? currentChoice : preference)?.effort || target.effort
          }
          key={state.bindingId}
          transfer={
            !menu.once &&
            !active &&
            !state.handoff &&
            (target.provider === "rpi" || target.provider === "claude")
              ? {
                  user,
                  state,
                  choose: (destination) => {
                    if (!transferPicker.current?.(destination)) return false;
                    showModels(undefined);
                    return true;
                  },
                }
              : undefined
          }
          cancel={() => {
            showModels(undefined);
            focus();
          }}
          select={(id, level) => {
            const modelForTurn = id === target.model ? undefined : id;
            const effort =
              menu.once && preference
                ? modelForTurn === preference.modelForTurn &&
                  level === preference.effort
                  ? ""
                  : level
                : !modelForTurn && level === target.effort
                  ? ""
                  : level;
            const clear =
              (target.provider === "claude" || piFamily) &&
              ["/effort", "/model"].includes(draft.trim());
            const next = {
              ...explicit,
              modelForTurn: effort ? modelForTurn : undefined,
              effort,
            };
            saved.save({
              ...(!menu.once && {
                modelChoice: effort ? { modelForTurn, effort } : undefined,
              }),
              composition: {
                ...saved.data.composition,
                inputs: menu.once
                  ? effort || next.items.length || next.invalid
                    ? next
                    : undefined
                  : explicit.items.length || explicit.invalid
                    ? { ...explicit, effort: "", modelForTurn: undefined }
                    : undefined,
                ...(clear && { draft: "" }),
              },
            });
            onModelRepair?.();
            showModels(undefined);
            focus();
          }}
        />
      )}
      {!readOnly &&
        ((active && !frozen) || state.controls.queue.length > 0) && (
          <div className="run-controls">
            <button
              aria-haspopup="dialog"
              ref={turnControl}
              aria-label={t("Session queue", "会话队列")}
              onClick={() => openQueue(true)}
            >
              {t("Queue", "排队列表")} · {state.controls.queue.length}
            </button>
            {choice && method}
            {!queueOpen && children}
          </div>
        )}
      <div
        className="composer"
        role="group"
        aria-label={t("Message composer", "消息输入区")}
        tabIndex={-1}
        onDragOver={(e) => {
          if (e.dataTransfer.types.includes("Files")) e.preventDefault();
        }}
        onDrop={(e) => {
          if (e.dataTransfer.types.includes("Files")) {
            e.preventDefault();
            add([...e.dataTransfer.files]);
          }
        }}
        onPaste={(e) => {
          if (e.clipboardData.files.length) {
            e.preventDefault();
            add([...e.clipboardData.files]);
          }
        }}
      >
        {submitted?.inputs?.items.length && submitted.turnId ? (
          <div role="status">
            {t(
              `Context accepted by server. Waiting for ${agent}.`,
              `服务已受理上下文。正在等待 ${agent}。`,
            )}
          </div>
        ) : null}
        {hasItems && (
          <div className="turn-preview">
            <div>
              {location.host} → {target.host} · {agent} ·{" "}
              {inputs.modelForTurn ?? target.model} · {items.length}{" "}
              {t("selected", "项已选")}
            </div>
            <div>
              {items.some((p) => "key" in p)
                ? t(
                    "Can read uploads even if sending fails",
                    "上传后即使发送失败也可查看",
                  )
                : t("Readers", "可查看者")}{" "}
              ·{" "}
              {audience ? (
                <>
                  <bdi>{printable(user.username)}</bdi>
                  {audience.members.map((m) => (
                    <span key={m}>
                      {" "}
                      · <bdi>{m}</bdi>
                    </span>
                  ))}
                </>
              ) : (
                t("Checking…", "核对中…")
              )}{" "}
              <button
                disabled={busy}
                onClick={() => {
                  warn("");
                  refresh((n) => n + 1);
                }}
              >
                {t("Refresh readers", "刷新查看者")}
              </button>
            </div>
            {items.map((p, i) => {
              const device = "key" in p;
              const label = device
                ? t("Device", "此设备") +
                  " · " +
                  p.name +
                  " · " +
                  (p.upload === "unknown"
                    ? t("Upload unknown", "上传结果未知")
                    : p.upload
                      ? t("Uploaded to server", "已上传至服务端")
                      : p[deviceBytes]
                        ? t("Pending upload", "待上传")
                        : t("Reselect file", "需重新选择"))
                : t("Project", "远程项目") + " · " + referenceLabel(p);
              return (
                <span className="turn-file" key={device ? p.key : p.path}>
                  <bdi>
                    {label} · {p.size} B ·{" "}
                    {(device ? p.sha256 : p.version).slice(0, 8)}
                  </bdi>
                  {device && p.upload ? (
                    <>
                      <button
                        disabled={busy}
                        aria-label={
                          (p.upload === "unknown"
                            ? t("Check upload ", "核对上传 ")
                            : t("Delete from server ", "从服务删除 ")) + p.name
                        }
                        onClick={() =>
                          p.upload === "unknown"
                            ? manage(p, i)
                            : confirmDelete(p)
                        }
                      >
                        {p.upload === "unknown"
                          ? t("Check upload", "核对上传")
                          : t("Delete from server", "从服务删除")}
                      </button>
                      <button
                        disabled={busy}
                        aria-label={
                          t("Remove from draft only ", "仅从草稿移除 ") + p.name
                        }
                        onClick={() => {
                          remove(i);
                          warn(
                            t(
                              "Removed from draft only. Any stored copy remains readable.",
                              "仅从草稿移除。已上传的副本仍可查看。",
                            ),
                          );
                        }}
                      >
                        {t("Remove from draft only", "仅从草稿移除")}
                      </button>
                    </>
                  ) : (
                    <button
                      disabled={busy}
                      aria-label={t("Remove ", "移除 ") + label}
                      onClick={() => remove(i)}
                    >
                      ×
                    </button>
                  )}
                </span>
              );
            })}
          </div>
        )}
        {!readOnly &&
          !details &&
          typed === undefined &&
          unavailableName &&
          !unavailableFetch &&
          !unavailableReview && (
            <button type="button" onClick={() => inspect(true)}>
              {t(
                "Unavailable here. Check capabilities or type / to choose a command.",
                "本会话不可用。查看能力或输入 / 选择可用命令。",
              )}
            </button>
          )}
        {!readOnly && unavailableFetch && (
          <div role="status">{unavailableFetch}</div>
        )}
        {!readOnly && unavailableReview && (
          <div role="status">
            {reviewUnavailable(
              info?.resumed,
              idle &&
                !availability.loading &&
                !availability.denied &&
                availability.report?.status === "ready" &&
                !info?.pending,
              t,
            )}
          </div>
        )}
        {!readOnly && codexRoutes.length > 0 && (
          <div role="status">
            {hasItems || inputs.effort
              ? t(
                  "Remove files and turn settings first.",
                  "请先移除附件和本轮设置。",
                )
              : codexRoutes.map((e) => t(e.hint.en, e.hint.zh)).join(" · ")}
          </div>
        )}
        {!readOnly && navigating && (
          <div role="status">
            {hasItems || inputs.effort
              ? t(
                  "Remove files and turn settings first.",
                  "请先移除附件和本轮设置。",
                )
              : emptySummary
                ? t(
                    "No content to summarize. Remove summary to switch directly.",
                    "没有可用的摘要内容。移除 summary 即可直接切换。",
                  )
                : !output
                  ? t(
                      "/tree N [summary] · Choose another answer number from /tree.",
                      "/tree N [summary] · 从 /tree 选择其他回复编号。",
                    )
                  : argument.endsWith(" summary")
                    ? t(
                        "The current model will summarize the branch you leave. History and files stay intact.",
                        "当前模型将总结离开的分支。保留历史和文件。",
                      )
                    : t(
                        "Continue from this answer in the same session. No model call. History and files stay intact.",
                        "在原会话从此回复继续，不请求模型。保留历史和文件。",
                      )}
          </div>
        )}
        {extension && (
          <div role="status">
            {t(
              "Use /extension list to load trusted host extensions and show commands. Use /extension /name args to review a command. Host code can access files and the network. Saved messages may reach the model on later turns.",
              "输入 /extension list 加载受信主机扩展并查看命令。用 /extension /名称 参数 核对操作。主机代码可访问文件和网络，保存的消息可能在后续轮次发送给模型。",
            )}
            {!selected &&
              t(
                " One line up to 4096 bytes. No hidden marks or edge spaces.",
                " 单行最多 4096 字节，请去掉隐藏字符和首尾空格。",
              )}
          </div>
        )}
        {report && (
          <div role="status">
            {t(
              "Describe the issue in one line. Pi sends the hint and this branch’s conversation text, including expanded prompts and file text, to the current model. Uses quota. Nothing is published.",
              "请用一行描述问题。Pi 会将提示和当前分支对话文本（含展开提示和文件文字）发给当前模型。消耗额度，不会发布。",
            )}
            {!selected &&
              t(
                " Enter up to 4096 bytes without hidden marks or edge spaces.",
                " 最多 4096 字节，请去掉隐藏字符和首尾空格。",
              )}
          </div>
        )}
        {shell && (
          <div role="status">
            {!selected && !["/bash", "/bash "].includes(draft.trimStart())
              ? t(
                  "Retype the command on one line up to 4096 bytes. Remove hidden characters and spaces at either end.",
                  "请重输单行命令，最多 4096 字节，去掉隐藏字符和首尾空格。",
                )
              : t(
                  "/bash command · Review one line before allowing workspace changes. The agent saves the result locally and excludes it from model context.",
                  "/bash 命令 · 审批前请核对单行命令，可更改工作区。原生端本地记录结果，不带入模型上下文。",
                )}
          </div>
        )}
        {exporting && (
          <div role="status">
            {t(
              "/export html or /export jsonl · Download this branch’s conversation text, including expanded instructions and file text. Excludes tools and thinking. Usage and cost are omitted.",
              "/export html 或 /export jsonl · 下载此分支对话文本，包含展开的指令和文件文字，排除工具记录和思考，不含用量与费用。",
            )}
          </div>
        )}
        {!readOnly && naming && (
          <div role="status">
            {hasItems || inputs.effort
              ? t(
                  "Remove files and turn settings first.",
                  "请先移除附件和本轮设置。",
                )
              : t(
                  "Native history only · No model call. Start with a letter or digit. Use 1–80 letters, digits, spaces, _ or -. No trailing space.",
                  "仅改原生历史，不请求模型。限 1–80 个中英文字、数字、空格、_ 或 -。首字符用文字或数字，末尾不能有空格。",
                )}
          </div>
        )}
        {!readOnly &&
          mode === "mode" &&
          (target.provider === "agy" || target.provider === "grok") && (
            <p role="status">
              {target.provider === "grok"
                ? t(
                    "/mode plan followed by a task · Grok keeps planning on resume and forks. Start a new session for edits.",
                    "输入 /mode plan 和任务 · Grok 在续聊和分支中保留规划模式。编辑请新建会话。",
                  )
                : t(
                    "/mode plan followed by a task · AGY planning mode for this turn only. Host rules still apply.",
                    "输入 /mode plan 和任务 · 只在本轮使用 AGY 规划模式。仍遵循主机规则。",
                  )}
            </p>
          )}
        {!readOnly &&
          mode === "json" &&
          (target.provider === "agy" || target.provider === "grok") && (
            <p role="status">{jsonHint(output, t)}</p>
          )}
        {!readOnly && target.provider === "grok" && mode === "tools" && (
          <p role="status">
            {directoryUnavailable
              ? t(
                  "This host cannot isolate list_dir. Choose one tool and task instead, e.g. /tools grep find a word. Other choices are todo_write, ask_user_question (no interactive answers) and web_fetch (external, public data only).",
                  "当前主机不能单独启用 list_dir。请选择一项工具和任务，例如 /tools grep 查找文字。也可选 todo_write、ask_user_question（无法交互回答）或 web_fetch（向外部发起请求，仅限公开信息）。",
                )
              : t(
                  "/tools name task · Choose list_dir, grep, todo_write, ask_user_question (no interactive answers) or web_fetch (external requests, public data only). This turn only.",
                  "/tools 名称 任务 · 仅本轮选择 list_dir、grep、todo_write、ask_user_question（无法交互回答）或 web_fetch（向外部发起请求，仅限公开信息）。",
                )}
          </p>
        )}
        {!readOnly && target.provider === "grok" && mode === "append" && (
          <p role="status">
            {t(
              "/append outline task · Ask Grok for a short numbered outline without tools",
              "/append outline 任务 · 让 Grok 以简短编号提纲回答，禁用工具",
            )}
          </p>
        )}
        {availability.report?.grokPlan && (
          <p role="status">
            {t(
              "Grok plan active · Start a new session for edits",
              "Grok 规划中 · 编辑请新建会话",
            )}
          </p>
        )}
        {!readOnly && mode && info && (
          <div role="status">
            {hasItems || inputs.effort
              ? t(
                  "Remove project inputs and turn settings for this command.",
                  "请先移除项目输入和本轮设置。",
                )
              : commandHint(
                  mode,
                  info,
                  output,
                  availability.has("tools.shell"),
                  t,
                  draft,
                )}
          </div>
        )}
        {!readOnly && child && hasItems && (
          <div role="alert">
            {t(
              "Remove project inputs or the subagent command. Nothing sent.",
              "请移除项目输入或子任务命令。尚未发送。",
            )}
          </div>
        )}
        {!readOnly && child && inputs.effort && (
          <div role="alert">
            {t(
              "Subagents use the session’s reasoning level.",
              "子任务使用会话默认推理强度。",
            )}
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                save({ ...inputs, effort: "", modelForTurn: undefined });
                focus();
              }}
            >
              {t("Use session default", "恢复会话默认值")}
            </button>
          </div>
        )}
        {!readOnly && !!resources?.length && (
          <div role="status">
            {inputs.effort || hasItems
              ? t(
                  "Remove attachments and turn overrides to use a host resource.",
                  "请先移除附件和本轮设置再使用主机资源。",
                )
              : resource
                ? t(
                    "Send the expanded host instructions and your arguments to this model.",
                    "会把展开的主机指令和参数发送给当前模型。",
                  )
                : t(
                    "Choose a host resource, then add arguments. Nothing sent.",
                    "选择主机资源后可追加参数。尚未发送。",
                  )}
            {resource && <code> · {resource.revision.slice(0, 8)}</code>}
            {!resource && !inputs.effort && !hasItems && (
              <div className="pi-resources">
                {resources.map((r) => (
                  <button
                    key={r.name}
                    onClick={() => {
                      const parts = draft.split(" ");
                      edit(
                        "/" +
                          r.kind +
                          " " +
                          r.name +
                          " " +
                          parts.slice(2).join(" "),
                      );
                      focus();
                    }}
                  >
                    {r.name}
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
        {!readOnly && child && !hasItems && !inputs.effort && (
          <div role="status">
            {target.provider === "codex"
              ? t(
                  "Allow a Codex subagent in this worktree without chat history. Uses additional model quota.",
                  "允许 Codex 子代理在当前工作树执行，不传聊天记录，额外使用模型额度。",
                )
              : t(
                  "Allow one Pi subagent to receive this task only. Uses additional model quota.",
                  "允许一个 Pi 子 Agent 仅接收本次任务，会额外使用模型额度。",
                )}
          </div>
        )}
        {needsCheck && (
          <div role="alert">
            {legacyService
              ? t(
                  "RPi service unverified. Older sessions may lack a service address. Ask the host administrator to verify the original API and address before restoring the binding.",
                  "无法核实 RPi 服务。旧会话可能未记录服务地址。请让管理员核对原 API 和地址，确认后恢复绑定。",
                )
              : t(
                  "Cannot verify the workspace. Ask the administrator to check the original --project-root on the server.",
                  "无法核实工作区。请让管理员检查服务启动时的 --project-root 是否指向原项目根目录。",
                )}{" "}
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                availability.refresh();
                focus();
              }}
            >
              {t("Check again", "重新检查")}
            </button>
          </div>
        )}
        {notice === compactHint
          ? !submitted?.compact &&
            draft.trim() === "/compact" && (
              <div role="alert">
                {t(
                  "Use Find actions to run /compact. Nothing sent.",
                  "请通过查找操作执行 /compact。未发送。",
                )}
              </div>
            )
          : notice === piStatusHint
            ? availability.report &&
              availability.report.status !== "ready" && (
                <div role="alert">
                  {reason(
                    availability.report.status,
                    t,
                    agent,
                    undefined,
                    availability.report.agyRole?.state,
                  )}
                </div>
              )
            : notice && <div role="alert">{notice}</div>}
        {oversized && (
          <div role="alert">
            {t(
              "Request exceeds 16 KiB. Shorten the message or remove files.",
              "请求超过 16 KiB。请缩短消息或移除文件。",
            )}
          </div>
        )}
        {deleted && <div role="status">{deleted}</div>}
        {inputs.invalid && !busy && (
          <div role="alert">
            {target.provider === "claude" ||
            (target.provider === "rpi" && !deviceFiles)
              ? t(
                  "Use @ to include project text. Device files are unavailable.",
                  "用 @ 引用项目文本。当前不可添加设备文件。",
                )
              : !deviceFiles
                ? t(
                    `${agent} accepts text messages only.`,
                    `${agent} 仅支持文本消息。`,
                  )
                : t(
                    "Files not added. Choose UTF-8 text or PNG.",
                    "文件未添加。请选择 UTF-8 文本或 PNG。",
                  )}
            <button
              disabled={busy}
              onClick={() => {
                save({ ...inputs, invalid: false });
                warn("");
                composer.current?.focus();
              }}
            >
              {t("Discard failed selection", "放弃失败的选择")}
            </button>
          </div>
        )}
        {!readOnly && delivery && !choice && (
          <div role="status">
            {t(
              "Turn or delivery options changed. Your draft was kept.",
              "轮次或发送方式已变化，草稿已保留。",
            )}
          </div>
        )}
        {waitingForPi && (
          <div role="status">
            {t(
              "Wait for the agent to confirm the live input before adding to the platform queue. You can still steer or send a follow-up.",
              "请等智能体确认本轮输入后再加入平台队列。仍可引导本轮或发送后续输入。",
            )}
          </div>
        )}
        {choice && (inputs !== emptyInputs || (draft && !valid)) && (
          <div role="alert">
            {inputs !== emptyInputs
              ? t(
                  "Remove files and reset turn settings, or wait to send a new turn.",
                  "请移除文件并还原本轮参数，或等待本轮结束后再发送。",
                )
              : t(
                  "Enter plain text up to 4096 bytes. Commands cannot be queued.",
                  "请填写非空纯文本，最多 4096 字节。不可排队执行命令。",
                )}
          </div>
        )}
        {typed !== undefined && !details && (
          <div
            className="slash-list"
            aria-label={t("Commands", "命令")}
            role="group"
          >
            {visible.map((entry, i) => (
              <button
                type="button"
                key={entry.id}
                aria-current={index === i}
                onClick={() => selectCommand(entry)}
              >
                <b>/{entry.name}</b>
                <span>
                  {piFamily && entry.name === "skill"
                    ? t("Use a host skill", "使用主机技能")
                    : entry.name === "template"
                      ? t("Expand a host prompt", "展开主机提示模板")
                      : describeCommand(
                          entry.name,
                          draft,
                          t,
                          target.provider === "codex"
                            ? availability.has
                            : undefined,
                          target.provider,
                        )}
                </span>
                <small>
                  {entry.source === "platform" ? "YiwoCode" : agent}
                </small>
              </button>
            ))}
            {availability.loading ? (
              <div role="status">{t("Checking…", "检查中…")}</div>
            ) : (
              !visible.length && (
                <button type="button" onClick={() => inspect(true)}>
                  {(["/history", "/records"].includes(draft.trim()) ||
                    (draft.trim().split(/\s/u)[0] === "/cron" &&
                      !availability.report?.claude?.resumed)) &&
                  availability.report?.claude
                    ? availability.report.claude.resumed
                      ? t(
                          "Ask the host operator to check the Claude history SDK.",
                          "请主机管理员核对 Claude 历史 SDK。",
                        )
                      : t(
                          "Finish your first message, then try again.",
                          "首条消息完成后重试。",
                        )
                    : t(
                        "Unavailable · Check capabilities",
                        "不可用 · 查看能力",
                      )}
                </button>
              )
            )}
          </div>
        )}
        <textarea
          ref={composer}
          data-after-save
          onSelect={(e) => {
            if (
              !composing.current &&
              e.currentTarget.selectionStart === e.currentTarget.selectionEnd
            )
              move(e.currentTarget.selectionStart);
          }}
          onCompositionStart={() => {
            move(undefined);
            composing.current = true;
          }}
          onCompositionEnd={(event) => {
            move(event.currentTarget.selectionStart);
            composing.current = false;
            lastComposition.current = performance.now();
          }}
          onKeyDown={(e) => {
            if (
              (typed !== undefined || e.key === "Tab") &&
              !e.nativeEvent.isComposing &&
              !composing.current &&
              e.nativeEvent.keyCode !== 229 &&
              !e.altKey &&
              !e.ctrlKey &&
              !e.metaKey &&
              !e.shiftKey
            ) {
              if (
                e.key === "Tab" &&
                resources?.length &&
                !resource &&
                !inputs.effort &&
                !hasItems
              ) {
                const { selectionStart: at, selectionEnd: end } =
                  e.currentTarget;
                const prefix = draft.slice(0, at);
                const suffix = draft.slice(at);
                const match = resources.find((r) =>
                  ("/" + r.kind + " " + r.name).startsWith(prefix),
                );
                if (
                  match &&
                  prefix.includes(" ") &&
                  at === end &&
                  (!suffix || suffix.startsWith(" "))
                ) {
                  e.preventDefault();
                  if (!e.repeat)
                    edit("/" + match.kind + " " + match.name + (suffix || " "));
                  return;
                }
              }
              if (typed === undefined) return;
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                dismiss(draft);
                move(undefined);
                return;
              }
              if (
                visible.length &&
                (e.key === "ArrowUp" || e.key === "ArrowDown")
              ) {
                e.preventDefault();
                highlight(
                  index < 0
                    ? e.key === "ArrowDown"
                      ? 0
                      : visible.length - 1
                    : (index +
                        (e.key === "ArrowDown" ? 1 : -1) +
                        visible.length) %
                        visible.length,
                );
                return;
              }
              const entry =
                visible[index] ?? (e.key === "Tab" ? visible[0] : undefined);
              if (entry && (e.key === "Tab" || e.key === "Enter")) {
                e.preventDefault();
                if (!e.repeat) selectCommand(entry, e.key === "Tab");
                return;
              }
            }
            if (
              !enter ||
              e.key !== "Enter" ||
              e.ctrlKey ||
              e.altKey ||
              e.shiftKey ||
              e.metaKey ||
              e.nativeEvent.isComposing ||
              composing.current ||
              e.nativeEvent.keyCode === 229 ||
              performance.now() - lastComposition.current < 100 ||
              active ||
              hasItems ||
              delivery ||
              submitted ||
              busy ||
              e.currentTarget !== document.activeElement ||
              e.currentTarget.value !== draft ||
              !e.nativeEvent.isTrusted
            )
              return;
            if (!sendButton.current || sendButton.current.disabled) return;
            e.preventDefault();
            if (!e.repeat) sendButton.current.click();
          }}
          aria-label={t("Message", "消息")}
          placeholder={t(
            "Write a message · / for commands",
            "输入消息 · / 查看命令",
          )}
          value={readOnly ? "" : draft}
          onChange={(e) => {
            const input = e.target;
            const text = input.value;
            const caret = input.selectionStart;
            dismiss(undefined);
            move(composing.current ? undefined : caret);
            highlight(-1);
            warn("");
            const event = e.nativeEvent;
            if (
              event instanceof InputEvent &&
              !event.isComposing &&
              event.inputType === "insertText" &&
              event.data?.includes("@")
            ) {
              const token = /(?:^|\s)@([^\s@]*)$/u.exec(text.slice(0, caret));
              if (
                token &&
                projectFiles &&
                !(target.provider === "claude" && textOnlyCommand(text))
              ) {
                const start = caret - token[1]!.length - 1;
                input.value = text.slice(0, start) + text.slice(caret);
                input.setSelectionRange(start, start);
                edit(input.value);
                // End the native edit before the dialog takes focus. Chrome
                // can otherwise restore focus without a live text selection.
                input.blur();
                choose(token[1]);
                return;
              }
            }
            edit(text);
          }}
          rows={2}
          maxLength={8192}
          disabled={readOnly}
          readOnly={busy}
        />
        <footer>
          <div className="composer-tools" inert={busy}>
            {!readOnly && (
              <button
                type="button"
                aria-haspopup="dialog"
                data-action="session-capabilities"
                aria-label={t("Session capabilities", "会话能力")}
                onClick={() => inspect(true)}
              >
                /
              </button>
            )}
            {!readOnly && projectFiles && (
              <>
                <input
                  hidden
                  multiple
                  type="file"
                  ref={picker}
                  onChange={(e) => {
                    const files = Array.from(e.target.files ?? []);
                    e.target.value = "";
                    if (files.length) add(files);
                  }}
                />
                <button
                  data-action="open-context"
                  aria-label={t("Choose context", "选择上下文")}
                  aria-haspopup="dialog"
                  onClick={() => choose("")}
                >
                  @
                </button>
                {deviceFiles && (
                  <button
                    className="device-pick"
                    aria-label={t("Add from this device", "从此设备添加")}
                    disabled={busy}
                    onClick={() => picker.current?.click()}
                  >
                    <svg
                      aria-hidden="true"
                      width="18"
                      height="18"
                      viewBox="0 0 24 24"
                      stroke="currentColor"
                      fill="none"
                      strokeWidth="1.6"
                      strokeLinecap="round"
                    >
                      <path d="M20 11 11 20a6 6 0 1 1-8-9L12 2a4.5 4.5 0 0 1 6.4 6.4l-9 9a2.5 2.5 0 0 1-3.5-3.5l8-8" />
                    </svg>
                    <span>{t("Add from this device", "从此设备添加")}</span>
                  </button>
                )}
              </>
            )}
            <div className="operation-search" />
            {enter &&
              !grokDraftOnly &&
              !readOnly &&
              !active &&
              !delivery &&
              !hasItems &&
              !submitted && (
                <small>
                  {t(
                    "Enter sends · Shift + Enter ↵",
                    "Enter 发送 · Shift + Enter 换行",
                  )}
                </small>
              )}
          </div>
          <small>
            {(target.provider === "codex" ||
              ((target.provider === "claude" || piFamily) &&
                (availability.has("reasoning") ||
                  (piFamily &&
                    (availability.has("model.set") ||
                      !!inputs.modelForTurn))))) &&
            !readOnly ? (
              <>
                <button
                  className="model-picker"
                  title={t("Model and effort", "模型与思考强度")}
                  disabled={busy}
                  aria-haspopup="dialog"
                  onClick={() => configure(false)}
                >
                  {agent} · {currentChoice?.modelForTurn ?? target.model} ⌄
                </button>
                <button
                  data-action="turn-effort"
                  className="turn-effort"
                  aria-label={t("Turn settings", "本轮参数")}
                  aria-haspopup="dialog"
                  disabled={busy}
                  onClick={() => configure()}
                >
                  {explicit.effort || preference?.effort || target.effort}
                  {explicit.effort && t(" · This turn", " · 仅本轮")} ▾
                </button>
              </>
            ) : (
              <>
                {agent}
                {availability.report?.agyRole?.name &&
                  " · " + availability.report.agyRole.name}{" "}
                · {target.model} · {target.effort}
                {target.provider === "pi" ||
                (target.provider === "rpi" && deviceFiles)
                  ? t(" · Files with @", " · 使用 @ 添加文件")
                  : target.provider === "rpi" ||
                      target.provider === "claude" ||
                      target.provider === "agy" ||
                      target.provider === "grok"
                    ? t(" · Text input", " · 文本输入")
                    : target.provider !== "codex" &&
                      t(" · Text only", " · 仅文本")}
              </>
            )}
          </small>
          {readOnly ? (
            <strong>
              {archived
                ? t("Archived session", "已归档会话")
                : t("View only", "仅可查看")}
            </strong>
          ) : grokDraftOnly && draft.trim() !== "/status" ? (
            <strong className="draft-only">
              {availability.loading
                ? t(
                    "Draft only · Checking Grok…",
                    "仅保留草稿 · 正在检查 Grok…",
                  )
                : availability.report?.status !== "ready"
                  ? t(
                      "Draft only · Recheck /status",
                      "仅保留草稿 · 请用 /status 复查",
                    )
                  : t(
                      "Draft only · Start a new session for new work",
                      "仅保留草稿 · 新任务请新建会话",
                    )}
            </strong>
          ) : active ? (
            action && choice ? (
              <button
                ref={turnControl}
                key={choice.type + "-" + choice.turnId}
                className="primary"
                disabled={
                  !ready ||
                  blocked ||
                  waitingForPi ||
                  busy ||
                  inputs !== emptyInputs ||
                  !valid
                }
                onClick={() => {
                  submit(action);
                  focus();
                }}
              >
                {deliveryLabel(choice.type, t)}
              </button>
            ) : (
              method
            )
          ) : (
            <button
              key="new-turn"
              ref={sendControl}
              className={
                ordinary && !upload && !delivery
                  ? "primary send-text"
                  : "primary"
              }
              disabled={
                !ready ||
                (needsCheck && ordinary) ||
                blocked ||
                busy ||
                inputs.invalid ||
                oversized ||
                outputBlocked ||
                missing ||
                (hasItems && !audience) ||
                !draft.trim() ||
                blockedDelegation ||
                state.controls.blocksStart
              }
              onClick={send}
            >
              {ordinary && !upload && !delivery && <Icon name="send" />}
              {extension
                ? listing
                  ? t("List commands", "查看命令")
                  : t("Review command", "核对命令")
                : report
                  ? t("Draft summary", "生成摘要")
                  : shell
                    ? t("Review command", "核对命令")
                    : exporting
                      ? t("Download branch", "下载分支")
                      : navigating
                        ? argument.endsWith(" summary")
                          ? t("Switch and summarize", "切换并总结")
                          : t("Switch branch", "切换分支")
                        : naming
                          ? target.provider === "rpi"
                            ? t("Rename RPi history", "更改 RPi 历史名称")
                            : t("Rename Pi history", "更改 Pi 历史名称")
                          : route.kind === "action" &&
                              route.entry.name === "tree" &&
                              !route.arguments.trim()
                            ? t("View tree", "查看会话树")
                            : route.kind === "action" &&
                                route.entry.name === "model" &&
                                piFamily &&
                                !route.arguments.trim()
                              ? t("Choose model", "选择模型")
                              : upload
                                ? t("Upload and send", "上传并发送")
                                : delivery
                                  ? t("Send as new turn", "作为新轮次发送")
                                  : t("Send", "发送")}
            </button>
          )}
        </footer>
      </div>
      {!readOnly && (
        <div className="conversation-status">
          <span>{t("Thinking display", "思考显示")}</span>
          <ThinkingModes t={t} compact />
          <PermissionMenu />
          {preference && (active || !ordinary) && (
            <small>
              {t(
                "Model choice applies to new messages only",
                "模型选择仅用于新消息",
              )}
            </small>
          )}
        </div>
      )}
    </>
  );
}
