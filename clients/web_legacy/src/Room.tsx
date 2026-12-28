import { FileReview } from "./FileReview";
import { localTime, errorHint } from "./locale";
import type { Display } from "./display";
import { DisplayPanel } from "./DisplayPanel";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { Handoff, type Result } from "./Handoff";
import { SessionTools } from "./SessionTools";
import { TurnPreview, TurnSettings, useSettings } from "./TurnSettings";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, type Identity } from "./api";
import { advance, hasEvidence, initial } from "./replay";
import { draftScope, snapshot, type Library, type Snapshot } from "./sessions";
import { anotherInput, recover, retire, type Drafts } from "./drafts";
import { selection } from "./useReading";
import {
  content,
  available,
  expected,
  readReceipt,
  sendCommand,
  type Action,
  type Expected,
} from "./commands";
import { Reconciliation } from "./Reconciliation";
import { LiveControls } from "./LiveControls";
import { InputTools, useFiles } from "./InputTools";
import { NativeSession } from "./NativeSession";

type Props = {
  hash: string;
  fromAlert: boolean;
  drafts: Drafts;
  seen: Map<string, number>;
  retain: (sessions: Library["sessions"]) => void;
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
  const [room, setRoom] = useState(props.room);
  const [result, report] = useState<Result>();
  const replace = useCallback(
    (next: Snapshot) => {
      // Keep the local request ID across its own switch, even if the receipt was lost.
      // A later change from another device must retire that receipt.
      if (next.draftReset !== room.draftReset) report(undefined);
      else if (next.bindingId !== room.bindingId || next.epoch !== room.epoch) {
        report((last) =>
          (last?.state === "completed" || last?.state === "unknown") &&
          last.target === next.profile &&
          next.epoch === room.epoch
            ? { key: last.key, state: last.state }
            : undefined,
        );
      }
      setRoom(next);
    },
    [room.bindingId, room.epoch, room.draftReset],
  );
  return (
    <BoundRoom
      {...props}
      key={JSON.stringify([
        room.epoch,
        room.bindingId,
        room.draftReset,
        draftScope(room),
      ])}
      room={room}
      replace={replace}
      result={result}
      report={report}
    />
  );
}

function BoundRoom({
  hash,
  fromAlert,
  seen,
  retain,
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
  const transferPicker = useRef<
    ((target: import("./transfer").Target) => boolean) | null
  >(null);
  const [working, pause] = useState(false);
  const [state, set] = useState(() => initial(room));
  const latest = useRef(state);
  const older = useRef(Infinity);
  const configurable = /^mock(-[a-z0-9]{1,24})?$/.test(state.profile);
  const [saved] = useState(() => drafts.open(room));
  useLayoutEffect(() => saved.activate(), [saved]);
  const { draft, unsent, submitted } = useSyncExternalStore(
    saved.subscribe,
    () => saved.data.composition,
  );
  function compose(patch: Partial<typeof saved.data.composition>) {
    const composition = { ...saved.data.composition, ...patch };
    if (patch.draft === undefined) saved.save({ composition });
    else {
      const input = composer.current;
      saved.save({
        composition,
        selection:
          input && input.value === patch.draft ? selection(input) : null,
      });
    }
  }
  function edit(draft: string) {
    if (notice?.resourceRefused && draft !== saved.data.composition.draft)
      notify(null);
    const sent = saved.data.composition.submitted;
    compose({
      draft,
      ...(sent?.consumeSlash && {
        submitted: { ...sent, consumeSlash: false },
      }),
    });
  }
  const [connection, online] = useState<
    false | { display: Display | undefined }
  >(false);
  const connected = !!connection;
  const [retry, wake] = useState(0);
  const [managing, lock] = useState(false);
  const [pending, wait] = useState(false);
  const [notice, notify] = useState<{
    command: string;
    request?: string;
    target?: Expected;
    decisionTurn?: { id: string; through: number };
    recovered?: boolean;
    conflict: boolean;
    refused: boolean;
    resourceRefused?: boolean;
    grokRefused?: boolean;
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
        const target = Math.min(
          older.current,
          Number(saved.data.reading?.seq) || Infinity,
        );
        const { next, display } = await advance(user, latest.current, target);
        if (!live) return;
        if (
          next.bindingId !== room.bindingId ||
          next.epoch !== room.epoch ||
          next.draftReset !== saved.draftReset ||
          draftScope(next) !== saved.scope
        ) {
          replace(next);
          return;
        }
        const view = display && display.serial >= serial ? display : undefined;
        if (view) serial = view.serial;
        // Acknowledgement precedes native dispatch. Only a synchronized,
        // authorized refusal of this exact start can recover the text.
        const sent = saved.data.composition.submitted;
        if (
          sent?.turnId &&
          next.native &&
          hasEvidence(next) &&
          next.high === next.through &&
          next.revision >= sent.revision &&
          !(
            next.active?.turnId === sent.turnId &&
            (next.active.state === "accepted" ||
              next.active.state === "cancelling")
          )
        ) {
          if (
            next.active?.turnId !== sent.turnId &&
            next.activity.some(
              (event) =>
                event.turnId === sent.turnId &&
                event.refusedRequest === sent.command,
            )
          ) {
            saved.save(recover(saved.data.composition));
          } else compose({ submitted: null });
        }
        // A stale decision still explains a conflict during the same turn.
        // Clear it only after observing a subsequent turn on this binding.
        if (next.native?.provider === "claude" && next.high === next.through) {
          notify((current) => {
            const turn = current?.decisionTurn;
            if (
              !turn ||
              !current.conflict ||
              current.target ||
              current.recovered
            )
              return current;
            return (next.active && next.active.turnId !== turn.id) ||
              next.activity.some(
                (e) => e.seq > turn.through && e.turnId && e.turnId !== turn.id,
              )
              ? null
              : current;
          });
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
  }, [user, retry, working, room.bindingId, room.epoch, saved, replace]);

  const checked = useRef({ draft: "", status: "" });
  function checkReceipt(kind: "draft" | "status") {
    checked.current[kind] = "";
    refresh();
  }
  useEffect(() => {
    if (pending || !connected || !state.native) return;
    function lookup(
      kind: "draft" | "status",
      command: string,
      target: Expected,
    ) {
      // Reconnecting and catching up the timeline can happen many times.
      // Only a newer revision or an explicit check warrants another lookup.
      const key =
        command +
        (state.revision > target.revision ? ":advanced" : "") +
        ((state.native?.provider === "pi" ||
          state.native?.provider === "rpi") &&
        (target.type === "turn.steer" || target.type === "turn.follow_up")
          ? ":" +
            (state.active?.turnId === target.turnId
              ? state.active?.state
              : "ended") +
            ":" +
            Math.floor(state.through / 32)
          : "");
      if (checked.current[kind] === key) return;
      checked.current[kind] = key;
      void readReceipt(user, state, command, target).then(
        (reply) => {
          if (!mounted.current || checked.current[kind] !== key) return;
          if (kind === "draft") {
            if (saved.data.composition.submitted?.command !== command) return;
            drafts.settle(state, command, reply);
          }
          if (reply && target.type !== "turn.start")
            accepted((prior) => Math.max(prior, reply.revision));
          notify((message) => {
            if (message && message.command !== command) return message;
            if (reply || (!message && kind === "status")) return null;
            return {
              command,
              code: "",
              refused: true,
              recovered: kind === "draft",
              conflict: false,
            };
          });
        },
        (error: unknown) => {
          if (
            mounted.current &&
            checked.current[kind] === key &&
            (error instanceof IdentityChanged ||
              (error instanceof Failure && error.status === 401))
          )
            failure.current(error);
        },
      );
    }
    if (submitted && !submitted.turnId)
      lookup("draft", submitted.command, {
        revision: submitted.revision,
        ...(submitted.delivery ?? { type: "turn.start" }),
      });
    if (notice?.target) lookup("status", notice.command, notice.target);
  }, [pending, connected, state, submitted, notice, user, drafts, saved]);

  // Shared and other nonnative conversations have no Navigator. Advance
  // their page-local cursor only after presenting an authorized timeline.
  useEffect(() => {
    if (!state.native) seen.set(state.sid, state.through);
  }, [seen, state.native, state.sid, state.through]);

  const readOnly =
    state.shared || state.archived || state.profile === "rpi-history";
  const canAppend =
    (state.native?.provider === "pi" || state.native?.provider === "rpi") &&
    anotherInput(saved.data.composition, state.active?.turnId);
  const current = !managing && connected && !pending && state.revision >= ack;
  const frozen = switching || working || !!state.handoff;
  const synced = current && !frozen;
  const ready = synced && !readOnly;
  const files = useFiles(configurable && ready);
  const selected = files.items.length > 0;
  const responds =
    (configurable || (state.native && !readOnly)) &&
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
    const delivery =
      action.type === "queue.add" ||
      action.type === "turn.steer" ||
      action.type === "turn.follow_up";
    const nativeDraft =
      state.native && (action.type === "turn.start" || delivery);
    const body = saved.data.composition;
    const append =
      canAppend &&
      body.submitted === submitted &&
      (action.type === "turn.steer" || action.type === "turn.follow_up");
    if (
      !synced ||
      (nativeDraft && ((body.submitted && !append) || body.draft !== draft)) ||
      (state.native &&
        delivery &&
        (!body.delivery ||
          body.delivery.type !== action.type ||
          !available(state, body.delivery) ||
          body.inputs)) ||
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
    let refresh = true;
    const value = draft;
    // Retire the sendable draft before any asynchronous work. Only a
    // definite refusal may put it back, and newer edits always win.
    if (nativeDraft) {
      const compact =
        action.type === "turn.start" &&
        action.payload.content[0]?.type === "native_command" &&
        action.payload.content[0].name === "compact";
      const { inputs } = saved.data.composition;
      compose({
        ...(!compact && { draft: "", inputs: undefined, delivery: undefined }),
        ...(append &&
          body.submitted && {
            earlier: [...(body.earlier ?? []), body.submitted],
          }),
        submitted: {
          ...(delivery && body.delivery && { delivery: body.delivery }),
          command,
          value: compact ? "/compact" : value,
          turnId: null,
          revision: state.revision,
          ...(compact
            ? { compact: true, consumeSlash: value.trim() === "/compact" }
            : inputs
              ? { inputs }
              : {}),
        },
      });
    }
    wait(true);
    notify(null);
    try {
      const { revision, turnId } = await sendCommand(
        user,
        state,
        command,
        action,
      );
      if (nativeDraft) drafts.settle(state, command, { revision, turnId });
      if (!mounted.current) return;
      accepted(revision);
      // Keep the current reader mounted through queue-only edits. The
      // next poll still gates further commands on this receipt revision.
      refresh = !action.type.startsWith("queue.");
      if (
        !nativeDraft &&
        ["turn.start", "turn.follow_up", "turn.steer", "queue.add"].includes(
          action.type,
        ) &&
        saved.data.composition.draft === value
      )
        edit("");
    } catch (error) {
      // Only the write response carries a validated code and matching
      // request ID. A failed receipt lookup can also return HTTP 403.
      const refused =
        error instanceof Failure &&
        !!error.code &&
        [400, 403, 404, 409, 410, 413, 422, 426, 429].includes(error.status);
      if (
        state.native &&
        error instanceof Failure &&
        (error.status === 403 || error.status === 404) &&
        !(error instanceof IdentityChanged)
      ) {
        // A write refusal does not imply that the conversation is hidden.
        // Recheck read access before restoring any text, never retry the write.
        try {
          const fresh = await snapshot(user, state.sid);
          if (draftScope(fresh) !== saved.scope) {
            if (mounted.current) replace(fresh);
            return;
          }
        } catch (readError) {
          if (mounted.current) failure.current(readError);
          return;
        }
      } else if (lost(error)) {
        if (mounted.current) failure.current(error);
        return;
      }
      if (nativeDraft && refused) drafts.settle(state, command, null);
      if (!mounted.current) return;
      // sendCommand already checked for a receipt at the original revision.
      if (state.native && !refused)
        checked.current[nativeDraft ? "draft" : "status"] = command;
      notify({
        command,
        ...(state.native &&
          !nativeDraft &&
          !refused && {
            target: expected(state, action),
          }),
        ...(state.native?.provider === "claude" &&
          state.active &&
          (action.type === "approval.respond" ||
            action.type === "input.respond") && {
            decisionTurn: { id: state.active.turnId, through: state.through },
          }),
        ...(action.type === "approval.respond" && {
          request: action.payload.approvalId,
        }),
        ...(action.type === "input.respond" && {
          request: action.payload.inputId,
        }),
        grokRefused:
          state.native?.provider === "grok" &&
          action.type === "turn.start" &&
          refused &&
          (error.status === 409 || error.status === 422),
        recovered:
          refused &&
          error.status === 404 &&
          !!nativeDraft &&
          action.type === "turn.start" &&
          action.payload.content[0]?.type === "text",
        resourceRefused:
          refused &&
          (error.code === "PREVIEW_EXPIRED" ||
            error.code === "INVALID_ARGUMENT") &&
          action.type === "turn.start" &&
          !!action.payload.overrides &&
          "resource" in action.payload.overrides,
        code: error instanceof Failure ? error.code : "",
        conflict:
          error instanceof Failure &&
          error.status === 409 &&
          (!state.native || refused),
        refused: refused && error.status !== 409,
      });
    } finally {
      sending.current = false;
      if (mounted.current) {
        if (action.type === "turn.start" && settings.changed) settings.set({});
        wait(false);
        if (refresh) {
          online(false);
          wake((n) => n + 1);
        }
        if (document.activeElement === document.body)
          (readOnly ? activity : composer).current?.focus();
      }
    }
  }
  const handoff = (
    <>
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
      {(configurable ||
        state.profile === "claude" ||
        state.profile === "rpi") &&
        !readOnly &&
        (!state.active || switching) && (
          <Handoff
            picker={transferPicker}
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
    </>
  );
  if (state.native)
    return (
      <NativeSession
        transferPicker={transferPicker}
        handoff={handoff}
        loadEarlier={(seq) => {
          older.current = seq;
        }}
        display={
          connection && !working && !state.archived
            ? connection.display
            : undefined
        }
        hash={hash}
        fromAlert={fromAlert}
        seen={seen}
        retain={retain}
        drafts={drafts}
        saved={saved}
        unconfirmed={
          !pending && submitted && !submitted.turnId ? submitted : undefined
        }
        blocked={!!submitted && !canAppend}
        restore={(index) => {
          const item = unsent[index];
          if (!item || submitted) return;
          const { inputs, delivery } = saved.data.composition;
          const keep = unsent.filter((_, i) => i !== index);
          if (inputs || delivery)
            keep.push({
              value: draft,
              ...(inputs && { inputs }),
              ...(delivery && { delivery }),
            });
          else if (draft) keep.push(draft);
          compose({
            unsent: keep,
            draft: typeof item === "string" ? item : item.value,
            inputs: typeof item === "string" ? undefined : item.inputs,
            delivery: typeof item === "string" ? undefined : item.delivery,
          });
          composer.current?.focus();
        }}
        discard={(index) => {
          if (index !== undefined)
            compose({ unsent: unsent.filter((_, i) => i !== index) });
          else if (
            submitted &&
            !submitted.turnId &&
            saved.data.composition.submitted === submitted
          ) {
            compose(retire(saved.data.composition));
            notify(null);
          }
          composer.current?.focus();
        }}
        state={state}
        target={state.native}
        user={user}
        t={t}
        home={home}
        add={add}
        notice={notice}
        dismiss={() => notify(null)}
        connected={connected}
        ready={ready}
        draft={draft}
        unsent={unsent}
        edit={edit}
        composer={composer}
        submit={submit}
        refresh={refresh}
        checkReceipt={checkReceipt}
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
      {handoff}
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
          value={readOnly ? "" : draft}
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
