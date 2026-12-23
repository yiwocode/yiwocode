import {
  memo,
  useEffect,
  useCallback,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import type { Copy } from "./Access";
import type { Identity } from "./api";
import { content, type Action } from "./commands";
import { createPortal } from "react-dom";
import { Navigator, sessionTitle } from "./Navigator";
import { ReviewPane } from "./FileReview";
import { reviewRoute, useReviewTabs } from "./reviewRoute";
import { useReading } from "./useReading";
import type { Drafts, SessionDraft } from "./drafts";
import { errorHint } from "./locale";
import { agentNames } from "./native";
import type { Activity, Timeline } from "./replay";
import { library, type Library } from "./sessions";
import "./conversation.css";

type Props = {
  state: Timeline;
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
  unconfirmed: { value: string; command: string } | undefined;
  blocked: boolean;
  discard: (index?: number) => void;
  unsent: string[];
  edit: (value: string) => void;
  composer: RefObject<HTMLTextAreaElement | null>;
  home: () => void;
  add: () => void;
  refresh: () => void;
  notice: {
    code: string;
    command: string;
    conflict: boolean;
    refused?: boolean;
  } | null;
  children: ReactNode;
};

function printable(value: string) {
  return value.replace(/[\p{Cc}\p{Bidi_Control}]/gu, (c) =>
    c === "\n" || c === "\t"
      ? c
      : "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"),
  );
}

// Format common answer markup as inert text. Commands, diffs and decisions
// are shown verbatim, and model output can never create links or HTML.
function answer(value: string) {
  const text = printable(value);
  if (text.length > 32768) return text;
  return text.split("```").map((part, index) =>
    index % 2 ? (
      <pre key={index}>{part}</pre>
    ) : (
      part
        .replace(/^- /gm, "• ")
        .split(/(`[^`\n]+`|\*\*[^*\n]+\*\*)/g)
        .map((word, position) => {
          if (position % 2 === 0) return word;
          return word.startsWith("`") ? (
            <code key={position}>{word.slice(1, -1)}</code>
          ) : (
            <strong key={position}>{word.slice(2, -2)}</strong>
          );
        })
    ),
  );
}

const preference = "yiwo.sidebar";
function isCollapsed() {
  try {
    return sessionStorage.getItem(preference) === "collapsed";
  } catch {
    return false;
  }
}

function result(event: Activity, t: Copy, agent: string) {
  switch (event.type) {
    case "tool.started":
      return "‹/› " + printable(event.detail);
    case "tool.delta":
      return printable(event.detail);
    case "tool.completed":
      return t("Exit code ", "退出码 ") + event.detail;
    case "tool.failed":
      return t("Tool failed", "工具执行失败");
    case "turn.interrupted":
      if (agent === "RPi") return t("Turn interrupted.", "轮次已中断。");
      return t(
        "Turn interrupted. Check for partial changes.",
        "轮次已中断。请检查已产生的变更。",
      );
    case "turn.failed":
      if (event.refusedRequest)
        return t(
          "Message not sent to RPi. Check the model and session history on the host before sending again.",
          "消息未发送给 RPi。请在主机上核对模型和会话历史后再发送。",
        );
      if (agent === "RPi")
        return t(
          "Turn failed. Check the RPi model and access on the host before continuing.",
          "轮次失败。请核对主机上的 RPi 模型和访问权限后再继续。",
        );
      return t(
        "Turn failed. Check Codex on the host and inspect any changes.",
        "轮次失败。请检查主机上的 Codex 和已产生的变更。",
      );
    case "turn.completed":
      return t("Completed", "已完成");
    case "approval.expired":
      return t("Approval expired", "审批已过期");
    case "approval.invalidated":
      return t("Request no longer active", "请求已失效");
    case "approval.resolved":
      return t("Decision received", "已收到决定");
  }
}

const Messages = memo(function Messages({
  messages,
  activity,
  agent,
  t,
}: Pick<Timeline, "messages" | "activity"> & { t: Copy; agent: string }) {
  // Work backwards from the authorized message bodies. A reopened event
  // window may start in the middle of a message, or omit earlier ones.
  const remaining = new Map(messages.map((m) => [m.itemId, m]));
  const entries: (
    | { seq: number; message: Timeline["messages"][number] }
    | { seq: number; event: Activity }
  )[] = [];
  for (const event of activity.toReversed()) {
    const { seq, itemId, length } = event;
    if (!length) {
      entries.push({ seq, event });
      continue;
    }
    const item = remaining.get(itemId);
    if (!item || item.turnId !== event.turnId) continue;
    entries.push({ seq, message: { ...item, text: item.text.slice(-length) } });
    remaining.set(itemId, { ...item, text: item.text.slice(0, -length) });
  }
  for (const message of [...remaining.values()].reverse())
    if (message.text) entries.push({ seq: 0, message });
  entries.reverse();
  return (
    <div data-testid="messages">
      {entries.map((entry) => {
        if ("event" in entry) {
          const value = result(entry.event, t, agent);
          if (!value) return null;
          const tool = entry.event.type.startsWith("tool.");
          return (
            <pre
              key={entry.seq}
              className={tool ? "tool-output" : "turn-result"}
              data-seq={entry.seq}
            >
              {value}
            </pre>
          );
        }
        const { message: m } = entry;
        if (!m.text) return null;
        const own = m.role === "user";
        return (
          <section
            key={"m-" + m.itemId + "-" + entry.seq}
            data-item={m.itemId}
            data-seq={entry.seq}
            className={own ? "user-message" : "answer"}
          >
            {!own && <strong>‹/› {agent}</strong>}
            <div>{own ? printable(m.text) : answer(m.text)}</div>
            {m.source && (
              <details>
                <summary>{t("Source", "来源")}</summary>
                {m.source}
              </details>
            )}
          </section>
        );
      })}
    </div>
  );
});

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
  if (!approval || !detail || !state.active) return null;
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
    <section className="codex-decision">
      <strong>
        {t("Decision needed · This request only", "等待你决定 · 仅此请求")}
      </strong>
      <div>
        <div>
          {t("Requested by ", "发起人 ")}
          {printable(user.username)} · {client}
          <small>{actor}</small>
        </div>
        <pre>{printable(detail)}</pre>
        <div>
          {target.host} / {target.root} ·{" "}
          {canAllow
            ? t(
                "This operation may run code or change files.",
                "该操作可能执行代码或修改文件。",
              )
            : t(
                "This operation cannot be authorized here.",
                "无法在此授权该操作。",
              )}
        </div>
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

function Interrupt({ state, target, ready, submit, t }: Controls) {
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
      <button disabled={!ready} onClick={() => modal.current?.showModal()}>
        {t("Interrupt", "中断")}
      </button>
      <dialog ref={modal} aria-labelledby="interrupt-title">
        <h2 id="interrupt-title">{t("Interrupt this turn?", "中断本轮？")}</h2>
        <p>
          {agentNames[target.provider]} · {target.host} / {target.root}
        </p>
        <code>
          {t("Turn", "轮次")} · {turnId}
        </code>
        <p>
          {target.provider === "rpi"
            ? t(
                "This asks RPi to stop. The reply may be incomplete.",
                "将要求 RPi 停止，回答可能不完整。",
              )
            : t(
                "This asks Codex to stop. Changes already made will remain.",
                "将要求 Codex 停止执行。已产生的修改会保留。",
              )}
        </p>
        <footer>
          <button onClick={() => modal.current?.close()}>
            {t("Cancel", "取消")}
          </button>
          <button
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
    case "accepted":
      return t("Accepted", "已受理");
    case "running":
      return t("Running…", "运行中…");
    case "unknown":
      return t(
        "Outcome unknown. Check the turn and workspace before continuing.",
        "结果未知。请核对本轮及工作区后再继续。",
      );
    default:
      return state;
  }
}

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
    ready,
    connected,
    notice,
    children,
    draft,
    hash,
    seen,
    retain,
    unconfirmed,
    unsent,
    edit,
    submit,
  } = props;
  const { active, shared, archived, sid } = state;
  const agent = agentNames[target.provider];
  const readOnly = shared || archived;
  const [catalog, setCatalog] = useState<Library>();
  const [collapsed, collapse] = useState(isCollapsed);
  const [menu, showMenu] = useState(false);
  const [branch, setBranch] = useState<string>();
  const trigger = useRef<HTMLButtonElement>(null);
  const menuHost = document.getElementById("session-menu");
  const closeMenu = useCallback(() => {
    showMenu(false);
    trigger.current?.focus({ preventScroll: true });
  }, []);
  const details = useRef<HTMLDialogElement>(null);
  const { log, unread, latest } = useReading(state, props.saved, composer);
  const tabs = useReviewTabs(sid, hash, user, state.bindingId);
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
  const project = catalog?.projects.find(
    (item) => item.workspaceId === session?.workspaceId,
  );
  const projectName = project ? printable(project.name) : target.root;
  const empty =
    !active && !state.through && !state.messages.length && !readOnly;
  return (
    <>
      {menuHost &&
        createPortal(
          <button
            aria-expanded={menu}
            ref={trigger}
            onClick={() => showMenu(true)}
          >
            {t("Menu", "菜单")}
          </button>,
          menuHost,
        )}
      <div className="crumb">
        <button
          className="collapse"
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
          {collapsed
            ? t("Expand sidebar", "展开侧栏")
            : t("Collapse sidebar", "收起侧栏")}
        </button>
        <button onClick={home}>{t("Projects", "项目")}</button> ›
        {project ? (
          <a href={"#project/" + project.id} rel="noopener">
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
        <div id="session-switch" />
        {branch && session && <bdi className="branch">{printable(branch)}</bdi>}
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
            {empty ? (
              <div>
                <span>{t("Private session", "私有会话")}</span>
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
                messages={state.messages}
                activity={state.activity}
                agent={agent}
                t={t}
              />
            )}
            {active && (
              <span role="status">{phase(active.state, t, agent)}</span>
            )}
            {!readOnly && target.provider === "codex" && (
              <Decision key={state.controls.approval} {...props} />
            )}
          </div>
          {unread && (
            <button onClick={latest}>
              {t("Latest activity ↓", "最新活动 ↓")}
            </button>
          )}
          {notice && (
            <div role="alert">
              {errorHint(notice.code, t)}{" "}
              {notice.refused && !notice.conflict
                ? t(
                    "Request refused. Check access.",
                    "请求被拒绝，请核对权限。",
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
              <code>{notice.command}</code>
              <button onClick={refresh}>{t("Check status", "核对状态")}</button>
            </div>
          )}
          {!readOnly && unconfirmed && (
            <div role="alert">
              <details>
                <summary>
                  {t("Message awaiting confirmation", "消息待核对")}
                </summary>
                <pre>{printable(unconfirmed.value)}</pre>
                <code>{unconfirmed.command}</code>
                <p>
                  {t(
                    "Check activity first. Removing this copy cannot cancel a send.",
                    "先核对活动。删除本地副本不会取消发送。",
                  )}
                </p>
                <button onClick={() => props.discard()}>
                  {t("Discard local copy", "删除本地副本")}
                </button>
              </details>
              <button onClick={refresh}>
                {t("Check receipt", "核对回执")}
              </button>
            </div>
          )}
          {!readOnly &&
            unsent.map((copy, index) => (
              <div role="alert" key={index}>
                <details>
                  <summary>{t("Unsent message", "未发送的消息")}</summary>
                  <pre>{printable(copy)}</pre>
                  <button onClick={() => props.discard(index)}>
                    {t("Discard unsent copy", "删除未发送的副本")}
                  </button>
                </details>
              </div>
            ))}
          <div className="composer">
            <textarea
              ref={composer}
              data-after-save
              aria-label={t("Message", "消息")}
              placeholder={t("Write a message", "输入消息")}
              value={readOnly ? "" : draft}
              onChange={(e) => edit(e.target.value)}
              rows={2}
              maxLength={8192}
              disabled={readOnly}
            />
            <footer>
              <div id="operation-search" />
              <small>
                {agent} · {target.model} · {target.effort}
                {target.provider === "rpi" && t(" · Text only", " · 仅文本")}
              </small>
              {readOnly ? (
                <strong>
                  {archived
                    ? t("Archived session", "已归档会话")
                    : t("View only", "仅可查看")}
                </strong>
              ) : active ? (
                <Interrupt key={active.turnId} {...props} />
              ) : (
                <button
                  className="primary"
                  disabled={
                    !ready ||
                    props.blocked ||
                    !draft.trim() ||
                    state.controls.blocksStart
                  }
                  onClick={() => {
                    submit({ type: "turn.start", payload: content(draft) });
                    composer.current?.focus();
                  }}
                >
                  {t("Send", "发送")}
                </button>
              )}
            </footer>
          </div>
          {empty && <p>{t("Enter inserts a new line", "Enter 换行")}</p>}
        </div>
        {!shared && (
          <ReviewPane
            user={user}
            t={t}
            sid={sid}
            hash={hash}
            connected={connected}
            composer={composer}
            tabs={tabs}
          />
        )}
      </div>
    </>
  );
}
