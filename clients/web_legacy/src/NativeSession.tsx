import { ReadGrants, AllowFile } from "./ReadGrants";
import { reason, useCapabilities } from "./Capabilities";
import { EnterHelp } from "./Preferences";
import { NativeSetup } from "./NativeSetup";
import { printable } from "./Markdown";
import { Messages } from "./Transcript";
import { DisplayPanel } from "./DisplayPanel";
import { Pane, PaneButtons, Icon } from "./Workbench";
import { useContext } from "react";
import type { Display } from "./display";
import {
  useEffect,
  useCallback,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import type { Copy } from "./Access";
import type { Identity } from "./api";
import { fitsCommand, validAnswer, type Action } from "./commands";
import { restoreTurnFocus, useTurnControl } from "./useTurnControl";
import { NativeComposer, type BranchPreview } from "./NativeComposer";
import { createPortal } from "react-dom";
import { Navigator, sessionTitle } from "./Navigator";
import { emptyInputs, limits } from "./turnInputs";
import { ReplyChanges } from "./LineReview";
import { ReviewPane } from "./FileReview";
import { reviewRoute, useReviewTabs } from "./reviewRoute";
import { useReading } from "./useReading";
import type { Drafts, SessionDraft } from "./drafts";
import { errorHint } from "./locale";
import { agentNames } from "./native";
import { earlier, type Timeline } from "./replay";
import { library, type Library } from "./sessions";
import "./conversation.css";

type Props = {
  fromAlert: boolean;
  state: Timeline;
  display: Display | undefined;
  loadEarlier: (n: number) => void;
  target: NonNullable<Timeline["native"]>;
  t: Copy;
  user: Identity;
  submit: (action: Action) => void;
  ready: boolean;
  connected: boolean;
  hash: string;
  seen: Map<string, number>;
  retain: (sessions: Library["sessions"]) => void;
  drafts: Drafts;
  saved: SessionDraft;
  draft: string;
  unconfirmed:
    { value: string; command: string; compact?: boolean } | undefined;
  blocked: boolean;
  discard: (index?: number) => void;
  restore: (index: number) => void;
  unsent: SessionDraft["data"]["composition"]["unsent"];
  edit: (value: string) => void;
  composer: RefObject<HTMLTextAreaElement | null>;
  home: () => void;
  add: () => void;
  refresh: () => void;
  checkReceipt: (kind: "draft" | "status") => void;
  dismiss: () => void;
  notice: {
    code: string;
    command: string;
    request?: string;
    recovered?: boolean;
    conflict: boolean;
    refused?: boolean;
    resourceRefused?: boolean;
    grokRefused?: boolean;
  } | null;
  children: ReactNode;
  handoff: ReactNode;
  transferPicker: import("./Handoff").TransferPicker;
};

const preference = "yiwo.sidebar";
function isCollapsed() {
  try {
    return sessionStorage.getItem(preference) === "collapsed";
  } catch {
    return false;
  }
}

type Controls = Pick<
  Props,
  "state" | "target" | "ready" | "submit" | "composer" | "t" | "user"
>;

function Decision({
  state,
  target,
  ready,
  submit,
  composer,
  t,
  user,
}: Controls) {
  const [later, defer] = useState(false);
  const { approval, detail, canAllow } = state.controls;
  if (!approval || !detail || state.active?.state !== "waiting_approval")
    return null;
  const [actor, client] = state.active.source.split(" · ")[0]!.split("/");
  function decide(decision: "allow" | "deny") {
    if (!approval || !ready) return;
    submit({
      type: "approval.respond",
      payload: { approvalId: approval, decision },
    });
    composer.current?.focus();
  }
  if (later)
    return (
      <button onClick={() => defer(false)}>
        {t("Review request", "查看请求")}
      </button>
    );
  return (
    <section tabIndex={-1} className="codex-decision">
      <strong>{t("Decision needed", "等待你决定")}</strong>
      <div>
        <div>
          {t("Requested by ", "发起人 ")}
          {printable(user.username)} · {client}
          <small>{actor}</small>
          {t("Requesting model", "请求模型")}{" "}
          <bdi>{state.active.turnModel ?? target.model}</bdi>
        </div>
        <div>
          {target.host} / {target.root} ·{" "}
          {canAllow &&
          target.provider === "claude" &&
          /^Claude Code · Web(?:Search|Fetch) · /u.test(detail)
            ? t(
                "Sends the request below to an external service.",
                "会将下方请求发送给外部服务。",
              )
            : canAllow
              ? target.provider === "claude" &&
                detail.startsWith("Claude Code · ReportFindings · ")
                ? t(
                    "Shares this report with the current model.",
                    "将这份报告发送给当前模型。",
                  )
                : target.provider === "claude" &&
                    detail.startsWith("Claude Code · ScheduleWakeup · ")
                  ? t(
                      "Schedules one follow-up in this turn. Additional model usage applies.",
                      "本轮安排一次后续请求，将增加模型用量。",
                    )
                  : (target.provider === "rpi" &&
                        detail.includes("\nHost access · ")) ||
                      (target.provider === "pi" &&
                        detail.split("\n")[1]?.startsWith("Host access · "))
                    ? t(
                        "Runs on the host. May access other files and the network.",
                        "在主机上运行，可能访问其他文件和网络。",
                      )
                    : (target.provider === "claude" &&
                          detail.startsWith("Claude Code · Read\n")) ||
                        (target.provider === "rpi" &&
                          detail.startsWith("RPi · read\n")) ||
                        (target.provider === "pi" &&
                          detail.split("\n")[1]?.startsWith("Read "))
                      ? t(
                          "Shares the requested file content with this model.",
                          "会向当前模型发送请求的文件内容。",
                        )
                      : target.provider === "pi" &&
                          detail.split("\n")[1] ===
                            "Search the workspace (read-only)"
                        ? t(
                            "Shares search results with this model.",
                            "将搜索结果发送给当前模型。",
                          )
                        : t(
                            "This operation may run code or change files.",
                            "该操作可能执行代码或修改文件。",
                          )
              : t(
                  "This operation cannot be authorized here.",
                  "无法在此授权该操作。",
                )}
        </div>
        <pre>{printable(detail)}</pre>
      </div>
      <footer>
        <button
          onClick={() => {
            defer(true);
            composer.current?.focus();
          }}
        >
          {t("Later", "稍后")}
        </button>
        <button disabled={!ready} onClick={() => decide("deny")}>
          {t("Deny", "拒绝")}
        </button>
        {canAllow && <AllowFile />}
        {canAllow && (
          <button
            disabled={!ready}
            className="primary"
            onClick={() => decide("allow")}
          >
            {t("Allow once", "仅允许本次")}
          </button>
        )}
      </footer>
    </section>
  );
}

function Question({
  state,
  t,
  saved,
  composer,
  ready,
  submit,
}: Controls & Pick<Props, "saved">) {
  const input = state.controls.input!;
  const turnId = state.active!.turnId;
  const [open, show] = useState(false);
  const [value, edit] = useState(() =>
    saved.answer?.id === input.id && saved.answer.turnId === turnId
      ? saved.answer.value
      : "",
  );
  const action = {
    type: "input.respond",
    payload: { inputId: input.id, value },
  } as const;
  const valid =
    validAnswer(value, input.questionCount, input.replyFormat) &&
    fitsCommand(state, action);
  const format = input.replyFormat;
  const choices =
    format?.kind === "select"
      ? format.options
      : format?.kind === "confirm"
        ? ["yes", "no"]
        : undefined;
  function update(value: string) {
    edit(value);
    saved.answer = { id: input.id, turnId, value };
  }
  function later() {
    show(false);
    queueMicrotask(() => composer.current?.focus({ preventScroll: true }));
  }
  return (
    <section tabIndex={-1} className="codex-decision question">
      <strong>
        {state.native?.provider === "claude"
          ? t(
              "Claude Code is waiting for an answer",
              "Claude Code 正在等待回答",
            )
          : state.native?.provider === "rpi"
            ? t(
                "RPi extension is waiting for an answer",
                "RPi 扩展正在等待回答",
              )
            : state.native?.provider === "pi"
              ? t(
                  "Pi extension is waiting for an answer",
                  "Pi 扩展正在等待回答",
                )
              : t("Codex is waiting for an answer", "Codex 正在等待回答")}
      </strong>
      <pre>{printable(input.prompt)}</pre>
      {open ? (
        <>
          <label>
            {t("Your answer", "本轮回答")}
            {choices ? (
              <select
                autoFocus
                value={value}
                onChange={(e) => update(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") later();
                }}
              >
                <option value="">{t("Choose an answer", "请选择回答")}</option>
                {choices.map((s) => (
                  <option key={s} value={s}>
                    {printable(s)}
                  </option>
                ))}
              </select>
            ) : (
              <textarea
                autoFocus
                autoComplete="off"
                value={value}
                rows={
                  format?.kind === "editor"
                    ? 5
                    : Math.min(input.questionCount, 4)
                }
                onKeyDown={(e) => {
                  if (e.key === "Escape" && !e.nativeEvent.isComposing) later();
                }}
                onChange={(e) => update(e.target.value)}
              />
            )}
          </label>
          <small>
            {choices && state.native?.provider === "claude"
              ? t(
                  "Your choice goes to the MCP service. Check the result recipient above.",
                  "选择将发送给 MCP 服务。请核对上方说明的结果接收方。",
                )
              : choices
                ? t(
                    "This answers the extension only. Workspace permissions are separate.",
                    "仅回复扩展，工作区操作需另行审批。",
                  )
                : format?.kind === "editor"
                  ? t(
                      "Multiple lines allowed, 4096 bytes total. Do not enter credentials.",
                      "允许多行，合计最多 4096 字节。请勿输入凭证。",
                    )
                  : t(
                      `One nonblank line per question (${input.questionCount}), 4096 bytes total. Do not enter credentials.`,
                      `每题一行非空回答（共 ${input.questionCount} 题），合计最多 4096 字节。请勿输入凭证。`,
                    )}
          </small>
          <footer>
            <button onClick={later}>{t("Answer later", "稍后回答")}</button>
            <button
              className="primary"
              disabled={!ready || !valid}
              onClick={() => {
                submit(action);
                later();
              }}
            >
              {t("Reply to question", "回复问题")}
            </button>
          </footer>
        </>
      ) : (
        <button onClick={() => show(true)}>
          {t("Answer question", "回答问题")}
        </button>
      )}
    </section>
  );
}

function Interrupt({ state, target, ready, submit, t, composer }: Controls) {
  const turnControl = useTurnControl(composer);
  const modal = useRef<HTMLDialogElement>(null);
  const live = state.active;
  if (
    !live ||
    ![
      "running",
      "accepted",
      "dispatched",
      "waiting_approval",
      "waiting_input",
    ].includes(live.state)
  )
    return null;
  const turnId = live.turnId;
  return (
    <>
      <button
        ref={turnControl}
        disabled={!ready}
        onClick={() => modal.current?.showModal()}
      >
        {t("Interrupt", "中断")}
      </button>
      <dialog
        ref={modal}
        aria-labelledby="interrupt-title"
        onClose={(e) => restoreTurnFocus(composer, e.currentTarget)}
      >
        <h2 id="interrupt-title">{t("Interrupt this turn?", "中断本轮？")}</h2>
        <p>
          {agentNames[target.provider]} · {target.host} / {target.root}
        </p>
        <code>
          {t("Turn", "轮次")} · {turnId}
        </code>
        <p>
          {target.provider === "acp"
            ? t(
                "Ask the ACP peer to stop and wait for confirmation.",
                "请求 ACP 对端停止并等待确认。",
              )
            : target.provider === "grok"
              ? t(
                  "Ask Grok to stop. An unconfirmed result needs review before you continue.",
                  "请求 Grok 停止。若未确认结果，请先核对再继续。",
                )
              : target.provider === "agy"
                ? t(
                    "Ask AGY to stop. An unconfirmed result needs review before you continue.",
                    "请求 AGY 停止。若未确认结果，请先核对再继续。",
                  )
                : target.provider === "claude"
                  ? t(
                      "Stop Claude Code. Saved changes will remain.",
                      "停止 Claude Code。已保存的改动会保留。",
                    )
                  : target.provider === "rpi" || target.provider === "pi"
                    ? t(
                        `This asks ${agentNames[target.provider]} to stop. Changes already made will remain.`,
                        `将要求 ${agentNames[target.provider]} 停止，已产生的修改会保留。`,
                      )
                    : t(
                        "This asks Codex to stop. Changes already made will remain.",
                        "将要求 Codex 停止执行。已产生的修改会保留。",
                      )}
        </p>
        {state.controls.queue.length > 0 && (
          <p>
            {t("Queued messages will remain in the queue.", "排队消息将保留。")}
          </p>
        )}
        <footer>
          <button
            data-turn-focus
            ref={turnControl}
            onClick={() => modal.current?.close()}
          >
            {t("Cancel", "取消")}
          </button>
          <button
            ref={turnControl}
            className="primary"
            disabled={!ready}
            onClick={() => {
              if (!ready) return;
              modal.current?.close();
              submit({ type: "turn.interrupt", payload: { turnId } });
            }}
          >
            {t("Confirm interrupt", "确认中断")}
          </button>
        </footer>
      </dialog>
    </>
  );
}

function phase(state: string, t: Copy, agent: string) {
  switch (state) {
    case "cancelling":
      return t(`Waiting for ${agent} to stop…`, `等待 ${agent} 停止…`);
    case "waiting_approval":
      return t("Awaiting approval", "等待审批");
    case "waiting_input":
      return t("Awaiting input", "等待回答");
    case "accepted":
      return t("Accepted", "已受理");
    case "running":
      return t("Running…", "运行中…");
    case "unknown":
      if (agent === "Claude Code")
        return t(
          "Outcome unknown. Check Claude Code history on the host and review file changes. Do not resend.",
          "结果未知。请核对主机上的 Claude Code 历史与文件变更，不要重发。",
        );
      if (agent === "ACP")
        return t(
          "Outcome unknown. Check the peer on the host. Do not resend. Start a new private session for new work.",
          "结果未知。请核对主机上的 ACP 对端，不要重发。新任务请新建私有会话。",
        );
      if (agent === "Grok" || agent === "AGY" || agent === "Pi")
        return t(
          `Outcome unknown. Check ${agent} history on the host. Do not resend. Start a new private session for new work.`,
          `结果未知。请在主机上核对 ${agent} 历史，不要重发。新任务请新建私有会话。`,
        );
      return t(
        "Outcome unknown. Check the turn and workspace before continuing.",
        "结果未知。请核对本轮及工作区后再继续。",
      );
    default:
      return state;
  }
}

const ignoreManagement = () => undefined;
export function NativeSession(props: Props) {
  const {
    state,
    target,
    user,
    composer,
    home,
    add,
    refresh,
    t,
    connected,
    notice,
    children,
    hash,
    seen,
    retain,
    unconfirmed,
    unsent,
  } = props;
  const { active, shared, archived, sid } = state;
  // A host restart can invalidate the workspace without changing its revision.
  const missingTarget = notice?.refused && notice.code === "NOT_FOUND";
  const availability = useCapabilities(
    user,
    state,
    connected,
    missingTarget ? notice.command : undefined,
  );
  const composition = props.saved.data.composition;
  // A cached Ready result predating the refusal cannot prove recovery.
  const serviceRefusal = useRef<string | null>(null);
  useEffect(() => {
    if (
      target.provider !== "pi" ||
      !notice?.refused ||
      notice.code !== "UNSUPPORTED_CAPABILITY" ||
      notice.resourceRefused ||
      composition.inputs?.modelForTurn
    ) {
      serviceRefusal.current = null;
      return;
    }
    const status = availability.report?.status;
    if (
      status === "unsupported" ||
      status === "missingModel" ||
      status === "signedOut" ||
      status === "unsupportedLogin"
    ) {
      serviceRefusal.current = notice.command;
    } else if (
      status === "ready" &&
      serviceRefusal.current === notice.command
    ) {
      serviceRefusal.current = null;
      props.dismiss();
    }
  }, [
    target.provider,
    notice,
    composition.inputs?.modelForTurn,
    availability.report,
    props.dismiss,
  ]);
  const prior = earlier(state);
  const agent = agentNames[target.provider];
  const readOnly = shared || archived;
  const [catalog, setCatalog] = useState<Library>();
  const [collapsed, collapse] = useState(isCollapsed);
  const profiles = useRef<HTMLDialogElement>(null);
  const [configuring, configure] = useState(false);
  const [menu, showMenu] = useState(false);
  const [busy, wait] = useState(false);
  const [capabilityView, setCapabilityView] = useState<boolean | string>(false);
  function inspect(next: boolean | string) {
    // A resident ACP process may exit without changing the session revision.
    if (
      next &&
      !capabilityView &&
      target.provider === "acp" &&
      !availability.loading &&
      !availability.denied
    )
      availability.refresh();
    setCapabilityView(next);
  }
  const [fork, previewFork] = useState<BranchPreview>();
  const [branch, setBranch] = useState<string>();
  const trigger = useRef<HTMLButtonElement>(null);
  const pane = useContext(Pane);
  const [choosePane, choosing] = useState(false);
  const splitDialog = useRef<HTMLDialogElement>(null);
  const menuHost = !pane.secondary && document.getElementById("session-menu");
  const closeMenu = useCallback(() => {
    showMenu(false);
    trigger.current?.focus({ preventScroll: true });
  }, []);
  const details = useRef<HTMLDialogElement>(null);
  const { log, unread, latest, focusRequest } = useReading(
    state,
    props.saved,
    composer,
  );
  useEffect(() => {
    if (props.fromAlert) focusRequest();
  }, []);
  useEffect(() => {
    const answer = props.saved.answer;
    if (
      answer &&
      (answer.id !== state.controls.input?.id ||
        answer.turnId !== active?.turnId)
    )
      delete props.saved.answer;
  }, [props.saved, state.controls.input?.id, active?.turnId]);
  const tabs = useReviewTabs(
    sid,
    hash,
    user,
    state.bindingId,
    props.saved.review,
    connected,
  );
  const mode = !shared && reviewRoute(hash)?.mode;
  const chat = "#session/" + sid;
  useEffect(() => {
    const layout = matchMedia("(max-width:900px)");
    function resized() {
      if (!layout.matches) showMenu(false);
    }
    layout.addEventListener("change", resized);
    return () => layout.removeEventListener("change", resized);
  }, []);
  useEffect(() => {
    let live = true;
    let timer: number;
    async function poll() {
      if (!navigator.onLine) {
        timer = window.setTimeout(poll, 2200);
        return;
      }
      const next = await library(user).catch(() => undefined);
      if (!live) return;
      if (next) retain(next.sessions);
      if (next || navigator.onLine) setCatalog(next);
      timer = window.setTimeout(poll, document.hidden ? 6000 : 2200);
    }
    void poll();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [user, retain]);
  const session = catalog?.sessions.find((item) => item.id === sid);
  const project =
    session &&
    catalog?.projects.find((item) =>
      session.projectId
        ? item.id === session.projectId
        : item.workspaceId === session.workspaceId,
    );
  const workspace =
    session?.projectId && project
      ? { ...project, managed: true, workspaceId: session.workspaceId }
      : project;
  const branches: BranchPreview["name"][] = [];
  if (
    props.ready &&
    !props.blocked &&
    !state.controls.blocksStart &&
    !active &&
    !shared &&
    !archived &&
    !composition.submitted &&
    !busy &&
    workspace
  ) {
    if (
      (target.provider === "codex" || target.provider === "grok") &&
      availability.has("session.fork")
    )
      branches.push("fork");
    if (
      target.provider === "claude" &&
      availability.report?.claude?.resumed &&
      availability.has("session.fork")
    ) {
      branches.push("fork");
      if (
        availability.has("display.clear") &&
        availability.report.claude.sessionActions.includes("clear")
      )
        branches.push("clear");
    }
    if (
      (target.provider === "pi" || target.provider === "rpi") &&
      availability.report?.tree
    ) {
      if (availability.has("session.clone")) branches.push("clone");
      if (
        availability.has("session.fork") &&
        availability.report.tree.nodes.some((n) =>
          target.provider === "rpi" ? n.canFork : n.kind === "assistant",
        )
      )
        branches.push("fork");
    }
  }
  const projectName = project ? printable(project.name) : target.root;
  if (session?.projectId && target.root !== "yiwo-" + session.workspaceId)
    return (
      <section className="setup">
        <p role="alert">
          {t(
            "The session directory does not match its worktree. Reopen the session after checking access.",
            "会话目录与工作树不匹配。请核对权限后重新打开会话。",
          )}
        </p>
        <button onClick={home}>{t("Back to projects", "返回项目")}</button>
      </section>
    );
  const modelRefused =
    (target.provider === "pi" || target.provider === "codex") &&
    composition.inputs?.modelForTurn &&
    notice?.refused &&
    notice.code === "UNSUPPORTED_CAPABILITY";
  const warning = notice && (
    <div role="alert">
      {notice.grokRefused ? (
        <>
          {t(
            "Not sent to Grok. Check the current turn, login and history. If the login changed, start a new session. If the source changed, create a new branch.",
            "未发送给 Grok。请检查当前轮次、登录和历史。更换登录后请新建会话，原会话有变化时请重新创建分支。",
          )}
          <button
            onClick={() => {
              availability.refresh();
              inspect(true);
            }}
          >
            {t("Recheck /status", "复查 /status")}
          </button>
        </>
      ) : missingTarget && !notice.recovered ? (
        t(
          "The requested resource could not be found.",
          "找不到本次请求所需的资源。",
        )
      ) : modelRefused ? (
        t(
          "Check the one-turn model and inputs. In Turn settings, reselect a model or use the session default.",
          "请核对本轮模型和输入。在本轮设置中重选模型或恢复会话默认值。",
        )
      ) : notice.resourceRefused && notice.code === "INVALID_ARGUMENT" ? (
        t(
          "Check the arguments. The expanded prompt must contain text and fit within 64 KiB.",
          "请核对参数。展开后的提示需有正文且不超过 64 KiB。",
        )
      ) : notice.resourceRefused ? (
        <>
          {t(
            "Host resource changed or unavailable. Check the selection before resending.",
            "主机资源已变更或不可用，请重新核对后再发送。",
          )}
          <button
            onClick={() => {
              availability.refresh();
              props.dismiss();
            }}
          >
            {t("Refresh resources", "刷新资源")}
          </button>
        </>
      ) : target.provider === "agy" &&
        notice.refused &&
        notice.code === "UNSUPPORTED_CAPABILITY" ? (
        <>
          {availability.report?.agyRole?.state === "missing" ||
          availability.report?.agyRole?.state === "unavailable"
            ? reason(
                availability.report.status,
                t,
                agent,
                undefined,
                availability.report.agyRole.state,
              )
            : t(
                "Check the original AGY login, model and role on the host before sending.",
                "发送前请核对主机上的原 AGY 登录、模型和角色。",
              )}
          <button
            onClick={() => {
              availability.refresh();
              inspect(true);
            }}
          >
            {t("Recheck /status", "复查 /status")}
          </button>
        </>
      ) : (target.provider === "pi" ||
          target.provider === "rpi" ||
          target.provider === "codex") &&
        notice.code === "UNSUPPORTED_CAPABILITY" ? (
        t(
          "Check the original service address, API, login and model, then recheck /status before retrying.",
          "请核对原服务地址、API、登录和模型，复查 /status 后再试。",
        )
      ) : (
        errorHint(notice.code, t)
      )}{" "}
      {notice.grokRefused
        ? null
        : notice.recovered
          ? t(
              "Message not sent. Your draft was kept.",
              "消息未发送，已保留草稿。",
            )
          : notice.refused && !notice.conflict
            ? t("Request refused.", "请求被拒绝。")
            : notice.conflict && notice.request
              ? notice.request === state.controls.approval ||
                notice.request === state.controls.input?.id
                ? t(
                    "The session changed. Review the current request.",
                    "会话已变化。请核对当前请求。",
                  )
                : t(
                    "Already handled or expired. Check the current turn.",
                    "请求已处理或过期，请核对当前轮次。",
                  )
              : notice.conflict
                ? t(
                    "Request expired. Check the current turn.",
                    "请求已过期，请核对当前轮次。",
                  )
                : t(
                    "Result unconfirmed. Check activity before retrying.",
                    "结果未确认。重试前请核对活动。",
                  )}
      {notice.refused || notice.conflict ? (
        <button onClick={props.dismiss}>{t("Dismiss", "关闭提示")}</button>
      ) : (
        unconfirmed?.command !== notice.command && (
          <>
            <code>{notice.command}</code>
            <button onClick={() => props.checkReceipt("status")}>
              {t("Check status", "核对状态")}
            </button>
          </>
        )
      )}
    </div>
  );
  const empty =
    !active && !state.through && !state.messages.length && !readOnly;
  return (
    <ReadGrants user={user} state={state} t={t} ready={props.ready}>
      {workspace && !readOnly && (
        <>
          <button
            hidden
            data-action="session-profiles"
            onClick={() => {
              configure(true);
              profiles.current?.showModal();
            }}
          />
          <dialog
            className="policy"
            aria-label={t("Agent and model profiles", "Agent 与模型配置")}
            ref={profiles}
            onClose={() => {
              configure(false);
              composer.current?.focus({ preventScroll: true });
            }}
          >
            {configuring && (
              <NativeSetup
                user={user}
                t={t}
                target={workspace}
                allowCreate
                profilesOnly={target.provider}
                branch={branch ?? null}
                overlap
                managing={ignoreManagement}
                opened={(next) => {
                  profiles.current?.close();
                  location.hash = "#session/" + next.sid;
                }}
                checkSessions={home}
                denied={() => {
                  profiles.current?.close();
                  refresh();
                }}
                cancel={() => profiles.current?.close()}
              />
            )}
          </dialog>
        </>
      )}
      {menuHost &&
        createPortal(
          <button
            aria-expanded={menu}
            ref={trigger}
            aria-label={t("Menu", "菜单")}
            onClick={() => showMenu(true)}
          >
            {t("Menu", "菜单")}
          </button>,
          menuHost,
        )}
      <div className="crumb">
        <button
          className="collapse"
          aria-label={
            collapsed
              ? t("Expand sidebar", "展开侧栏")
              : t("Collapse sidebar", "收起侧栏")
          }
          aria-expanded={!collapsed}
          onClick={() => {
            collapse(!collapsed);
            try {
              sessionStorage.setItem(
                preference,
                collapsed ? "open" : "collapsed",
              );
            } catch {
              /* In-memory choice only. */
            }
          }}
        >
          <Icon name="rail" />
        </button>
        {project ? (
          <a
            href={
              "#project/" +
              project.id +
              (session?.projectId ? "/new/" + session.workspaceId : "")
            }
            rel="noopener"
          >
            {projectName}
          </a>
        ) : (
          <bdi>{projectName}</bdi>
        )}{" "}
        ›
        <strong>
          {session
            ? sessionTitle(session, projectName)
            : empty
              ? t("New session", "新会话")
              : agent}
        </strong>
        <div className="session-switch" />
        <PaneButtons
          t={t}
          choose={() => {
            choosing(true);
            splitDialog.current?.showModal();
          }}
        />
        <dialog
          className="split-select"
          ref={splitDialog}
          onClose={() => choosing(false)}
          aria-label={t("Open beside", "并排打开")}
        >
          <button onClick={() => splitDialog.current?.close()}>
            {t("Cancel", "取消")}
          </button>
          <h2>{t("Open beside", "并排打开")}</h2>
          {choosePane &&
            catalog?.sessions
              .filter((item) => item.id !== sid)
              .map((item) => (
                <button
                  key={item.id}
                  onClick={() => {
                    pane.open(item.id);
                    splitDialog.current?.close();
                  }}
                >
                  {item.title} · {item.model} · {item.id.slice(0, 8)}
                </button>
              ))}
          {catalog && !catalog.sessions.some((item) => item.id !== sid) && (
            <p>
              {t(
                "Create a second session to use split view.",
                "新建另一段会话后即可分栏。",
              )}
            </p>
          )}
        </dialog>
        {branch && session && project && (
          <a
            className="branch"
            rel="noopener"
            href={
              "#project/" + project.id + "/worktrees/" + session.workspaceId
            }
            title={t("Choose worktree", "选择工作树")}
          >
            <bdi>{printable(branch)}</bdi>
          </a>
        )}
        <span role="status" data-connected={connected}>
          <i aria-hidden="true">{connected ? "●" : "◌"}</i>
          <span>
            {connected
              ? t("Connected", "已连接")
              : t("Syncing or offline", "同步中或离线")}
          </span>
        </span>
      </div>
      <div className="session-layout" data-review={mode || undefined}>
        <Navigator
          user={user}
          t={t}
          catalog={catalog}
          state={state}
          add={add}
          collapsed={collapsed}
          menu={menu}
          closeMenu={closeMenu}
          composer={composer}
          seen={seen}
          readThrough={props.saved.data.reading?.through ?? state.through}
          drafts={props.drafts}
          branch={setBranch}
          branchActions={branches.map((name) => ({
            name,
            open: () =>
              previewFork({
                name,
                source: "palette",
                generation: availability.report?.generation ?? state.bindingId,
              }),
          }))}
          hostActions={
            props.ready &&
            !props.blocked &&
            !state.controls.blocksStart &&
            !state.archived &&
            !state.shared &&
            !active &&
            (target.provider === "pi" || target.provider === "rpi") &&
            !composition.submitted
              ? Array.from(
                  new Set([
                    ...(availability.report?.resources?.map((r) => r.kind) ??
                      []),
                    ...(availability.has("extension.list")
                      ? ["extension" as const]
                      : []),
                    ...(availability.has("session.summarizeForBugReport")
                      ? ["bug-summary" as const]
                      : []),
                    ...(availability.has("session.shellCommand")
                      ? ["bash" as const]
                      : []),
                    ...(availability.has("session.export")
                      ? ["export" as const]
                      : []),
                    ...(availability.has("session.name.set")
                      ? ["rename" as const]
                      : []),
                  ]),
                ).map((kind) => ({
                  kind,
                  open: () => {
                    const prefix = "/" + kind + " ";
                    const keep = props.draft.startsWith(prefix);
                    if (!keep)
                      props.edit(
                        prefix +
                          (props.draft
                            ? (kind === "extension" ||
                              kind === "bug-summary" ||
                              kind === "bash" ||
                              kind === "rename" ||
                              kind === "export"
                                ? ""
                                : " ") + props.draft
                            : ""),
                      );
                    queueMicrotask(() => {
                      composer.current?.focus({ preventScroll: true });
                      if (!keep)
                        composer.current?.setSelectionRange(
                          prefix.length,
                          prefix.length,
                        );
                    });
                  },
                }))
              : undefined
          }
          subagent={
            props.ready &&
            !props.blocked &&
            !state.controls.blocksStart &&
            !state.archived &&
            !state.shared &&
            !active &&
            (target.provider === "pi" || target.provider === "codex") &&
            availability.has("agent.delegate") &&
            !composition.submitted
              ? () => {
                  if (!props.draft.startsWith("/subagent "))
                    props.edit("/subagent " + props.draft);
                  queueMicrotask(() =>
                    composer.current?.focus({ preventScroll: true }),
                  );
                }
              : undefined
          }
          tree={
            availability.report?.tree &&
            availability.has("session.tree") &&
            !state.archived &&
            !state.shared
              ? () => inspect("tree")
              : undefined
          }
          piIdle={
            props.ready &&
            !props.blocked &&
            !state.controls.blocksStart &&
            !state.archived &&
            !state.shared &&
            !active &&
            (target.provider === "pi" || target.provider === "rpi") &&
            availability.has("turn.start")
              ? availability.has("model.set")
                ? "model"
                : availability.has("reasoning")
                  ? "effort"
                  : "ready"
              : undefined
          }
          compact={
            props.ready &&
            !props.blocked &&
            !state.controls.blocksStart &&
            !active &&
            (target.provider === "claude" ||
              target.provider === "codex" ||
              target.provider === "pi" ||
              target.provider === "rpi" ||
              target.provider === "grok") &&
            availability.has("session.compact.start")
              ? () => {
                  props.submit({
                    type: "turn.start",
                    payload: {
                      content: [{ type: "native_command", name: "compact" }],
                    },
                  });
                  queueMicrotask(() =>
                    composer.current?.focus({ preventScroll: true }),
                  );
                }
              : undefined
          }
        />
        <div className="thread">
          <div className="thread-actions">
            <bdi>
              {target.host} / {target.root}
            </bdi>
            <a
              href={chat}
              rel="noopener"
              aria-current={!mode ? "page" : undefined}
            >
              {t("Chat", "对话")}
            </a>
            {!shared && (
              <>
                <a
                  href={tabs.files}
                  rel="noopener"
                  aria-current={mode === "files" ? "page" : undefined}
                >
                  {t("Files", "文件")}
                </a>
                <a
                  href={tabs.review}
                  rel="noopener"
                  aria-current={mode === "review" ? "page" : undefined}
                >
                  {t("Changes", "变更")}
                </a>
              </>
            )}
            {props.handoff}
            <button
              aria-label={t("Session details", "会话详情")}
              onClick={() => details.current?.showModal()}
            >
              •••
            </button>
          </div>
          <dialog ref={details} aria-label={t("Session details", "会话详情")}>
            <button onClick={() => details.current?.close()}>
              {t("Close", "关闭")}
            </button>
            <p>
              {t("Session", "会话")} ·{" "}
              <code data-testid="session-id">{sid}</code>
            </p>
            <p>
              {state.profile}@{state.profileRevision} · {state.bindingId}
            </p>
            <p data-testid="cursor">
              {t("Through event", "已同步事件")} {state.through}
            </p>
            <button onClick={refresh}>{t("Reconnect", "重新连接")}</button>
            {children}
          </dialog>
          {!connected && (
            <button className="reconnect" onClick={refresh}>
              {t("Reconnect", "重新连接")}
            </button>
          )}
          <div
            ref={log}
            className={"thread-log" + (empty ? " empty" : "")}
            role="region"
            tabIndex={0}
            aria-label={t("Activity", "活动")}
          >
            {prior && (
              <button
                className="older"
                disabled={!connected}
                onClick={() => props.loadEarlier(prior)}
              >
                {t("Load older activity", "加载更早的活动")}
              </button>
            )}
            {empty ? (
              <div>
                <span>{t("New session", "新会话")}</span>
                <h2>
                  {t("What would you like to do in ", "想在 ")}
                  {projectName}
                  {t("?", " 中完成什么？")}
                </h2>
                <p>
                  {agent} · {target.host} / {target.root}
                </p>
              </div>
            ) : (
              <Messages
                thinking={
                  connected && !shared && !archived
                    ? props.display?.thinking
                    : undefined
                }
                messages={state.messages}
                activity={state.activity}
                agent={agent}
                awaitingApproval={
                  target.provider === "pi" &&
                  active?.state === "waiting_approval"
                }
                activeTurn={
                  connected && active?.state !== "unknown"
                    ? active?.turnId
                    : undefined
                }
                model={target.model}
                origin={` · ${state.profile}@${state.profileRevision} · ${target.provider} · ${state.bindingId}`}
                composer={composer}
                saved={props.saved}
                t={t}
              />
            )}
            {!active &&
              !shared &&
              connected &&
              !readOnly &&
              (target.provider === "codex" ||
                target.provider === "agy" ||
                target.provider === "grok" ||
                target.provider === "claude" ||
                target.provider === "pi" ||
                target.provider === "rpi") && (
                <ReplyChanges
                  t={t}
                  activity={state.activity}
                  latest={state.messages.at(-1)?.turnId}
                  href={chat + "/review/turn/"}
                />
              )}
            {active && (
              <span role="status">
                {phase(active.state, t, agent)}
                {active.state === "unknown" &&
                  target.provider === "claude" &&
                  connected &&
                  project &&
                  session &&
                  !readOnly && (
                    <>
                      {" "}
                      <a href={tabs.review}>
                        {t("Review file changes", "核对文件变更")}
                      </a>{" "}
                      <a
                        href={
                          "#project/" +
                          project.id +
                          (session.projectId
                            ? "/new/" + session.workspaceId
                            : "")
                        }
                      >
                        {t(
                          "New private session for new work",
                          "新任务请新建私有会话",
                        )}
                      </a>
                    </>
                  )}
              </span>
            )}
            {!readOnly && (
              <Decision
                key={JSON.stringify([
                  "approval",
                  active?.turnId,
                  state.controls.approval,
                ])}
                {...props}
              />
            )}
            {!readOnly &&
              (target.provider === "codex" ||
                target.provider === "claude" ||
                target.provider === "pi" ||
                target.provider === "rpi") &&
              active?.state === "waiting_input" &&
              state.controls.input && (
                <Question
                  key={JSON.stringify([
                    "input",
                    active.turnId,
                    state.controls.input.id,
                  ])}
                  {...props}
                />
              )}
          </div>
          {state.controls.input && (
            <div className="answer-hint">
              {t(
                "Your ordinary draft is saved separately.",
                "普通草稿已保留，等待本轮回答。",
              )}
            </div>
          )}
          {unread && (
            <button onClick={latest}>
              {t("Latest activity ↓", "最新活动 ↓")}
            </button>
          )}
          {archived && !shared && target.provider === "acp" && (
            <button onClick={() => details.current?.showModal()}>
              {t("Manage archived ACP session", "管理已归档的 ACP 会话")}
            </button>
          )}
          {warning}
          {!readOnly && unconfirmed && (
            <div role="alert">
              <details>
                <summary>
                  {(target.provider === "pi" || target.provider === "rpi") &&
                  composition.earlier?.length
                    ? t(
                        `${composition.earlier.length + 1} messages awaiting confirmation`,
                        `${composition.earlier.length + 1} 条消息待核对`,
                      )
                    : unconfirmed.compact
                      ? t("/compact awaiting confirmation", "/compact 待核对")
                      : t("Message awaiting confirmation", "消息待核对")}
                </summary>
                {(target.provider === "pi" || target.provider === "rpi") &&
                  !!composition.earlier?.length && (
                    <>
                      {composition.earlier.map((sent) => (
                        <div key={sent.command}>
                          {sent.delivery?.type === "turn.steer"
                            ? t("Steer", "引导")
                            : t("Follow-up", "后续输入")}
                          <pre>{printable(sent.value)}</pre>
                        </div>
                      ))}
                      {composition.submitted?.delivery?.type === "turn.steer"
                        ? t("Steer", "引导")
                        : t("Follow-up", "后续输入")}
                    </>
                  )}
                <pre>{printable(unconfirmed.value)}</pre>
                <code>{unconfirmed.command}</code>
                <p>
                  {t(
                    "Check activity first. Removing this copy cannot cancel a send.",
                    "先核对活动。删除本地副本不会取消发送。",
                  )}
                </p>
                <button onClick={() => props.discard()}>
                  {composition.earlier?.length
                    ? t("Discard last local copy", "删除最后一份本地副本")
                    : t("Discard local copy", "删除本地副本")}
                </button>
              </details>
              <button onClick={() => props.checkReceipt("draft")}>
                {t("Check receipt", "核对回执")}
              </button>
            </div>
          )}
          {!readOnly &&
            unsent.map((copy, index) => (
              <div role="alert" key={index}>
                <details>
                  <summary>{t("Unsent message", "未发送的消息")}</summary>
                  <pre>
                    {printable(typeof copy === "string" ? copy : copy.value)}
                  </pre>
                  {typeof copy !== "string" && copy.inputs && (
                    <div>
                      {copy.inputs.items
                        .map((p) => ("path" in p ? p.path : p.name))
                        .join(" · ")}
                    </div>
                  )}
                  <button
                    disabled={!!composition.submitted || busy}
                    onClick={() => props.restore(index)}
                  >
                    {t("Restore and keep current draft", "恢复并保留当前草稿")}
                  </button>
                  <button onClick={() => props.discard(index)}>
                    {t("Discard unsent copy", "删除未发送的副本")}
                  </button>
                </details>
              </div>
            ))}
          {props.display && (
            <DisplayPanel
              active={active?.turnId ?? null}
              view={props.display}
              suggestion={
                connected &&
                (target.provider === "pi" || target.provider === "rpi") &&
                active &&
                active.state !== "unknown" &&
                !state.archived &&
                !state.shared &&
                !unconfirmed &&
                !composition.submitted &&
                !props.blocked
                  ? {
                      empty:
                        !composition.draft &&
                        !composition.delivery &&
                        !composition.inputs?.items.length &&
                        !composition.inputs?.effort,
                      copy: (text) => {
                        if (
                          props.saved.data.composition !== composition ||
                          composition.draft
                        )
                          return;
                        props.edit(text.replace(/^(\s*)\//u, "$1//"));
                        composer.current?.focus();
                      },
                    }
                  : undefined
              }
              t={t}
            />
          )}
          <NativeComposer
            branches={branches}
            fork={fork}
            details={capabilityView}
            inspect={inspect}
            previewFork={previewFork}
            availability={availability}
            {...props}
            project={workspace}
            title={session ? sessionTitle(session, projectName) : projectName}
            queueNotice={warning}
            onModelRepair={modelRefused ? props.dismiss : undefined}
            workState={{ busy, wait }}
          >
            {active && <Interrupt key={active.turnId} {...props} />}
          </NativeComposer>
          {empty && (
            <p>
              <EnterHelp t={t} />
              {(target.provider === "claude" ||
                target.provider === "pi" ||
                target.provider === "rpi") &&
                availability.has("input.projectFile") &&
                t(
                  " · Type @ to include project text.",
                  " · 输入 @ 引用项目文本。",
                )}
              {target.provider === "codex" &&
                t(
                  " · Drop files, paste PNGs or type @ for project files.",
                  " · 拖入文件、粘贴 PNG 图片，或输入 @ 引用项目文件。",
                )}
            </p>
          )}
        </div>
        {!shared && (
          <ReviewPane
            position={props.saved.review}
            git={
              project &&
              session &&
              !readOnly &&
              !active &&
              !busy &&
              props.ready &&
              !props.blocked
                ? {
                    user,
                    sid,
                    workspace: session.workspaceId,
                    project: project.id,
                    managed: !!session.projectId,
                    name: projectName,
                    root: target.root,
                    binding: state.bindingId,
                  }
                : undefined
            }
            revision={state.revision}
            user={user}
            t={t}
            sid={sid}
            hash={hash}
            connected={connected}
            composer={composer}
            tabs={tabs}
            hasReference={(path) =>
              props.saved.data.composition.inputs?.items.some(
                (item) => "path" in item && item.path === path,
              ) ?? false
            }
            reviewOnly={
              (target.provider === "agy" || target.provider === "grok") &&
              !readOnly
            }
            quote={
              !readOnly &&
              (target.provider === "codex" ||
                ((target.provider === "claude" ||
                  target.provider === "pi" ||
                  target.provider === "rpi") &&
                  availability.has("input.lines"))) &&
              props.ready &&
              !props.blocked &&
              !busy
                ? (reference) => {
                    const composition = props.saved.data.composition;
                    const inputs = composition.inputs ?? emptyInputs;
                    const items = [
                      ...inputs.items.filter(
                        (p) => !("path" in p && p.path === reference.path),
                      ),
                      reference,
                    ];
                    limits(items);
                    props.saved.save({
                      composition: {
                        ...composition,
                        inputs: { ...inputs, items },
                      },
                    });
                    pane.navigate("#session/" + sid);
                  }
                : undefined
            }
          />
        )}
      </div>
    </ReadGrants>
  );
}
