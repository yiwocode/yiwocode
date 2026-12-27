import {
  commandHint,
  reviewUnavailable,
  fetchUnavailable,
} from "./commandHint";
import { turn, choices, textOnlyCommand } from "./structured";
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

export type BranchPreview = {
  generation: string;
  name: "fork" | "clear";
  source: "palette" | "draft";
};
type Props = {
  title: string;
  availability: Availability;
  branches: BranchPreview["name"][];
  fork: BranchPreview | undefined;
  previewFork: (request: BranchPreview | undefined) => void;
  queueNotice: ReactNode;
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
  title,
  queueNotice,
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
  const grokDraftOnly =
    target.provider === "grok" &&
    !active &&
    state.through > 0 &&
    !availability.has("turn.start");
  const projectFiles =
    target.provider === "codex" ||
    ((target.provider === "claude" ||
      target.provider === "pi" ||
      target.provider === "rpi") &&
      availability.has("input.projectFile"));
  const {
    draft,
    inputs = emptyInputs,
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
  const [details, inspect] = useState<boolean | string>(false);
  const [caret, move] = useState<number>();
  const [dismissed, dismiss] = useState<string>();
  const [selection, select] = useState<{ scope: string; index: number }>();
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
  const idle =
    ready &&
    !blocked &&
    !active &&
    !delivery &&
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
    if (target.provider === "claude" && availability.has("reasoning"))
      offered.push({
        id: "effort",
        name: "effort",
        source: "native",
        generation,
      });
    if (target.provider === "pi" && availability.has("agent.delegate"))
      offered.push({
        id: "subagent",
        name: "subagent",
        source: "native",
        generation,
      });
    if (
      (target.provider === "claude" || target.provider === "codex") &&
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
  const { items } = inputs;
  const upload = items.some((p) => "key" in p && p.upload === null);
  const [audience, show] = useState<Audience>();
  const [retry, refresh] = useState(0);
  const [notice, warn] = useState<string | typeof compactHint>("");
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
    target.provider === "pi" &&
    draft.startsWith("/subagent ") &&
    !active &&
    !delivery;
  const mode =
    route.kind === "action" &&
    choices.some(({ name }) => name === route.entry.id)
      ? route.entry.id
      : undefined;
  const info = availability.report?.claude;
  const mcp = info?.listing?.kind === "mcp" ? info.listing.tools : [];
  const output = mode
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
  const outputBlocked =
    !!unavailableName ||
    !!unavailableFetch ||
    unavailableReview ||
    (!!mode &&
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
  const payload = output
    ? "native" in output
      ? { content: [output.native] }
      : { ...content(output.prompt), overrides: output.choice }
    : child
      ? { ...content(draft), overrides: { subagent: true as const } }
      : content(draft);
  const oversized =
    !readOnly &&
    !!draft &&
    (child || output
      ? !fitsCommand(state, { type: "turn.start", payload })
      : !fitsTurn(state, draft, inputs));
  const [query, choose] = useState<string>();
  const [efforts, options] = useState<string[]>();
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
  function configure() {
    void run(async (signal) => {
      const model = await capabilities(user, project, state, signal);
      signal.throwIfAborted();
      options(model.efforts);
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
  function save(next: TurnInputs, clearEffortCommand = false) {
    const inputs =
      next.items.length || next.effort || next.invalid ? next : undefined;
    saved.save({
      composition: {
        ...saved.data.composition,
        inputs,
        ...(clearEffortCommand && { draft: "" }),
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
      if (target.provider !== "codex") throw new Failure(422);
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
  function branch() {
    previewFork(undefined);
    if (
      !project ||
      !fork ||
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
            id: "claude",
            model: target.model,
            revision: state.profileRevision,
          },
          {
            effort: target.effort,
            title:
              (fork.name === "clear"
                ? t("Fresh session", "新会话")
                : t("Branch", "分支")) +
              " · " +
              state.sid.slice(0, 8) +
              " · " +
              state.revision,
            forkFrom: {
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
      (entry.name === "fork" || entry.name === "clear") &&
      !/\s/u.test(draft.trim())
    ) {
      previewFork({ generation, name: entry.name, source: "draft" });
      return;
    }
    if (
      !completeOnly &&
      entry.name === "effort" &&
      !draft.trim().match(/\s/u)
    ) {
      configure();
      return;
    }
    if (
      !completeOnly &&
      inspections.some(({ name }) => name === entry.name) &&
      !/\s/u.test(draft.trim())
    ) {
      availability.inspect(entry.name);
      inspect(entry.name);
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
      (route.entry.id === "fork" || route.entry.id === "clear") &&
      !route.arguments.trim()
    ) {
      previewFork({ generation, name: route.entry.id, source: "draft" });
      return;
    }
    if (
      route.kind === "action" &&
      inspections.some(({ name }) => name === route.entry.id) &&
      !route.arguments.trim()
    ) {
      availability.inspect(route.entry.name);
      inspect(route.entry.name);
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
      route.entry.id === "effort" &&
      !route.arguments.trim()
    ) {
      configure();
      return;
    }
    if (grokDraftOnly || outputBlocked) return;
    if (draft.trim() === "/compact" && route.kind === "action") {
      warn(compactHint);
      return;
    }
    if (
      !ordinary &&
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
            : t(
                "Command unavailable here. Check /status or edit the draft. Nothing sent.",
                "此处无法执行该命令。请用 /status 核对或修改草稿。未发送。",
              ),
      );
      return;
    }
    if (availability.denied) {
      warn(reason("denied", t));
      return;
    }
    if (availability.report && availability.report.status !== "ready") {
      warn(reason(availability.report.status, t, agent));
      return;
    }

    if (oversized || (child && (hasItems || !delegation(draft)))) return;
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
          projectOnly={target.provider !== "codex"}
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
                (inputs === emptyInputs ? undefined : inputs)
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
              : t("New private branch", "新建私有分支")
          }
          cancel={() => {
            previewFork(undefined);
            focus();
          }}
        >
          <div className="palette-content">
            <h2>
              {fork.name === "clear"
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
            <p>
              {fork.name === "clear"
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
              {fork.name === "clear"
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
      {availability.report?.claude?.pending && (
        <p role="status">
          {t(
            "Branch prepared. Send the first message to save it in Claude Code.",
            "分支已准备。发送首条消息后 Claude Code 将保存分支。",
          )}
        </p>
      )}
      {efforts && (
        <Modal
          label={t("Turn settings", "本轮参数")}
          cancel={() => {
            options(undefined);
            focus();
          }}
        >
          <div className="palette-content">
            <h2>{t("Reasoning for this turn", "本轮推理强度")}</h2>
            <p>
              {agent} · {target.model} · {target.host} / {target.root}
            </p>
            <div id="palette-results">
              {["", ...efforts.filter((e) => e !== target.effort)].map((e) => (
                <button
                  key={e}
                  aria-pressed={e === inputs.effort}
                  data-selected={e === inputs.effort}
                  onClick={() => {
                    save(
                      { ...inputs, effort: e },
                      target.provider === "claude" &&
                        draft.trim() === "/effort",
                    );
                    options(undefined);
                    focus();
                  }}
                >
                  {e === "default" && target.provider === "claude"
                    ? t("Claude Code default", "Claude Code 默认值")
                    : e ||
                      t("Session default", "会话默认值") +
                        " · " +
                        target.effort}
                  {e === inputs.effort ? " ✓" : ""}
                </button>
              ))}
            </div>
            <div className="foot">
              <button
                onClick={() => {
                  options(undefined);
                  focus();
                }}
              >
                {t("Cancel", "取消")}
              </button>
            </div>
          </div>
        </Modal>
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
              {location.host} → {target.host} · {agent} · {target.model} ·{" "}
              {items.length} {t("selected", "项已选")}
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
        {!readOnly && child && !hasItems && (
          <div role="status">
            {t(
              "Allow one Pi subagent to receive this task only. Uses additional model quota.",
              "允许一个 Pi 子 Agent 仅接收本次任务，会额外使用模型额度。",
            )}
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
            target.provider === "pi" ||
            target.provider === "rpi"
              ? t(
                  "Use @ to include project text. Device files are unavailable.",
                  "用 @ 引用项目文本。当前不可添加设备文件。",
                )
              : target.provider !== "codex"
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
                <span>{describeCommand(entry.name, draft, t)}</span>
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
              typed !== undefined &&
              !e.nativeEvent.isComposing &&
              !composing.current &&
              e.nativeEvent.keyCode !== 229 &&
              !e.altKey &&
              !e.ctrlKey &&
              !e.metaKey &&
              !e.shiftKey
            ) {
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
                id="session-capabilities"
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
                  id="open-context"
                  aria-label={t("Choose context", "选择上下文")}
                  aria-haspopup="dialog"
                  onClick={() => choose("")}
                >
                  @
                </button>
                {target.provider === "codex" && (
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
            <div id="operation-search" />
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
              (target.provider === "claude" &&
                availability.has("reasoning"))) &&
            !readOnly ? (
              <button
                className="turn-effort"
                aria-label={t("Turn settings", "本轮参数")}
                aria-haspopup="dialog"
                disabled={busy}
                onClick={configure}
              >
                {agent} · {target.model} · {inputs.effort || target.effort}
                {inputs.effort && t(" · This turn", " · 仅本轮")} ▾
              </button>
            ) : (
              <>
                {agent} · {target.model} · {target.effort}
                {target.provider === "pi" ||
                target.provider === "rpi" ||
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
                  !ready || blocked || busy || inputs !== emptyInputs || !valid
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
              className="primary"
              disabled={
                !ready ||
                blocked ||
                busy ||
                inputs.invalid ||
                oversized ||
                outputBlocked ||
                missing ||
                (hasItems && !audience) ||
                !draft.trim() ||
                (child && (hasItems || !delegation(draft))) ||
                state.controls.blocksStart
              }
              onClick={send}
            >
              {upload
                ? t("Upload and send", "上传并发送")
                : delivery
                  ? t("Send as new turn", "作为新轮次发送")
                  : t("Send", "发送")}
            </button>
          )}
        </footer>
      </div>
    </>
  );
}
