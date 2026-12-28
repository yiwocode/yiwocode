import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { current, IdentityChanged, Failure, type Identity } from "./api";
import { localTime } from "./locale";
import {
  destination,
  list,
  mark,
  type Alert,
  type InboxPage,
} from "./notifications";
import { library, type Snapshot } from "./sessions";
import { navigation, type Entry } from "./navigation";

type Props = {
  badge: (count: string) => void;
  expired: () => void;
  user: Identity;
  t: Copy;
  open: (room: Snapshot, request: boolean) => void;
};
type Delivery = "off" | "asking" | "on" | "blocked";
type Message = "stale" | "failed" | "unknown" | "unavailable";

function labels(t: Copy) {
  return {
    approval: [
      t("Approval needed", "等待审批"),
      t("Open approval", "查看审批"),
    ],
    input: [t("Input needed", "等待输入"), t("Open input", "查看输入")],
    service: [
      t("Dispatch outcome unknown", "派发结果未知"),
      t("Review session", "核对会话"),
    ],
    success: [t("Turn completed", "轮次已完成"), t("Open session", "打开会话")],
    failure: [
      t("Turn failed or interrupted", "轮次失败或中断"),
      t("Open session", "打开会话"),
    ],
    auth: [
      t("A login ended. Check your devices.", "登录已失效，请检查设备。"),
      "",
    ],
  };
}

function confirmedLoss(error: unknown) {
  return (
    error instanceof IdentityChanged ||
    (error instanceof Failure && error.status === 401)
  );
}

async function lost(user: Identity, error: unknown) {
  if (
    error instanceof Failure &&
    error.status === 403 &&
    !(error instanceof IdentityChanged)
  ) {
    try {
      await current(user);
    } catch (checkError) {
      return confirmedLoss(checkError);
    }
  }
  return confirmedLoss(error);
}

export function Inbox({ user, t, open, expired, badge }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [visible, show] = useState(false);
  const [cursor, page] = useState<string | null>(null);
  const [data, publish] = useState<InboxPage>();
  // Undefined awaits the first page. Null freezes an initially empty page.
  const [boundary, anchor] = useState<Alert | null>();
  const [targets, describe] = useState<Entry[]>([]);
  const [delivery, enable] = useState<Delivery>("off");
  const [message, report] = useState<Message>();
  const [busy, wait] = useState(false);
  const [refresh, reload] = useState(0);
  const operation = useRef<AbortController | null>(null);
  const popup = useRef<Notification | null>(null);
  const previous = useRef<Set<string> | null>(null);
  const copy = labels(t);
  const title = t("YiwoCode · New activity", "YiwoCode · 有新动态");

  function dismiss() {
    popup.current?.close();
    popup.current = null;
  }
  function latest() {
    anchor(undefined);
    describe([]);
    page(null);
    publish(undefined);
    report(undefined);
    reload((n) => n + 1);
  }
  function launch() {
    dismiss();
    if (!dialog.current?.open) {
      latest();
      dialog.current?.showModal();
      show(true);
    }
  }
  async function permission() {
    if (delivery === "on") {
      dismiss();
      enable("off");
      return;
    }
    enable("asking");
    try {
      if (
        typeof Notification !== "undefined" &&
        (await Notification.requestPermission()) === "granted"
      ) {
        previous.current =
          !cursor && data ? new Set(data.items.map((item) => item.id)) : null;
        enable("on");
        return;
      }
    } catch {
      /* Keep the inbox available without OS support. */
    }
    enable("blocked");
  }

  useEffect(
    () => () => {
      operation.current?.abort();
      dismiss();
    },
    [],
  );
  useEffect(() => {
    if (busy) return;
    const controller = new AbortController();
    const { signal } = controller;
    let timer: number;
    async function poll() {
      try {
        const result = await list(user, cursor, signal);
        if (signal.aborted) return;
        if (visible && result.items.some((item) => item.target)) {
          const catalog = await library(user, signal).catch(() => undefined);
          if (signal.aborted) return;
          describe(catalog ? navigation(catalog, new Map()) : []);
        }
        // Polling must never widen an operation while the reader is deciding.
        if (visible && !cursor)
          anchor((old) =>
            old === undefined ? (result.items[0] ?? null) : old,
          );
        publish(result);
        report((old) => (old === "failed" ? undefined : old));
        if (!cursor && delivery === "on") {
          const prior = previous.current;
          // Only a new prefix is a delivery. Removing a grant can expose
          // older records at the end of the page.
          const boundary = result.items.findIndex((item) =>
            prior?.has(item.id),
          );
          const additions =
            boundary < 0 ? result.items : result.items.slice(0, boundary);
          previous.current = new Set(
            [
              ...result.items.map((item) => item.id),
              ...Array.from(prior ?? []),
            ].slice(0, 200),
          );
          if (prior && additions.some((item) => !item.read)) {
            dismiss();
            try {
              if (Notification.permission !== "granted") enable("blocked");
              else {
                const notice = new Notification(title);
                popup.current = notice;
                notice.onclick = () => {
                  if (popup.current !== notice) return;
                  window.focus();
                  launch();
                };
                notice.onerror = () => {
                  if (popup.current === notice) enable("blocked");
                };
              }
            } catch {
              enable("blocked");
            }
          }
        }
      } catch (error) {
        if (signal.aborted) return;
        dismiss();
        publish(undefined);
        if (cursor && error instanceof Failure && error.status === 404) {
          latest();
          return;
        }
        const revoked = await lost(user, error);
        if (signal.aborted) return;
        if (revoked) {
          expired();
          return;
        }
        report("failed");
      }
      timer = window.setTimeout(
        poll,
        visible || delivery === "on" ? 2000 : 6000,
      );
    }
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [user, cursor, busy, visible, delivery, refresh, title]);

  async function act(item: Alert, read: boolean, through = false) {
    if (operation.current) return;
    const controller = new AbortController();
    const { signal } = controller;
    operation.current = controller;
    report(undefined);
    wait(true);
    try {
      if (read) {
        await mark(user, item, signal, through);
        if (!signal.aborted && through) latest();
        if (!signal.aborted) publish(undefined);
      } else {
        const fresh = await list(user, cursor, signal);
        const target = fresh.items.find((i) => i.id === item.id);
        if (!target) throw new Error("Notification unavailable");
        const room = await destination(user, target, signal);
        if (signal.aborted) return;
        if (!room) report("stale");
        else {
          dialog.current?.close();
          open(room, item.kind === "approval" || item.kind === "input");
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      publish(undefined);
      const revoked = await lost(user, error);
      if (signal.aborted) return;
      if (revoked) expired();
      else if (
        cursor &&
        !read &&
        error instanceof Failure &&
        error.status === 404
      )
        latest();
      else report(read ? "unknown" : "unavailable");
    } finally {
      operation.current = null;
      if (!signal.aborted) wait(false);
    }
  }

  const unread = data?.items.filter((item) => !item.read).length;
  const count =
    unread && !cursor ? String(unread) + (data?.next ? "+" : "") : "";
  useEffect(() => badge(count), [badge, count]);
  return (
    <>
      <button id="site-inbox" className="inbox-toggle" onClick={launch}>
        {t("Notifications", "通知")}
        {count && " · " + count}
      </button>
      <dialog
        ref={dialog}
        className="inbox"
        aria-labelledby="inbox-title"
        onCancel={(e) => {
          if (busy) e.preventDefault();
        }}
        onClose={() => {
          show(false);
          latest();
        }}
      >
        <h2 id="inbox-title">{t("Notifications", "通知")}</h2>
        <p>
          {t(
            "System notifications use a generic title for new activity while this tab is open.",
            "仅在此标签页打开期间，以通用标题提醒新动态。",
          )}
        </p>
        <button
          disabled={busy || delivery === "asking"}
          onClick={() => void permission()}
        >
          {delivery === "on"
            ? t("Disable system notifications", "关闭系统通知")
            : t("Enable system notifications", "开启系统通知")}
        </button>
        {delivery === "blocked" && (
          <p role="status">
            {t(
              "System alerts unavailable. In-app notifications are still available.",
              "无法发送系统通知，仍可使用站内通知。",
            )}
          </p>
        )}
        {message && (
          <p role="alert">
            {message === "stale"
              ? t(
                  "This request is no longer pending. Check the latest session.",
                  "此请求已失效，请查看最新会话。",
                )
              : message === "unknown"
                ? t(
                    "Read status uncertain. Check the refreshed list.",
                    "已读状态待核对，请查看刷新后的列表。",
                  )
                : t(
                    "Unable to verify access. Refresh notifications.",
                    "无法核对权限，请刷新通知。",
                  )}
          </p>
        )}
        <fieldset disabled={busy}>
          <button onClick={latest}>
            {t("Refresh notifications", "刷新通知")}
          </button>
          {data && !cursor && boundary && (
            <>
              <button
                aria-describedby="read-scope"
                onClick={() => void act(boundary, true, true)}
              >
                {t("Mark all read", "全部标为已读")}
              </button>
              <p id="read-scope">
                {t(
                  "All pages for this account through ",
                  "此账号所有页面，截至 ",
                )}
                {localTime(boundary.at, t)}
                {t(
                  " when this list opened. New arrivals stay unread. Refresh to include them.",
                  " 打开列表时的通知。之后到达的通知保留未读，刷新后可包含。",
                )}
              </p>
            </>
          )}
          {data && !data.items.length && (
            <p>{t("No notifications", "暂无通知")}</p>
          )}
          <ul>
            {data?.items.map((item) => {
              const entry = targets.find(
                (e) => e.session.id === item.target?.sid,
              );
              return (
                <li
                  key={item.id}
                  data-request={
                    item.kind === "approval" || item.kind === "input"
                  }
                >
                  <div>
                    <strong>
                      {entry ? (
                        <>
                          <bdi>{entry.title}</bdi> ·{" "}
                        </>
                      ) : null}
                      {copy[item.kind][0]}
                    </strong>
                    <span>
                      {entry?.projectName && (
                        <>
                          <bdi>{entry.projectName}</bdi> ·{" "}
                        </>
                      )}
                      {item.read ? t("Read", "已读") : t("Unread", "未读")} ·{" "}
                      {localTime(item.at, t)}
                    </span>
                  </div>
                  {item.target && (
                    <button onClick={() => void act(item, false)}>
                      {copy[item.kind][1]}
                    </button>
                  )}
                  {!item.read && (
                    <button onClick={() => void act(item, true)}>
                      {t("Mark read", "标为已读")}
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
          {data?.next && (
            <button
              onClick={() => {
                page(data.next);
                publish(undefined);
                report(undefined);
              }}
            >
              {t("Older notifications", "更早的通知")}
            </button>
          )}
          <button onClick={() => dialog.current?.close()}>
            {t("Close notifications", "关闭通知")}
          </button>
        </fieldset>
      </dialog>
    </>
  );
}
