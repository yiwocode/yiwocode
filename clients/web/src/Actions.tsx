import { validReferences } from "./transfer";
import { msg, type Copy } from "./i18n";
import { region } from "./i18n";
import { errorHint, localTime } from "./locale";
import { agentNames } from "./native";
import { pendingItems } from "./notifications";
import { printable } from "./Reading";
import { Failure } from "./api";
import { useRef, useState, useEffect, useLayoutEffect } from "react";
import { Popup, Section, toast, useAgents, useLook, useText } from "./UI";
import { useStudio } from "./Studio";
import { phase } from "./navigation";
import { Icon, down, more, spacer } from "./Symbols";
import { type Conversation } from "./useConversation";
import { type ModelChoice, ThinkingMenu } from "./Models";
import * as transfer from "./transfer";
import { destinations, snapshot } from "./sessions";
import {
  list,
  mark,
  destination,
  type InboxPage,
  type Alert,
} from "./notifications";

const stages = {
  target: "actions.transferTarget",
  reserve: "actions.transferReserve",
  verify: "actions.transferVerify",
  cancel: "actions.transferCancel",
  confirm: "actions.transferConfirm",
} as const;

function transferError(t: Copy, stage: keyof typeof stages, error: unknown) {
  const title = msg(t, stages[stage]);
  const unknown = msg(t, "actions.cannotVerifyTheTransferRefreshTheSession");
  if (!(error instanceof Failure)) return title + " · " + unknown;
  const hint = errorHint(error.code, t);
  const detail = () => {
    switch (error.status) {
      case 410:
        return msg(
          t,
          stage === "confirm"
            ? "actions.handoffNotConfirmedCheckTheOriginalSession"
            : "actions.previewExpiredReviewAgain",
        );
      case 413:
        return msg(t, "actions.transferOversize");
      case 422:
        return msg(t, "actions.transferUnsupported");
      case 403:
        return msg(t, "actions.transferDenied");
      case 404:
        return msg(t, "actions.transferMissing");
      case 409:
        return hint || msg(t, "actions.transferConflict");
      case 401:
        return hint || msg(t, "locale.checkYourSignIn");
      case 400:
        return msg(t, "locale.checkTheInput");
      default:
        return hint || unknown;
    }
  };
  return title + " · " + detail();
}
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
          effort: to.native.composer?.handoffEffort ?? to.profile.effort,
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
        fail(msg(t, "actions.previewExpiredReviewAgain"));
        c.refresh();
      },
      Math.max(0, view.expires - Date.now()),
    );
    return () => clearTimeout(timer);
  }, [view, sent, busy]);
  const paths = draft.references ? draft.references.split("\n") : [];
  const { listed } = useAgents();
  const { watch } = useLook();
  const missing = [
    c.state.native?.provider,
    "native" in to ? to.native.provider : undefined,
  ].find((p) => p && !listed.includes(p));
  const invalid = missing
    ? msg(t, "agents.required", { agent: agentNames[missing] })
    : draft.mode === "Full" &&
        (!draft.selection.length || draft.selection.length > 20)
      ? msg(t, "actions.selectionLimit")
      : draft.mode === "Summary" && !validReferences(paths)
        ? msg(t, "actions.invalidPaths")
        : (draft.first && !draft.first.trim()) ||
            (draft.summary && !draft.summary.trim())
          ? msg(t, "actions.removeBlankText")
          : "";
  const risks = new Map([
    ["contextLoss", msg(t, "actions.someContextMayBeLost")],
    ["additionalUsage", msg(t, "actions.additionalUsageMayBeBilled")],
    ["workspaceVisible", msg(t, "actions.workspaceVisibleToDestination")],
    ["destinationChange", msg(t, "actions.executionTargetChanges")],
    ["permissionsChange", msg(t, "actions.approvalsAndGrantsDoNotTransfer")],
    ["toolsChange", msg(t, "actions.toolAvailabilityMayChange")],
    ["reviewPrivateData", msg(t, "actions.checkForPrivateData")],
    ["/status available", msg(t, "actions.statusAvailable")],
    ["/status unavailable", msg(t, "actions.statusUnavailable")],
    [
      "Check each workspace tool request and answer questions separately",
      msg(t, "actions.reviewToolsAndAnswerQuestionsSeparately"),
    ],
    [
      "Workspace tools require approval when available",
      msg(t, "actions.workspaceToolsRequireApproval"),
    ],
  ]);
  async function action(cancel = false, revise = false) {
    if (!cancel && invalid) return;
    const checks = [
      c.state.native?.provider,
      "native" in to ? to.native.provider : undefined,
    ].flatMap((p) => (p ? [watch(p)] : []));
    const valid = () => checks.every((check) => check());
    if (busy) return;
    if (cancel && (!view || sent)) {
      close();
      return;
    }
    wait(true);
    fail("");
    let stage: keyof typeof stages = view
      ? cancel
        ? "cancel"
        : "verify"
      : "target";
    try {
      if (view) {
        const room = await snapshot(user, c.state.sid);
        if (!room.handoff && room.bindingId === c.state.bindingId) {
          show(undefined);
          c.refresh();
          fail(msg(t, "actions.previewExpiredOrCancelledReviewAgain"));
          return;
        }
        if (room.bindingId !== c.state.bindingId)
          throw new Failure(409, "BINDING_CHANGED");
        if (room.revision !== view.revision) throw new Failure(409);
        if (cancel) {
          await transfer.cancel({ ...context, room }, view);
          c.refresh();
          if (revise) show(undefined);
          else close();
          return;
        }
        if (!valid()) return;
        await transfer.verify({ ...context, room }, view);
        if (!valid()) return;
        stage = "confirm";
        submit(true);
        const result = await transfer.confirm(
          { ...context, room },
          view,
          crypto.randomUUID(),
        );
        if (result === "expired") {
          submit(false);
          show(undefined);
          fail(msg(t, "actions.previewExpiredReviewAgain"));
          c.refresh();
          return;
        }
        if (result === "completed") {
          close();
          await d.jump(room.sid);
          return;
        }
        fail(msg(t, "actions.handoffNotConfirmedCheckTheOriginalSession"));
        c.refresh();
      } else {
        const choices = await destinations(
          user,
          c.state,
          ctl.signal,
          selected.id,
        );
        const target = choices.find(
          (v) =>
            v.id === selected.id &&
            v.model === selected.model &&
            ("native" in to || to.revision === v.revision),
        );
        if (!target) {
          fail(msg(t, "actions.thisTargetDoesNotSupportAVerified"));
          return;
        }
        if (!valid()) return;
        stage = "reserve";
        const p = await transfer.reserve(
          context,
          selected.effort ? { ...target, effort: selected.effort } : target,
          draft,
        );
        show(p);
        c.refresh();
      }
    } catch (error) {
      if (!ctl.signal.aborted) {
        const status = error instanceof Failure ? error.status : 0;
        const message = transferError(t, stage, error);
        // A failed delivery may already have reached the destination. Keep
        // the receipt check and never issue a replacement command here.
        if (stage !== "confirm" && status === 410) show(undefined);
        if (
          stage === "confirm" ||
          stage === "cancel" ||
          ![400, 413, 422, 429].includes(status)
        )
          c.refresh();
        if (cancel && !revise) {
          toast(message);
          close();
        } else fail(message);
      }
    } finally {
      wait(false);
    }
  }
  return (
    <Popup
      title={msg(t, "actions.switchAgent")}
      busy={busy}
      close={() => action(true)}
      width={560}
    >
      <p>
        {c.state.native?.model ?? c.state.profile} →{" "}
        {"native" in to
          ? agentNames[to.native.provider]
          : (to.name ?? selected.id)}{" "}
        · {selected.model} · {selected.host}
      </p>
      {selected.effort && (
        <p className="info">
          {msg(t, "actions.destinationEffort")} ·{" "}
          {selected.effort === "default"
            ? msg(t, "actions.default")
            : selected.effort}
          {"native" in to &&
            to.native.composer?.handoffEffort &&
            msg(t, "actions.fixedHandoffEffort")}
        </p>
      )}
      {!view ? (
        <>
          <Section>{msg(t, "actions.conversationContext")}</Section>
          <div className="segments">
            {(["Summary", "Empty", "Full"] as const).map((mode, i) => (
              <button
                key={mode}
                aria-pressed={draft.mode === mode}
                onClick={() => edit({ ...transfer.blank, mode })}
              >
                {
                  [
                    msg(t, "actions.summary"),
                    msg(t, "actions.empty"),
                    msg(t, "actions.selectedMessages"),
                  ][i]
                }
              </button>
            ))}
          </div>
          {draft.mode === "Summary" && (
            <>
              <textarea
                className="field"
                placeholder={msg(t, "actions.optionalHandoffSummary")}
                value={draft.summary}
                onChange={(e) => edit({ ...draft, summary: e.target.value })}
              />
              <textarea
                className="field"
                placeholder={msg(t, "actions.workspacePathsOnePerLine")}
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
            placeholder={msg(t, "actions.optionalFirstMessage")}
            value={draft.first}
            onChange={(e) => edit({ ...draft, first: e.target.value })}
          />
        </>
      ) : (
        <>
          <p>
            {view.identity} · {view.size} / {view.capacity} B
          </p>
          <p>{msg(t, "actions.readGrantsAndApprovalsDoNotCarry")}</p>
          <p>
            {view.sourceModel} → {view.target.model}
          </p>
          <p>
            {msg(t, "actions.queuedItemsOnHold")} · {view.held.length}{" "}
            {view.held.join(", ")}
          </p>
          {view.previous !== null && (
            <p>
              {msg(t, "actions.previousCoverageThroughEvent")} #{view.previous}
            </p>
          )}
          {view.missing.length > 0 && (
            <p>
              {msg(t, "actions.missingTurns")} · {view.missing.join(", ")}
            </p>
          )}
          <p>{msg(t, "actions.theDestinationCanSeeTheWorkspaceSome")}</p>
          <pre className="terminal">
            {JSON.stringify(view.transfer, null, 2)}
          </pre>
          <div className="banner">
            {msg(t, "actions.previewExpires")} · {localTime(view.expires, t)}
            <ul>
              {[...view.changes, ...view.risks].map((r, i) => (
                <li key={i}>{risks.get(r) ?? printable(r)}</li>
              ))}
            </ul>
          </div>
          <p>
            {view.sourceTools.join(", ")} → {view.targetTools.join(", ")}
          </p>
        </>
      )}
      {invalid && <p role="alert">{invalid}</p>}
      {error && <p role="alert">{error}</p>}
      <div className="actions">
        {view && !sent && (
          <button
            disabled={busy}
            className="border"
            onClick={() => action(true, true)}
          >
            {msg(t, "actions.editPreview")}
          </button>
        )}
        <button disabled={busy} onClick={() => action(true)}>
          {msg(t, "actions.cancel")}
        </button>
        <button
          className="primary"
          disabled={busy || sent || !!invalid || !!c.state.active}
          onClick={() => action()}
        >
          {view ? msg(t, "actions.confirmHandoff") : msg(t, "actions.preview")}
        </button>
      </div>
    </Popup>
  );
}
export function Thinking({
  data,
  answering,
  elapsed,
}: {
  data: import("./display").Thought;
  answering: boolean;
  elapsed?: number | undefined;
}) {
  const {
      value: { thinking: mode },
    } = useLook(),
    t = useText();
  const settled = data.status === "ended" || data.status === "idle";
  const [open, toggle] = useState(mode === "fixed"),
    [paused, pause] = useState(false),
    [menu, set] = useState<HTMLElement>();
  const log = useRef<HTMLDivElement>(null);
  // Once the answer starts, allow an explicit peek without previewing live
  // text. A late native end updates the duration without closing that peek.
  const quiet = settled || answering;
  const fold = mode === "status" ? quiet : settled;
  useLayoutEffect(() => {
    toggle(!fold && mode === "fixed");
    pause(false);
  }, [mode, fold]);
  const text = mode === "status" && !quiet ? "" : data.text;
  useLayoutEffect(() => {
    if (!paused && log.current)
      log.current.scrollTop = log.current.scrollHeight;
  }, [text, paused, open]);
  if (quiet && !text) return null;
  const heading = (
    <>
      <i className="signal" />
      <span className="flowState" role="status">
        {settled
          ? msg(t, "actions.thought")
          : answering
            ? msg(t, "actions.thinkingContent")
            : data.status === "receiving"
              ? msg(t, "actions.receiving")
              : msg(t, "actions.thinking")}
        {settled &&
          elapsed !== undefined &&
          " · " + elapsed + msg(t, "actions.s")}
      </span>
    </>
  );
  return (
    <div className={quiet ? "stream settled" : "stream"}>
      <div className="row flowHead">
        {text ? (
          <button
            className="peek"
            aria-expanded={open}
            onClick={() => toggle(!open)}
          >
            {heading}
            {open ? down : more}
            {!open && !quiet && (
              <span className="latestFragment">
                {printable(text.trim().split("\n").at(-1) ?? "")}
              </span>
            )}
          </button>
        ) : (
          <div className="row flowStatus">
            {heading}
            {mode !== "status" && (
              <span className="flowNote">
                {msg(t, "actions.statusOnlyFromAgent")}
              </span>
            )}
          </div>
        )}
        {spacer}
        {open && paused && (
          <button className="follow small" onClick={() => pause(false)}>
            {msg(t, "actions.backToLatest")}
          </button>
        )}
        {text && (
          <button className="inlineMode" onClick={(e) => set(e.currentTarget)}>
            {mode === "fixed"
              ? msg(t, "actions.full")
              : mode === "status"
                ? msg(t, "models.statusOnly")
                : msg(t, "actions.compact")}
            {down}
          </button>
        )}
      </div>
      {(mode !== "status" || open) && data.limited && (
        <div className="flowNote">
          {msg(t, "actions.onlyPartOfTheThinkingIsVisible")}
        </div>
      )}
      {open && text && (
        <div
          className="flowBody"
          ref={log}
          role="region"
          aria-label={msg(t, "actions.thinkingContent")}
          tabIndex={0}
          onKeyDown={(e) => {
            if (e.key === "Home" || e.key === "End") {
              e.preventDefault();
              e.stopPropagation();
              pause(e.key === "Home");
              e.currentTarget.scrollTop =
                e.key === "Home" ? 0 : e.currentTarget.scrollHeight;
            }
          }}
          onScroll={(e) => {
            const el = e.currentTarget;
            pause(el.scrollHeight - el.scrollTop - el.clientHeight > 3);
          }}
        >
          {printable(text)}
        </div>
      )}
      {menu && (
        <Popup
          title={msg(t, "actions.thinkingDisplay")}
          kind="menu"
          width={318}
          anchor={menu}
          close={() => set(undefined)}
        >
          <ThinkingMenu close={() => set(undefined)} />
        </Popup>
      )}
    </div>
  );
}
export function Inbox() {
  const { user, t, close, jump, entries, markSeen, configure, inbox } =
    useStudio();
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
      if (!cursor) inbox.badge(result.items.filter((item) => !item.read));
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
      if (!through && row.kind === "auth") {
        close();
        configure("account");
        return;
      }
      if (room) await jump(room.sid);
      else {
        if (row.target && !through)
          toast(msg(t, "actions.requestAlreadyHandled"));
        await load();
      }
    } catch {
      fail(true);
    }
  }
  const titles = {
    input: msg(t, "actions.needsInput"),
    approval: msg(t, "actions.approvalRequired"),
    success: msg(t, "actions.completed"),
    failure: msg(t, "actions.failed"),
    auth: msg(t, "actions.signIn"),
    service: msg(t, "actions.service"),
  };
  // Unread prompts are historical events. Only current session activity can
  // identify a waiting session. Opening the alert verifies the precise prompt.
  const unread = page?.items.filter((item) => !item.read) ?? [];
  const {
    sessions: pending,
    alerts,
    counts,
  } = pendingItems(older ? [] : entries, unread);
  const visible = all ? (page?.items ?? []) : alerts;
  const eventTitles = {
    ...titles,
    input: msg(t, "actions.inputRequested"),
    approval: msg(t, "actions.approvalRequested"),
  };
  const total = pending.length + alerts.length;
  return (
    <Popup title={msg(t, "actions.inbox")} close={close} width={520}>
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
            {msg(t, "actions.pending")} {total}
          </button>
          <button
            className={all ? "chosenMode" : ""}
            aria-pressed={all}
            onClick={() => {
              showAll(true);
              void load();
            }}
          >
            {msg(t, "actions.allActivity")}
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
          {msg(t, "actions.markAllAsRead")}
        </button>
      </div>
      {!error && !older && page?.items[0] && (
        <p className="info small">
          {msg(t, "actions.includesEarlierPagesThrough")}{" "}
          {new Date(page.items[0].at).toLocaleString(region(t))}
          {msg(t, "actions.laterArrivalsRemainUnread")}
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
                      ? msg(t, "actions.unknownOutcome")
                      : msg(t, "actions.unread")}
              </small>
            </span>
            {more}
          </button>
        ))}
      {error ? (
        <button onClick={() => load()}>
          {msg(t, "actions.checkAccessAndRetry")}
        </button>
      ) : !page ? (
        <i className="spin" />
      ) : visible.length ? (
        visible.map((row) => {
          const entry = entries.find((e) => e.session.id === row.target?.sid);
          const status = !all && !older && entry?.session.activity;
          const count =
            row.target && !all ? (counts.get(row.target.sid) ?? 1) : 1;
          return (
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
                {entry?.title ?? eventTitles[row.kind]}
                <small>
                  {entry?.projectName && entry.projectName + " · "}
                  {status === "waiting_input"
                    ? titles.input
                    : status === "waiting_approval"
                      ? titles.approval
                      : eventTitles[row.kind]}{" "}
                  ·{" "}
                  {count > 1
                    ? msg(t, "actions.unreadCount", { count })
                    : row.read
                      ? msg(t, "actions.read")
                      : msg(t, "actions.unread")}{" "}
                  ·{" "}
                  <time dateTime={new Date(row.at).toISOString()}>
                    {new Intl.DateTimeFormat(region(t), {
                      dateStyle: "short",
                      timeStyle: "medium",
                    }).format(row.at)}
                  </time>
                </small>
              </span>
              {more}
            </button>
          );
        })
      ) : all || older || !pending.length ? (
        <div className="banner">
          {all
            ? msg(t, "actions.noNotifications")
            : msg(t, "actions.noPendingNotifications")}
        </div>
      ) : null}
      <button className="small mute" onClick={() => load()}>
        {msg(t, "actions.refreshNotifications")}
      </button>
      {page?.next && (
        <button onClick={() => load(page.next)}>
          {msg(t, "actions.more")}
        </button>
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
  const profile = (code: string) =>
    Object.hasOwn(agentNames, code)
      ? agentNames[code as keyof typeof agentNames]
      : msg(t, "actions.profileCode", { code });
  const mode =
    hold.mode === "Full"
      ? msg(t, "actions.selectedMessages")
      : hold.mode === "Summary"
        ? msg(t, "actions.summary")
        : hold.mode === "Empty"
          ? msg(t, "actions.empty")
          : msg(t, "actions.modeCode", { code: hold.mode });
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
        toast(msg(t, "actions.trackingClosedNothingResent"));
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
  const label = msg(t, "actions.reviewUncertainTransfer");
  return (
    <div role="status" className="banner small">
      {uncertain
        ? msg(t, "actions.theDestinationMayHaveReceivedThisTransfer")
        : hold.state === "confirmed"
          ? msg(t, "actions.checkingDelivery")
          : msg(t, "actions.aTransferPreviewIsActiveWaitFor")}{" "}
      {profile(room.profile)} → {profile(hold.target)} · {mode}
      {failed && (
        <p role="alert">
          {msg(t, "actions.closureNotConfirmedCheckTheDestinationAnd")}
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
        {msg(t, "actions.recheck")}
      </button>
      {open && (
        <Popup title={label} close={() => review(false)} busy={busy}>
          <p>
            {profile(room.profile)} → {profile(hold.target)} · {mode}
          </p>
          <p>
            {msg(t, "actions.attempt")} · <code>{hold.attempt}</code>
          </p>
          <p>{msg(t, "actions.checkTheDestinationFirstClosingKeepsThe")}</p>
          <div className="actions">
            <button disabled={busy} onClick={() => review(false)}>
              {msg(t, "actions.goBack")}
            </button>
            <button className="primary" disabled={!allowed} onClick={resolve}>
              {msg(t, "actions.closeWithoutRetry")}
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
        {msg(t, "actions.switchProvider")}
      </button>
      {open && (
        <Popup
          close={() => show(false)}
          title={msg(t, "actions.connectionProfiles")}
        >
          {failed ? (
            <p role="alert">
              {msg(t, "actions.couldNotVerifyProfilesReopenToRetry")}
            </p>
          ) : !targets ? (
            <i className="spin" />
          ) : !targets.length ? (
            <p>{msg(t, "actions.noOtherProfilesAvailable")}</p>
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
