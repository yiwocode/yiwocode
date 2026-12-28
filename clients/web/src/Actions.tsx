import { Failure } from "./api";
import { useRef, useState, useEffect, useLayoutEffect } from "react";
import { Popup, Section, toast, useLook, useText } from "./UI";
import { useStudio } from "./Studio";
import { phase } from "./navigation";
import { Icon, down, more, spacer } from "./Symbols";
import { type Conversation } from "./useConversation";
import { type ModelChoice, ThinkingChoices } from "./Models";
import * as transfer from "./transfer";
import { destinations, snapshot } from "./sessions";
import {
  list,
  mark,
  destination,
  type InboxPage,
  type Alert,
} from "./notifications";

export function Handoff({
  c,
  to,
  close,
}: {
  c: Conversation;
  to: ModelChoice | transfer.Target;
  close: () => void;
}) {
  const d = useStudio(),
    { t, user } = d;
  const [draft, edit] = useState(transfer.blank),
    [view, show] = useState<transfer.Preview>(),
    [error, fail] = useState(""),
    [busy, wait] = useState(false);
  const [ctl] = useState(() => new AbortController());
  const selected =
    "native" in to
      ? {
          id: to.native.provider,
          model: to.profile.model,
          host: to.native.host,
          // The native handoff contract accepts only default effort for Claude.
          effort:
            to.native.provider === "claude" ? "default" : to.profile.effort,
        }
      : { id: to.id, model: to.model, host: to.name, effort: undefined };
  const context = { user, room: c.state, signal: ctl.signal };
  const [sent, submit] = useState(false);
  useEffect(() => () => ctl.abort(), [ctl]);
  useEffect(() => {
    if (!view || sent || busy) return;
    const timer = window.setTimeout(
      () => {
        show(undefined);
        fail(t("Preview expired. Review again.", "预览已到期，请重新核对。"));
        c.refresh();
      },
      Math.max(0, view.expires - Date.now()),
    );
    return () => clearTimeout(timer);
  }, [view, sent, busy]);
  async function action(cancel = false, revise = false) {
    if (busy) return;
    if (cancel && (!view || sent)) {
      close();
      return;
    }
    wait(true);
    fail("");
    try {
      if (view) {
        const room = await snapshot(user, c.state.sid);
        if (!room.handoff && room.bindingId === c.state.bindingId) {
          show(undefined);
          c.refresh();
          fail(
            t(
              "Preview expired or cancelled. Review again.",
              "预览已到期或已取消，请重新核对。",
            ),
          );
          return;
        }
        if (
          room.revision !== view.revision ||
          room.bindingId !== c.state.bindingId
        )
          throw Error();
        if (cancel) {
          await transfer.cancel({ ...context, room }, view);
          c.refresh();
          if (revise) show(undefined);
          else close();
          return;
        }
        await transfer.verify({ ...context, room }, view);
        submit(true);
        const result = await transfer.confirm(
          { ...context, room },
          view,
          crypto.randomUUID(),
        );
        if (result === "completed") {
          close();
          await d.jump(room.sid);
          return;
        }
        fail(
          t(
            "Handoff not confirmed. Check the original session before retrying.",
            "未能确认交接，请先核对原会话。",
          ),
        );
        c.refresh();
      } else {
        const choices = await destinations(user, c.state, ctl.signal);
        const target = choices.find(
          (v) =>
            v.id === selected.id &&
            v.model === selected.model &&
            ("native" in to || to.revision === v.revision),
        );
        if (!target) {
          fail(
            t(
              "This target does not support a verified handoff. You can start a separate session.",
              "暂不支持向此目标进行可核实的交接。可以另开会话。",
            ),
          );
          return;
        }
        const p = await transfer.reserve(
          context,
          selected.effort ? { ...target, effort: selected.effort } : target,
          draft,
        );
        show(p);
        c.refresh();
      }
    } catch {
      if (!ctl.signal.aborted) {
        fail(
          t(
            "Cannot verify the transfer. Refresh the session.",
            "无法核实交接状态，请刷新会话。",
          ),
        );
        c.refresh();
        if (cancel) close();
      }
    } finally {
      wait(false);
    }
  }
  return (
    <Popup
      title={t("Switch agent", "切换 Agent")}
      busy={busy}
      close={() => action(true)}
      width={560}
    >
      <p>
        {c.state.native?.model ?? c.state.profile} → {selected.id} ·{" "}
        {selected.model} · {selected.host}
      </p>
      {selected.effort && (
        <p className="info">
          {t("Destination effort", "接收方思考强度")} ·{" "}
          {selected.effort === "default"
            ? t("Default", "默认")
            : selected.effort}
          {selected.id === "claude" &&
            t(
              " · Claude Code accepts only the default for a handoff.",
              " · Claude Code 交接仅支持默认强度。",
            )}
        </p>
      )}
      {!view ? (
        <>
          <Section>{t("Conversation context", "携带的上下文")}</Section>
          <div className="segments">
            {(["Summary", "Empty", "Full"] as const).map((mode, i) => (
              <button
                key={mode}
                aria-pressed={draft.mode === mode}
                onClick={() => edit({ ...transfer.blank, mode })}
              >
                {
                  [
                    t("Summary", "摘要"),
                    t("Empty", "空白"),
                    t("Selected messages", "指定消息"),
                  ][i]
                }
              </button>
            ))}
          </div>
          {draft.mode === "Summary" && (
            <>
              <textarea
                className="field"
                placeholder={t("Optional handoff summary", "交接摘要（可选）")}
                value={draft.summary}
                onChange={(e) => edit({ ...draft, summary: e.target.value })}
              />
              <textarea
                className="field"
                placeholder={t(
                  "Workspace paths, one per line",
                  "工作区路径，每行一个",
                )}
                value={draft.references}
                onChange={(e) => edit({ ...draft, references: e.target.value })}
              />
            </>
          )}
          {draft.mode === "Full" &&
            c.state.messages.map((m) => (
              <label className="row" key={m.itemId}>
                <input
                  type="checkbox"
                  checked={draft.selection.includes(m.itemId)}
                  onChange={(e) =>
                    edit({
                      ...draft,
                      selection: e.target.checked
                        ? [...draft.selection, m.itemId]
                        : draft.selection.filter((v) => v !== m.itemId),
                    })
                  }
                />
                <span className="cut">{m.text}</span>
              </label>
            ))}
          <textarea
            className="field"
            placeholder={t("Optional first message", "首条消息（可选）")}
            value={draft.first}
            onChange={(e) => edit({ ...draft, first: e.target.value })}
          />
        </>
      ) : (
        <>
          <p>
            {view.identity} · {view.size} / {view.capacity} B
          </p>
          <p>
            {t(
              "Read grants and approvals do not carry over to the destination.",
              "接收方不会继承当前读取授权或审批决定。",
            )}
          </p>
          <p>
            {view.sourceModel} → {view.target.model}
          </p>
          <p>
            {t("Queued items on hold", "暂停的队列项")} · {view.held.length}{" "}
            {view.held.join(", ")}
          </p>
          {view.previous !== null && (
            <p>
              {t("Previous coverage through event", "此前已覆盖到事件")} #
              {view.previous}
            </p>
          )}
          {view.missing.length > 0 && (
            <p>
              {t("Missing turns", "遗漏的轮次")} · {view.missing.join(", ")}
            </p>
          )}
          <p>
            {t(
              "The destination can see the workspace. Some context may be lost and the destination may charge for input.",
              "接收方可访问工作区，部分上下文可能丢失，接收方可能按输入计费。",
            )}
          </p>
          <pre className="terminal">
            {JSON.stringify(view.transfer, null, 2)}
          </pre>
          <div className="banner">
            {[...view.changes, ...view.risks].join(" · ")}
          </div>
          <p>
            {view.sourceTools.join(", ")} → {view.targetTools.join(", ")}
          </p>
        </>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="actions">
        {view && !sent && (
          <button
            disabled={busy}
            className="border"
            onClick={() => action(true, true)}
          >
            {t("Edit preview", "编辑预览")}
          </button>
        )}
        <button disabled={busy} onClick={() => action(true)}>
          {t("Cancel", "取消")}
        </button>
        <button
          className="primary"
          disabled={busy || sent || !!c.state.active}
          onClick={() => action()}
        >
          {view ? t("Confirm handoff", "确认切换") : t("Preview", "预览交接")}
        </button>
      </div>
    </Popup>
  );
}
export function Thinking({ c }: { c: Conversation }) {
  const {
      value: { thinking: mode },
    } = useLook(),
    t = useText();
  const data = c.display?.thinking;
  const [open, toggle] = useState(mode === "fixed"),
    [paused, pause] = useState(false),
    [menu, set] = useState<HTMLElement>();
  const log = useRef<HTMLDivElement>(null);
  const text = mode === "status" ? "" : data?.text;
  useLayoutEffect(() => {
    if (!paused && log.current)
      log.current.scrollTop = log.current.scrollHeight;
  }, [text, paused, open]);
  if (
    !data ||
    data.turnId !== c.state.active?.turnId ||
    data.status === "ended" ||
    data.status === "idle"
  )
    return null;
  const heading = (
    <>
      <i className="signal" />
      <span className="flowState" role="status">
        {t("Thinking", "思考中")}
      </span>
    </>
  );
  return (
    <div className="stream">
      <div className="row flowHead">
        {text ? (
          <button
            className="peek"
            aria-expanded={open}
            onClick={() => toggle(!open)}
          >
            {heading}
            {open ? down : more}
            {!open && (
              <span className="latestFragment">
                {text.trim().split("\n").at(-1)}
              </span>
            )}
          </button>
        ) : (
          <div className="row flowStatus">{heading}</div>
        )}
        {spacer}
        {open && paused && (
          <button className="follow small" onClick={() => pause(false)}>
            {t("Back to latest", "回到最新")}
          </button>
        )}
        {text && (
          <button className="inlineMode" onClick={(e) => set(e.currentTarget)}>
            {mode === "fixed" ? t("Full", "完整") : t("Compact", "精简")}
            {down}
          </button>
        )}
      </div>
      {open && text && (
        <div
          className="flowBody"
          ref={log}
          role="region"
          aria-label={t("Thinking content", "思考内容")}
          tabIndex={0}
          onScroll={(e) => {
            const el = e.currentTarget;
            pause(el.scrollHeight - el.scrollTop - el.clientHeight > 3);
          }}
        >
          {text}
        </div>
      )}
      {menu && (
        <Popup
          title={t("Thinking display", "思考显示")}
          kind="menu"
          anchor={menu}
          close={() => set(undefined)}
        >
          <ThinkingChoices />
        </Popup>
      )}
    </div>
  );
}
export function Inbox() {
  const { user, t, close, jump, entries, markSeen } = useStudio();
  const [all, showAll] = useState(false);
  const [page, set] = useState<InboxPage>(),
    [ctl] = useState(() => new AbortController()),
    [error, fail] = useState(false);
  const [older, showOlder] = useState(false);
  const version = useRef(0);
  async function load(cursor: string | null = null) {
    const current = ++version.current;
    fail(false);
    try {
      const result = await list(user, cursor, ctl.signal);
      if (current !== version.current) return;
      set(result);
      showOlder(!!cursor);
    } catch (error) {
      if (current !== version.current || ctl.signal.aborted) return;
      if (
        cursor &&
        error instanceof Failure &&
        [400, 403, 404, 409, 410].includes(error.status)
      ) {
        set(undefined);
        showOlder(false);
        return void load();
      }
      fail(true);
    }
  }
  useEffect(() => {
    void load();
    return () => ctl.abort();
  }, []);
  async function follow(row: Alert, through = false) {
    try {
      const room =
        !through && row.target
          ? await destination(user, row, ctl.signal)
          : null;
      if (!row.read || through) await mark(user, row, ctl.signal, through);
      if (through) {
        markSeen();
        showAll(true);
      }
      if (room) await jump(room.sid);
      else {
        if (row.target && !through)
          toast(t("Request already handled", "请求已处理"));
        await load();
      }
    } catch {
      fail(true);
    }
  }
  const titles = {
    input: t("Needs input", "等待输入"),
    approval: t("Approval required", "等待审批"),
    success: t("Completed", "已完成"),
    failure: t("Failed", "运行失败"),
    auth: t("Sign-in", "登录"),
    service: t("Service", "服务"),
  };
  // Unread prompts are historical events. Only current session activity can
  // identify a waiting session. Opening the alert verifies the precise prompt.
  const unread = page?.items.filter((item) => !item.read) ?? [];
  const visible = all ? (page?.items ?? []) : unread;
  const eventTitles = {
    ...titles,
    input: t("Input requested", "曾请求输入"),
    approval: t("Approval requested", "曾请求审批"),
  };
  const pending = entries
    .filter(
      (e) =>
        e.unread ||
        phase(e.session.activity) === "requests" ||
        e.session.activity === "unknown",
    )
    .filter(
      (e) =>
        phase(e.session.activity) === "requests" ||
        !unread.some((item) => item.target?.sid === e.session.id),
    );
  const total = pending.length + unread.length;
  return (
    <Popup title={t("Inbox", "收件箱")} close={close} width={520}>
      <div className="between">
        <div className="segments">
          <button
            className={all ? "" : "chosenMode"}
            aria-pressed={!all}
            onClick={() => {
              showAll(false);
              void load();
            }}
          >
            {t("Pending", "待处理")} {total}
          </button>
          <button
            className={all ? "chosenMode" : ""}
            aria-pressed={all}
            onClick={() => {
              showAll(true);
              void load();
            }}
          >
            {t("All activity", "全部动态")}
          </button>
        </div>
        <button
          className="small mute"
          disabled={!!error || !page || older}
          onClick={() => {
            if (page?.items[0]) void follow(page.items[0], true);
            else {
              markSeen();
              showAll(true);
            }
          }}
        >
          {t("Mark all as read", "全部标为已读")}
        </button>
      </div>
      {!error && !older && page?.items[0] && (
        <p className="info small">
          {t("Includes earlier pages through", "包含之前各页，截止至")}{" "}
          {new Date(page.items[0].at).toLocaleString(t("en-US", "zh-CN"))}
          {t(". Later arrivals remain unread.", "。之后收到的通知仍为未读。")}
        </p>
      )}
      <div className="rule" />
      {!error &&
        page &&
        !all &&
        !older &&
        pending.map((e) => (
          <button
            className="option"
            key={e.session.id}
            onClick={() => jump(e.session.id)}
          >
            <Icon
              name={
                phase(e.session.activity) === "requests" ? "shield" : "chat"
              }
            />
            <span className="grow">
              {e.title}
              <small>
                {e.projectName} ·{" "}
                {e.session.activity === "waiting_input"
                  ? titles.input
                  : e.session.activity === "waiting_approval"
                    ? titles.approval
                    : e.session.activity === "unknown"
                      ? t("Unknown outcome", "结果未知")
                      : t("Unread", "未读")}
              </small>
            </span>
            {more}
          </button>
        ))}
      {error ? (
        <button onClick={() => load()}>
          {t("Check access and retry", "核对权限后重试")}
        </button>
      ) : !page ? (
        <i className="spin" />
      ) : visible.length ? (
        visible.map((row) => (
          <button
            key={row.id}
            className="option"
            data-alert={row.kind}
            onClick={() => follow(row)}
          >
            <Icon
              name={
                row.kind === "input" || row.kind === "approval"
                  ? "shield"
                  : "chat"
              }
            />
            <span className="grow">
              {entries.find((e) => e.session.id === row.target?.sid)?.title ??
                eventTitles[row.kind]}
              <small>
                {entries.find((e) => e.session.id === row.target?.sid)
                  ?.projectName &&
                  entries.find((e) => e.session.id === row.target?.sid)
                    ?.projectName + " · "}
                {eventTitles[row.kind]} ·{" "}
                {row.read ? t("Read", "已读") : t("Unread", "未读")} ·{" "}
                <time dateTime={new Date(row.at).toISOString()}>
                  {new Intl.DateTimeFormat(t("en-US", "zh-CN"), {
                    dateStyle: "short",
                    timeStyle: "medium",
                  }).format(row.at)}
                </time>
              </small>
            </span>
            {more}
          </button>
        ))
      ) : all || older || !pending.length ? (
        <div className="banner">
          {all
            ? t("No notifications", "暂无通知")
            : t("No pending notifications.", "暂时没有待处理的通知。")}
        </div>
      ) : null}
      <button className="small mute" onClick={() => load()}>
        {t("Refresh notifications", "刷新通知")}
      </button>
      {page?.next && (
        <button onClick={() => load(page.next)}>{t("More", "更多")}</button>
      )}
    </Popup>
  );
}

// After a reload the preview handle is deliberately absent. Only the server's
// current unknown attempt may be reconciled. A poll never confirms a transfer.
export function TransferStatus({ c }: { c: Conversation }) {
  const { state: room } = c,
    hold = room.handoff;
  const { user, t } = useStudio();
  const [open, review] = useState(false);
  const [busy, wait] = useState(false);
  const [failed, fail] = useState(false);
  const [controller] = useState(() => new AbortController());
  useEffect(() => () => controller.abort(), [controller]);
  if (!hold || c.readOnly) return null;
  const uncertain = hold.state === "unknown";
  const allowed =
    uncertain &&
    !!hold.attempt &&
    !!c.connected &&
    !c.pending &&
    !busy &&
    !failed;
  async function resolve() {
    if (!allowed || !navigator.onLine) return;
    wait(true);
    try {
      await transfer.closeUnknown(
        { user, room, signal: controller.signal },
        crypto.randomUUID(),
      );
      if (!controller.signal.aborted)
        toast(t("Tracking closed. Nothing resent.", "已结束跟踪，未重发。"));
    } catch {
      if (!controller.signal.aborted) fail(true);
    } finally {
      if (!controller.signal.aborted) {
        review(false);
        wait(false);
        c.refresh();
      }
    }
  }
  const label = t("Review uncertain transfer", "核对结果未知的交接");
  return (
    <div role="status" className="banner small">
      {uncertain
        ? t(
            "The destination may have received this transfer.",
            "接收方可能已收到本次交接。",
          )
        : hold.state === "confirmed"
          ? t("Checking delivery…", "正在核对交接结果…")
          : t(
              "A transfer preview is active. Wait for cancellation or expiry.",
              "已有交接预览，请等待取消或到期。",
            )}{" "}
      {room.profile} → {hold.target} · {hold.mode}
      {failed && (
        <p role="alert">
          {t(
            "Closure not confirmed. Check the destination and reopen the session.",
            "未确认关闭，请核对接收方并重新打开会话。",
          )}
        </p>
      )}
      {uncertain && (
        <button
          className="border"
          disabled={!allowed}
          onClick={() => review(true)}
        >
          {label}
        </button>
      )}
      <button onClick={c.refresh} disabled={busy}>
        {t("Recheck", "重新检查")}
      </button>
      {open && (
        <Popup title={label} close={() => review(false)} busy={busy}>
          <p>
            {room.profile} → {hold.target} · {hold.mode}
          </p>
          <p>
            {t("Attempt", "尝试")} · <code>{hold.attempt}</code>
          </p>
          <p>
            {t(
              "Check the destination first. Closing keeps the original agent and blocks the old queue. Nothing is resent and delivery remains unknown.",
              "请先核对接收方。关闭后保留原 Agent，旧队列保持阻塞。不会重发，交接结果仍未知。",
            )}
          </p>
          <div className="actions">
            <button disabled={busy} onClick={() => review(false)}>
              {t("Go back", "返回")}
            </button>
            <button className="primary" disabled={!allowed} onClick={resolve}>
              {t("Close without retry", "关闭尝试且不重发")}
            </button>
          </div>
        </Popup>
      )}
    </div>
  );
}

export function ProfileHandoff({ c }: { c: Conversation }) {
  const { t, user } = useStudio();
  const [open, show] = useState(false);
  const [targets, set] = useState<transfer.Target[]>();
  const [to, choose] = useState<transfer.Target>();
  const [failed, fail] = useState(false);
  const { sid, bindingId } = c.state;
  useEffect(() => {
    if (!open) return;
    const ctl = new AbortController();
    fail(false);
    set(undefined);
    destinations(user, c.state, ctl.signal).then(
      (items) => {
        if (!ctl.signal.aborted) set(items);
      },
      () => {
        if (!ctl.signal.aborted) fail(true);
      },
    );
    return () => ctl.abort();
  }, [open, sid, bindingId]);
  return (
    <>
      <button
        className="border"
        disabled={!c.ready || !!c.state.active}
        onClick={() => show(true)}
      >
        {t("Switch provider", "切换服务")}
      </button>
      {open && (
        <Popup
          close={() => show(false)}
          title={t("Connection profiles", "连接配置")}
        >
          {failed ? (
            <p role="alert">
              {t(
                "Could not verify profiles. Reopen to retry.",
                "无法核实连接配置，请重新打开重试。",
              )}
            </p>
          ) : !targets ? (
            <i className="spin" />
          ) : !targets.length ? (
            <p>{t("No other profiles available.", "暂无其他可用配置。")}</p>
          ) : (
            targets.map((item) => (
              <button
                className="option"
                key={item.id}
                onClick={() => {
                  show(false);
                  choose(item);
                }}
              >
                {item.name ?? item.id} · {item.id} · {item.model}
              </button>
            ))
          )}
        </Popup>
      )}
      {to && <Handoff c={c} to={to} close={() => choose(undefined)} />}
    </>
  );
}
