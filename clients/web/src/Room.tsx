import { FileReview } from "./FileReview";
import { localTime, errorHint } from "./locale";
import type { Display } from "./display";
import { DisplayPanel } from "./DisplayPanel";
import { useEffect, useRef, useState } from "react";
import { Handoff, type Result } from "./Handoff";
import { SessionTools } from "./SessionTools";
import { TurnPreview, TurnSettings, useSettings } from "./TurnSettings";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, type Identity } from "./api";
import { advance, hasEvidence, initial } from "./replay";
import type { Snapshot } from "./sessions";
import { content, sendCommand, type Action } from "./commands";
import { Reconciliation } from "./Reconciliation";
import { LiveControls } from "./LiveControls";
import { InputTools, useFiles } from "./InputTools";
import { NativeSession } from "./NativeSession";

type Props = {
  drafts: Map<string, string>;
  user: Identity;
  room: Snapshot;
  t: Copy;
  denied: (error: unknown) => void;
  home: () => void;
  add: () => void;
};
function lost(error: unknown) {
  return (
    error instanceof IdentityChanged ||
    (error instanceof Failure && [401, 403, 404].includes(error.status))
  );
}
export function Room(props: Props) {
  const [room, replace] = useState(props.room);
  const [result, report] = useState<Result>();
  return (
    <BoundRoom
      {...props}
      key={JSON.stringify([room.epoch, room.bindingId])}
      room={room}
      replace={replace}
      result={result}
      report={report}
    />
  );
}

function BoundRoom({
  drafts,
  user,
  room,
  t,
  denied,
  home,
  add,
  replace,
  result,
  report,
}: Props & {
  replace: (room: Snapshot) => void;
  result: Result | undefined;
  report: (result: Result) => void;
}) {
  const [switching, show] = useState(false);
  const [working, pause] = useState(false);
  const [state, set] = useState(() => initial(room));
  const latest = useRef(state);
  const configurable = /^mock(-[a-z0-9]{1,24})?$/.test(state.profile);
  const [{ draft, unsent }, updateDraft] = useState<{
    draft: string;
    unsent?: string;
  }>(() => ({ draft: drafts.get(room.sid) ?? "" }));
  function edit(draft: string) {
    updateDraft((old) => ({ ...old, draft }));
  }
  const submitted = useRef<{
    command: string;
    turnId: string;
    revision: number;
    target: Snapshot["native"];
    value: string;
  } | null>(null);
  useEffect(() => {
    if (draft) drafts.set(room.sid, draft);
    else drafts.delete(room.sid);
  }, [draft, room.sid, drafts]);
  const [connection, online] = useState<
    false | { display: Display | undefined }
  >(false);
  const connected = !!connection;
  const [retry, wake] = useState(0);
  const [managing, lock] = useState(false);
  const [pending, wait] = useState(false);
  const [notice, notify] = useState<{
    command: string;
    conflict: boolean;
    code: string;
  } | null>(null);
  const outcome = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (result) outcome.current?.focus();
  }, [result]);
  const composer = useRef<HTMLTextAreaElement>(null);
  const sending = useRef(false);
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
    if (working) return;
    let live = true;
    let timer: number;
    // HTTP snapshots may repeat a serial as permissions narrow. A lower
    // serial cannot restore an item cleared during this polling generation.
    let serial = 0;
    async function poll() {
      if (!navigator.onLine) {
        online(false);
        return;
      }
      try {
        const { next, display } = await advance(user, latest.current);
        if (!live) return;
        if (next.bindingId !== room.bindingId || next.epoch !== room.epoch) {
          replace(next);
          return;
        }
        const view = display && display.serial >= serial ? display : undefined;
        if (view) serial = view.serial;
        // Acknowledgement precedes native dispatch. Only a synchronized,
        // authorized refusal of this exact start can recover the text.
        const sent = submitted.current;
        if (next.archived || next.native?.provider !== "rpi") {
          submitted.current = null;
          if (room.native?.provider === "rpi")
            updateDraft((old) => (old.unsent ? { draft: old.draft } : old));
        } else if (
          sent &&
          next.high === next.through &&
          next.revision >= sent.revision &&
          !(
            next.active?.turnId === sent.turnId &&
            next.active.state === "accepted"
          )
        ) {
          submitted.current = null;
          if (
            next.active?.turnId !== sent.turnId &&
            JSON.stringify(next.native) === JSON.stringify(sent.target) &&
            next.activity.some(
              (event) =>
                event.turnId === sent.turnId &&
                event.refusedRequest === sent.command,
            )
          ) {
            updateDraft(({ draft }) =>
              draft ? { draft, unsent: sent.value } : { draft: sent.value },
            );
          }
        }
        latest.current = next;
        if (next.archived || next.shared || next.active) show(false);
        set(next);
        online(next.high === next.through ? { display: view } : false);
        timer = window.setTimeout(
          poll,
          next.high > next.through ? 0 : next.active ? 110 : 600,
        );
      } catch (error) {
        if (!live) return;
        serial = 0;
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
  }, [user, retry, working, room.bindingId, room.epoch, room.native, replace]);

  const readOnly =
    state.shared || state.archived || state.profile === "rpi-history";
  const current = !managing && connected && !pending && state.revision >= ack;
  const frozen = switching || working || !!state.handoff;
  const synced = current && !frozen;
  const ready = synced && !readOnly;
  const files = useFiles(configurable && ready);
  const selected = files.items.length > 0;
  const responds =
    (configurable || (state.native?.provider === "codex" && !readOnly)) &&
    !state.archived &&
    !!state.active &&
    !!(state.controls.approval || state.controls.input);
  const live = state.active;
  const reviewReady = ready && hasEvidence(state);
  function refresh() {
    online(false);
    wake((n) => n + 1);
  }
  const tools = !state.shared && (
    <SessionTools
      t={t}
      user={user}
      room={state}
      busy={managing}
      key={state.bindingId}
      lock={lock}
      disabled={frozen || !connected || pending || state.revision < ack}
      denied={denied}
      refresh={refresh}
    />
  );
  async function submit(action: Action) {
    const response =
      action.type === "approval.respond" || action.type === "input.respond";
    if (
      !synced ||
      (selected &&
        ["turn.start", "turn.follow_up", "turn.steer", "queue.add"].includes(
          action.type,
        )) ||
      (action.type === "dispatch.resolve" && !reviewReady) ||
      sending.current ||
      !navigator.onLine ||
      (response ? !responds : readOnly)
    )
      return;
    sending.current = true;
    const command = crypto.randomUUID();
    const value = draft;
    wait(true);
    notify(null);
    try {
      const { revision, turnId } = await sendCommand(
        user,
        state,
        command,
        action,
      );
      if (!mounted.current) return;
      accepted(revision);
      if (
        turnId &&
        action.type === "turn.start" &&
        state.native?.provider === "rpi"
      )
        submitted.current = {
          command,
          turnId,
          revision,
          target: state.native,
          value,
        };
      if (
        ["turn.start", "turn.follow_up", "turn.steer", "queue.add"].includes(
          action.type,
        )
      ) {
        updateDraft((old) => (old.draft === value ? { draft: "" } : old));
      }
    } catch (error) {
      if (!mounted.current) return;
      if (lost(error)) {
        failure.current(error);
        return;
      }
      notify({
        command,
        code: error instanceof Failure ? error.code : "",
        conflict: error instanceof Failure && error.status === 409,
      });
    } finally {
      sending.current = false;
      if (mounted.current) {
        if (action.type === "turn.start" && settings.changed) settings.set({});
        wait(false);
        online(false);
        wake((n) => n + 1);
        if (document.activeElement === document.body)
          (readOnly ? activity : composer).current?.focus();
      }
    }
  }
  if (state.native)
    return (
      <NativeSession
        state={state}
        target={state.native}
        user={user}
        t={t}
        home={home}
        add={add}
        notice={notice}
        connected={connected}
        ready={ready}
        draft={draft}
        unsent={unsent}
        edit={edit}
        composer={composer}
        submit={submit}
        refresh={refresh}
      >
        {tools}
      </NativeSession>
    );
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
        <button onClick={refresh}>{t("Reconnect", "重新连接")}</button>
      </div>
      {tools}
      {result && !readOnly && (
        <p role="status" ref={outcome} tabIndex={-1} className="handoff-result">
          {result.state === "completed"
            ? t("Transfer received", "交接已接收")
            : result.state === "failed"
              ? t(
                  "Transfer rejected. The original target remains active.",
                  "交接被拒绝，仍使用原目标。",
                )
              : result.state === "closed"
                ? t("Attempt closed without retry", "尝试已关闭，未重发")
                : t(
                    "Delivery unknown. Do not resend. Check the receipt.",
                    "交付结果未知，请勿重发，先核对回执。",
                  )}{" "}
          · {t("Request", "请求号")} <code>{result.key}</code>
        </p>
      )}
      {configurable && !readOnly && (!state.active || switching) && (
        <Handoff
          t={t}
          user={user}
          room={state}
          open={switching}
          show={show}
          ready={current && !files.pending && !state.active}
          busy={working}
          wait={(flag) => {
            pause(flag);
            if (flag) online(false);
            if (!flag) {
              online(false);
              wake((n) => n + 1);
            }
          }}
          report={report}
          denied={denied}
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
        role="region"
        aria-label={t("Activity", "活动")}
        tabIndex={0}
      >
        {state.events.map((e) => (
          <div data-seq={e.seq} key={e.seq}>
            <time dateTime={e.timestamp}>{localTime(e.timestamp, t)}</time> #
            {e.seq} {e.label}
          </div>
        ))}
      </div>
      {notice && (
        <p role="alert">
          {errorHint(notice.code, t)}{" "}
          {notice.conflict
            ? t(
                "Conflict. Refreshing without resending. Request",
                "操作冲突，正在刷新，未重发。请求号",
              )
            : t(
                "Check the result before retrying. Request",
                "重试前请核对结果。请求号",
              )}{" "}
          <code>{notice.command}</code>
        </p>
      )}
      {!state.shared && connected && live?.state !== "unknown" && (
        <FileReview user={user} t={t} target={{ sid: state.sid }} />
      )}
      {configurable && !readOnly && live?.state === "unknown" && (
        <Reconciliation
          user={user}
          key={JSON.stringify([
            state.epoch,
            state.controls.resolution?.attemptId,
            reviewReady,
          ])}
          server={user.serverId}
          state={state}
          t={t}
          disabled={!reviewReady}
          send={submit}
        />
      )}
      {configurable && !state.archived && (
        <LiveControls state={state} t={t} disabled={!synced} send={submit} />
      )}
      {readOnly && (
        <p>
          {state.archived
            ? t("Archived session", "已归档会话")
            : state.shared
              ? responds
                ? t(
                    "Only the listed requests can be answered.",
                    "仅可应答上方列出的请求。",
                  )
                : t("View only", "仅可查看")
              : t("Read-only history", "只读历史")}
        </p>
      )}
      {connection && !working && !state.archived && connection.display && (
        <DisplayPanel view={connection.display} t={t} />
      )}
      <label>
        {t("Message", "消息")}
        <textarea
          {...files.events}
          ref={composer}
          rows={3}
          disabled={readOnly}
          maxLength={8192}
          value={state.shared ? "" : draft}
          onChange={(e) => edit(e.target.value)}
        />
      </label>
      {configurable && !state.shared && (
        <>
          {!readOnly && (
            <InputTools
              user={user}
              room={state}
              t={t}
              files={files}
              options={settings.options}
              denied={denied}
              disabled={!ready || !settings.valid}
            />
          )}
          <TurnSettings
            settings={settings}
            t={t}
            disabled={!ready || files.pending}
            active={!!state.active}
          />
          <TurnPreview settings={settings} t={t} />
        </>
      )}
      <div className="session-actions">
        {live ? (
          <button
            key={"interrupt-" + live.turnId}
            className="primary"
            disabled={
              !ready ||
              ![
                "running",
                "accepted",
                "dispatched",
                "waiting_input",
                "waiting_approval",
              ].includes(live.state)
            }
            onClick={() =>
              submit({
                type: "turn.interrupt",
                payload: { turnId: live.turnId },
              })
            }
          >
            {t("Interrupt", "中断")}
          </button>
        ) : (
          <button
            key={"send-" + state.revision}
            className="primary"
            disabled={
              !ready ||
              selected ||
              !draft.trim() ||
              state.controls.blocksStart ||
              !settings.valid ||
              (!configurable && settings.changed)
            }
            onClick={() =>
              submit({
                type: "turn.start",
                payload: {
                  ...content(draft),
                  ...(settings.changed ? { overrides: settings.options } : {}),
                },
              })
            }
          >
            {t("Send", "发送")}
          </button>
        )}
        {configurable && !readOnly && (
          <>
            <button
              disabled={
                !ready ||
                selected ||
                !draft.trim() ||
                settings.changed ||
                state.controls.queue.length >= 64 ||
                live?.state === "unknown"
              }
              onClick={() =>
                submit({
                  type: "queue.add",
                  payload: { bindingId: state.bindingId, ...content(draft) },
                })
              }
            >
              {t("Add to queue", "加入队列")}
            </button>
            {live && state.controls.steer && (
              <button
                key={"steer-" + live.turnId}
                disabled={
                  !ready || selected || !draft.trim() || settings.changed
                }
                onClick={() =>
                  submit({
                    type: "turn.steer",
                    payload: { turnId: live.turnId, ...content(draft) },
                  })
                }
              >
                {t("Steer current turn", "引导当前轮次")}
              </button>
            )}
            {live && state.controls.followUp && (
              <button
                key={"follow-" + live.turnId}
                disabled={
                  !ready || selected || !draft.trim() || settings.changed
                }
                onClick={() =>
                  submit({
                    type: "turn.follow_up",
                    payload: { turnId: live.turnId, ...content(draft) },
                  })
                }
              >
                {t("Native follow-up", "原生后续输入")}
              </button>
            )}
          </>
        )}
      </div>
    </>
  );
}
