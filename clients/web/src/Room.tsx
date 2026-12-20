import { useEffect, useRef, useState } from "react";
import { SessionTools } from "./SessionTools";
import { TurnPreview, TurnSettings, useSettings } from "./TurnSettings";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, request, text, type Identity } from "./api";
import { advance, initial } from "./replay";
import { check, sequence, type Snapshot } from "./sessions";

type Props = {
  drafts: Map<string, string>;
  user: Identity;
  room: Snapshot;
  t: Copy;
  denied: (error: unknown) => void;
};
function lost(error: unknown) {
  return (
    error instanceof IdentityChanged ||
    (error instanceof Failure && [401, 403, 404].includes(error.status))
  );
}
export function Room({ drafts, user, room, t, denied }: Props) {
  const [state, set] = useState(() => initial(room));
  const latest = useRef(state);
  const configurable = /^mock(-[a-z0-9]{1,24})?$/.test(state.profile);
  const [draft, edit] = useState(() => drafts.get(room.sid) ?? "");
  useEffect(() => {
    if (draft) drafts.set(room.sid, draft);
    else drafts.delete(room.sid);
  }, [draft, room.sid, drafts]);
  const [connected, online] = useState(false);
  const [retry, wake] = useState(0);
  const [managing, lock] = useState(false);
  const [pending, wait] = useState(false);
  const [notice, notify] = useState("");
  const [ack, accepted] = useState(0);
  const mounted = useRef(false);
  const failure = useRef(denied);
  const settings = useSettings(user, room.sid, failure);
  const activity = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const log = activity.current;
    if (log && log !== document.activeElement) log.scrollTop = log.scrollHeight;
  }, [state.through]);
  useEffect(() => {
    failure.current = denied;
  }, [denied]);
  useEffect(() => {
    mounted.current = true;
    const reset = () => {
      online(false);
      wake((n) => n + 1);
    };
    window.addEventListener("offline", reset);
    window.addEventListener("online", reset);
    return () => {
      mounted.current = false;
      window.removeEventListener("offline", reset);
      window.removeEventListener("online", reset);
    };
  }, []);
  useEffect(() => {
    let live = true;
    let timer: number;
    async function poll() {
      if (!navigator.onLine) {
        online(false);
        return;
      }
      try {
        const next = await advance(user, latest.current);
        if (!live) return;
        latest.current = next;
        set(next);
        online(next.high === next.through);
        timer = window.setTimeout(
          poll,
          next.high > next.through ? 0 : next.active ? 110 : 600,
        );
      } catch (error) {
        if (!live) return;
        online(false);
        if (lost(error)) {
          failure.current(error);
          return;
        }
        timer = window.setTimeout(poll, 1500);
      }
    }
    void poll();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [user, retry]);

  const readOnly =
    state.shared || state.archived || state.profile === "rpi-history";
  const ready =
    !managing && !readOnly && connected && !pending && state.revision >= ack;
  async function submit() {
    if (
      !ready ||
      !navigator.onLine ||
      (!state.active && settings.changed && (!configurable || !settings.valid))
    )
      return;
    const command = crypto.randomUUID();
    const turn = state.active;
    const value = draft;
    wait(true);
    notify("");
    try {
      const reply = await request("sessions/" + state.sid + "/commands", user, {
        version: 1,
        kind: "command",
        id: command,
        sessionId: state.sid,
        expectedRevision: state.revision,
        type: turn ? "turn.interrupt" : "turn.start",
        payload: turn
          ? { turnId: turn.turnId }
          : {
              content: [{ type: "text", text: value }],
              ...(settings.changed ? { overrides: settings.options } : {}),
            },
      });
      if (!mounted.current) return;
      check(
        reply.kind === "ack" &&
          reply.version === 1 &&
          reply.status === "accepted" &&
          reply.requestId === command &&
          text(reply.turnId) &&
          (!turn || reply.turnId === turn.turnId),
      );
      const revision = sequence(reply.revision);
      check(revision > state.revision);
      accepted(revision);
      if (!turn) edit((old) => (old === value ? "" : old));
    } catch (error) {
      if (!mounted.current) return;
      if (lost(error)) {
        failure.current(error);
        return;
      }
      notify(command);
    } finally {
      if (mounted.current) {
        if (!turn && settings.changed) settings.set({});
        wait(false);
        online(false);
        wake((n) => n + 1);
      }
    }
  }
  return (
    <>
      <h3>
        {state.shared ? t("Shared session", "共享会话") : t("Session", "会话")}{" "}
        · {state.profile}
      </h3>
      <div className="bar">
        <p data-testid="cursor">
          {t("Through event", "已同步事件")} {state.through}
        </p>
        <span role="status">
          {connected
            ? t("Connected", "已连接")
            : t("Offline or syncing", "离线或同步中")}
        </span>
        <button
          onClick={() => {
            online(false);
            wake((n) => n + 1);
          }}
        >
          {t("Reconnect", "重新连接")}
        </button>
      </div>
      {!state.shared && (
        <SessionTools
          t={t}
          user={user}
          room={state}
          busy={managing}
          lock={lock}
          disabled={!connected || pending || state.revision < ack}
          denied={denied}
          refresh={() => {
            online(false);
            wake((n) => n + 1);
          }}
        />
      )}
      <div data-testid="messages">
        {!state.messages.length && <p>{t("No messages yet", "暂无消息")}</p>}
        {state.messages.map((m) => (
          <section className="bubble" key={m.itemId} data-item={m.itemId}>
            <strong>{m.role}</strong> {m.source && <small>{m.source}</small>}
            <pre>{m.text}</pre>
          </section>
        ))}
      </div>
      {state.active && (
        <p className="origin">
          {state.active.state} · {state.active.turnId} · {state.active.source}
        </p>
      )}
      <div
        ref={activity}
        className="activity"
        aria-label={t("Activity", "活动")}
        tabIndex={0}
      >
        {state.events.map((e) => (
          <div data-seq={e.seq} key={e.seq}>
            #{e.seq} {e.label}
          </div>
        ))}
      </div>
      {notice && (
        <p role="alert">
          {t(
            "Check the result before retrying. Request",
            "重试前请核对结果。请求号",
          )}{" "}
          <code>{notice}</code>
        </p>
      )}
      {readOnly && (
        <p>
          {state.archived
            ? t("Archived session", "已归档会话")
            : state.shared
              ? t("View only", "仅可查看")
              : t("Read-only history", "只读历史")}
        </p>
      )}
      <label>
        {t("Message", "消息")}
        <textarea
          rows={3}
          disabled={readOnly}
          maxLength={8192}
          value={draft}
          onChange={(e) => edit(e.target.value)}
        />
      </label>
      {configurable && !state.shared && (
        <>
          <TurnSettings
            settings={settings}
            t={t}
            disabled={!ready || !!state.active}
          />
          <TurnPreview settings={settings} t={t} />
        </>
      )}
      {state.active ? (
        <button
          key={"interrupt-" + state.active.turnId}
          className="primary"
          disabled={
            !ready ||
            !["running", "accepted", "dispatched"].includes(state.active.state)
          }
          onClick={submit}
        >
          {t("Interrupt", "中断")}
        </button>
      ) : (
        <button
          key={"send-" + state.revision}
          className="primary"
          disabled={
            !ready ||
            !draft.trim() ||
            !settings.valid ||
            (!configurable && settings.changed)
          }
          onClick={submit}
        >
          {t("Send", "发送")}
        </button>
      )}
    </>
  );
}
