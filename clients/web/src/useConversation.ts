import type { TurnInputs } from "./turnInputs";
import { msg } from "./i18n";
import type { Permission } from "./presentation";
import { agentNames } from "./native";
import { useLook, toast, useText } from "./UI";
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { hasTokenCount, runMetrics, type Display } from "./display";
import { Failure, IdentityChanged, type Identity } from "./api";
import { advance, hasEvidence, initial } from "./replay";
import { draftScope, snapshot, type Snapshot } from "./sessions";
import { anotherInput, recover, type Drafts } from "./drafts";
import { selection } from "./useReading";
import {
  fitsCommand,
  validateCommand,
  plainMessage,
  available,
  expected,
  readReceipt,
  sendCommand,
  type Action,
  type Expected,
} from "./commands";
import { reconcileWrite } from "./continuity";
function lost(error: unknown) {
  return (
    error instanceof IdentityChanged ||
    (error instanceof Failure && [401, 403, 404].includes(error.status))
  );
}

export function useConversation(
  user: Identity,
  room: Snapshot,
  drafts: Drafts,
  replace: (next: Snapshot) => void,
  denied: (err: unknown) => void,
  initialPermission?: Permission,
  prepared?: Awaited<ReturnType<typeof advance>>,
) {
  const [working, pause] = useState(false);
  const [state, set] = useState(() => prepared?.next ?? initial(room));
  const latest = useRef(state);
  const thinking = useRef<{
    turnId: string;
    start: number;
    block: number;
  } | null>(null);
  const older = useRef(Infinity);
  const configurable = /^mock(-[a-z0-9]{1,24})?$/.test(state.profile);
  const [saved] = useState(() => drafts.open(room));
  useLayoutEffect(() => saved.activate(), [saved]);
  const [permission, changePermission] = useState<Permission>(
    initialPermission ?? saved.data.permission ?? "ask",
  );
  useLayoutEffect(
    () =>
      saved.save({ permission: permission === "ask" ? undefined : permission }),
    [saved, permission],
  );
  const { draft, unsent, submitted } = useSyncExternalStore(
    saved.subscribe,
    () => saved.data.composition,
  );
  function compose(
    patch: Partial<typeof saved.data.composition>,
    typing = false,
  ) {
    const composition = { ...saved.data.composition, ...patch };
    if (patch.draft === undefined) saved.save({ composition });
    else {
      const input = composer.current;
      saved.save(
        {
          composition,
          selection:
            input && input.value === patch.draft ? selection(input) : null,
        },
        typing,
      );
    }
  }
  function edit(draft: string, typing = false) {
    if (notice?.resourceRefused && draft !== saved.data.composition.draft)
      notify(null);
    const sent = saved.data.composition.submitted;
    compose(
      {
        draft,
        ...(sent?.consumeSlash && {
          submitted: { ...sent, consumeSlash: false },
        }),
      },
      typing && !sent,
    );
  }
  const [connection, online] = useState<
    false | { display: Display | undefined }
  >(() => (prepared ? { display: prepared.display } : false));
  const receiving = !!connection;
  const connected = !!connection && state.high === state.through;
  const [retry, wake] = useState(0);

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
  const composer = useRef<HTMLTextAreaElement>(null);
  const sending = useRef(false);
  const [ack, accepted] = useState(0);
  const mounted = useRef(false);
  const failure = useRef(denied);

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
    let serial = prepared?.display?.serial ?? 0;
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
        // A display row can unmount while the event cursor catches up. Measure
        // across those gaps within the same authorized conversation.
        const signal = view?.thinking;
        if (signal && (!next.active || next.active.turnId === signal.turnId)) {
          const start = thinking.current;
          const block = (view?.phases?.length ?? 1) - 1;
          const active =
            signal.status === "active" || signal.status === "receiving";
          if (
            start?.turnId === signal.turnId &&
            (!active || block !== start.block)
          ) {
            const prior = saved.data.elapsed;
            const durations =
              prior?.turnId === signal.turnId
                ? [...(prior.durations ?? [prior.seconds])]
                : [];
            const seconds = Math.round(
              (performance.now() - start.start) / 1000,
            );
            while (durations.length <= start.block) durations.push(null);
            durations[start.block] = seconds;
            saved.save({
              elapsed: { turnId: signal.turnId, seconds, durations },
            });
          }
          if (!active) thinking.current = null;
          else if (start?.turnId !== signal.turnId || start.block !== block)
            thinking.current = {
              turnId: signal.turnId,
              block,
              start: performance.now(),
            };
        }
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
        if (next.native && next.high === next.through) {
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

        set(next);
        online((old) =>
          old &&
          old.display?.serial === view?.serial &&
          JSON.stringify(old.display) === JSON.stringify(view)
            ? old
            : { display: view },
        );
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
        (target.type === "turn.steer" || target.type === "turn.follow_up"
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

  const readOnly =
    state.shared || state.archived || state.profile === "rpi-history";
  const canAppend =
    (state.controls.steer || state.controls.followUp) &&
    anotherInput(saved.data.composition, state.active?.turnId);
  const current = connected && !pending && state.revision >= ack;
  const frozen = working || !!state.handoff;
  const synced = current && !frozen;
  const ready = synced && !readOnly;

  const responds =
    (configurable || (state.native && !readOnly)) &&
    !state.archived &&
    !!state.active &&
    !!(state.controls.approval || state.controls.input);

  const reviewReady = ready && hasEvidence(state);
  function refresh() {
    online(false);
    wake((n) => n + 1);
  }
  const t = useText();
  const { joined } = useLook();
  async function submit(
    action: Action,
    repeat?: string,
    effective?: TurnInputs,
  ) {
    const provider = state.native?.provider;
    if (
      provider &&
      !joined(provider) &&
      ![
        "turn.interrupt",
        "queue.cancel",
        "dispatch.resolve",
        "approval.respond",
        "input.respond",
      ].includes(action.type)
    ) {
      toast(msg(t, "agents.required", { agent: agentNames[provider] }));
      return;
    }
    // Restrictive presentation modes must never fall back to a normal turn,
    // including delayed uploads, retries and alternate composer actions.
    const guard = saved.data.permission ?? "ask";
    if (
      guard !== "ask" &&
      action.type !== "turn.interrupt" &&
      action.type !== "queue.cancel" &&
      action.type !== "dispatch.resolve" &&
      !(
        action.type === "approval.respond" && action.payload.decision === "deny"
      ) &&
      !(
        guard === "plan" &&
        action.type === "turn.start" &&
        action.payload.overrides &&
        "permissionMode" in action.payload.overrides &&
        action.payload.overrides.permissionMode === "plan"
      )
    ) {
      toast(msg(t, "useconversation.switchToAskWhenNeededBeforeContinuing"));
      return;
    }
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
      (action.type === "dispatch.resolve" && !reviewReady) ||
      sending.current ||
      !navigator.onLine ||
      (response ? !responds : readOnly)
    )
      return;
    if (!fitsCommand(state, action)) {
      toast(msg(t, "pane.messageTooLargeShortenItAndTry"));
      return;
    }
    if (delivery && !plainMessage(action.payload.content[0]!.text)) {
      toast(msg(t, "useconversation.usePlainTextUpTo4096Bytes"));
      return;
    }
    try {
      validateCommand(state, action);
    } catch {
      toast(msg(t, "useconversation.checkTheRequestAndCurrentTurnNothing"));
      return;
    }
    sending.current = true;
    const command = crypto.randomUUID();
    let refresh = true;
    const value = repeat ?? draft;
    // Retire the sendable draft before any asynchronous work. Only a
    // definite refusal may put it back, and newer edits always win.
    if (nativeDraft) {
      const compact =
        action.type === "turn.start" &&
        action.payload.content[0]?.type === "native_command" &&
        action.payload.content[0].name === "compact";
      const inputs =
        repeat === undefined
          ? (effective ?? saved.data.composition.inputs)
          : undefined;
      compose({
        ...(!compact &&
          repeat === undefined && {
            draft: "",
            inputs: undefined,
            delivery: undefined,
          }),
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
      // A private decision advances the revision without disconnecting the
      // reader. Keep its usage visible and poll immediately. The receipt
      // revision still blocks commands until the decision is reflected.
      const decision =
        response && state.native && !state.shared && !state.archived;
      refresh = !decision && !action.type.startsWith("queue.");
      if (decision) wake((n) => n + 1);
      if (
        !nativeDraft &&
        repeat === undefined &&
        ["turn.start", "turn.follow_up", "turn.steer", "queue.add"].includes(
          action.type,
        ) &&
        saved.data.composition.draft === value
      )
        edit("");
      return true;
    } catch (error) {
      let result;
      try {
        result = await reconcileWrite(error, state, () =>
          snapshot(user, state.sid),
        );
      } catch (readError) {
        if (mounted.current) failure.current(readError);
        return;
      }
      if (result.kind === "changed") {
        if (mounted.current) replace(result.next);
        return;
      }
      const refused = result.kind === "refused" ? result.error : undefined;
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
        ...(state.native &&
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
          !!refused &&
          (refused.status === 409 || refused.status === 422),
        recovered:
          !!refused &&
          refused.status === 404 &&
          !!nativeDraft &&
          action.type === "turn.start" &&
          action.payload.content[0]?.type === "text",
        resourceRefused:
          !!refused &&
          (refused.code === "PREVIEW_EXPIRED" ||
            refused.code === "INVALID_ARGUMENT") &&
          action.type === "turn.start" &&
          !!action.payload.overrides &&
          "resource" in action.payload.overrides,
        code: error instanceof Failure ? error.code : "",
        conflict:
          error instanceof Failure &&
          error.status === 409 &&
          (!state.native || !!refused),
        refused: !!refused && refused.status !== 409,
      });
    } finally {
      sending.current = false;
      if (mounted.current) {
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

  const display = connection ? connection.display : undefined;
  const history = state.native ? state.activity : state.events;
  const canShowHistory = !!connection && !state.shared && !state.archived;
  const metrics = useMemo(
    () =>
      runMetrics(
        display,
        state.bindingId,
        canShowHistory ? history : [],
        state.active?.turnId,
        canShowHistory ? state.lastUsage : undefined,
      ),
    [
      display,
      state.bindingId,
      state.active?.turnId,
      history,
      canShowHistory,
      state.lastUsage,
    ],
  );
  // Count only visible assistant text while the provider has no token
  // sample. History totals, tool output and thinking are separate.
  const waitingTurn =
    receiving &&
    !state.shared &&
    !state.archived &&
    (state.active?.state === "running" || state.active?.state === "accepted") &&
    !metrics.items.some(
      (item) => !metrics.sums.includes(item) && hasTokenCount(item),
    )
      ? state.active.turnId
      : undefined;
  const progress = useMemo(() => {
    if (!waitingTurn) return;
    let count = 0;
    for (const message of state.messages) {
      if (message.turnId !== waitingTurn || message.role !== "assistant")
        continue;
      // Count Unicode code points without allocating an array of characters.
      for (let i = 0; i < message.text.length; count++) {
        i += message.text.codePointAt(i)! > 0xffff ? 2 : 1;
      }
    }
    return count
      ? msg(t, "pane.outputCharacters", { count })
      : msg(t, "pane.waitingUsage");
  }, [waitingTurn, state.messages, t]);
  return {
    progress,
    metrics,
    permission,
    changePermission,
    draft,
    unsent,
    submitted,
    compose,
    edit,
    saved,
    activity,
    composer,
    notice,
    dismiss: () => notify(null),
    pending,
    connected,
    receiving,
    display,
    refresh,
    checkReceipt,
    ready,
    readOnly,
    mayRespond: synced && !!responds,
    synced,
    state,
    submit,
    pause,
    canAppend,
    older,
  };
}
export type Conversation = ReturnType<typeof useConversation>;
