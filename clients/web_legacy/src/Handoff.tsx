import { TransferReview } from "./TransferReview";
import {
  useImperativeHandle,
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, type Identity } from "./api";
import { destinations, type Snapshot } from "./sessions";
import {
  blank,
  cancel,
  closeUnknown,
  confirm,
  reserve,
  verify,
  type Draft,
  type Preview,
  type Target,
} from "./transfer";

export type Result = {
  target?: string;
  key: string;
  state: "completed" | "unknown" | "failed" | "closed";
};
export type TransferPicker = RefObject<((target: Target) => boolean) | null>;
type Props = {
  picker: TransferPicker;
  t: Copy;
  user: Identity;
  room: Snapshot;
  ready: boolean;
  busy: boolean;
  wait: (flag: boolean) => void;
  show: (flag: boolean) => void;
  open: boolean;
  denied: (e: unknown) => void;
  report: (result: Result) => void;
};

export function Handoff({
  picker,
  t,
  user,
  room,
  open,
  show,
  ready,
  busy,
  wait,
  denied,
  report,
}: Props) {
  const [targets, list] = useState<Target[]>([]);
  const [target, select] = useState("");
  const [draft, change] = useState<Draft>(blank);
  const [preview, review] = useState<Preview>();
  const [error, fail] = useState<
    "expired" | "invalid" | "conflict" | "unknown" | "capacity" | "unsupported"
  >();
  const toggle = useRef<HTMLButtonElement>(null),
    panel = useRef<HTMLDivElement>(null);
  const pending = useRef<AbortController | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const restore = useRef(false);
  useLayoutEffect(() => {
    if (open && room.native && !dialog.current?.open)
      dialog.current?.showModal();
  }, [open, room.native]);
  useEffect(() => () => pending.current?.abort(), []);
  useLayoutEffect(() => {
    if (busy || !ready) return;
    if (open)
      panel.current
        ?.querySelector<HTMLElement>('[role="alert"],.transfer-review,select')
        ?.focus();
    else if (restore.current) {
      restore.current = false;
      toggle.current?.focus();
    }
  }, [busy, ready, open, preview, error]);
  useEffect(() => {
    if (!preview || busy) return;
    function expire() {
      review(undefined);
      fail("expired");
    }
    if (room.revision > preview.revision) {
      expire();
      return;
    }
    const timer = window.setTimeout(
      expire,
      Math.max(0, preview.expires - Date.now()),
    );
    return () => clearTimeout(timer);
  }, [preview, room.revision, busy]);

  // Use the exact target shown in the chooser. Reserve a Summary preview
  // only. The existing revision-checked confirmation is the sole send path.
  useImperativeHandle(picker, () => (destination: Target) => {
    if (
      !ready ||
      busy ||
      open ||
      room.handoff ||
      !room.native ||
      pending.current ||
      !navigator.onLine
    )
      return false;
    void act("preview", destination);
    return true;
  });
  function close() {
    review(undefined);
    change(blank);
    fail(undefined);
    select("");
    list([]);
    restore.current = true;
    show(false);
  }
  async function act(
    action: "load" | "preview" | "cancel" | "edit" | "send" | "resolve",
    destination?: Target,
  ) {
    if (!ready || pending.current || busy || !navigator.onLine) return;
    const chosen = destination ?? targets.find((p) => p.id === target);
    if (destination) {
      list([destination]);
      select(destination.id);
      change(blank);
      show(true);
    }
    const controller = new AbortController();
    pending.current = controller;
    const ctx = { user, room, signal: controller.signal };
    wait(true);
    fail(undefined);
    let key: string | undefined;
    try {
      if (action === "resolve") {
        key = crypto.randomUUID();
        await closeUnknown(ctx, key);
        if (ctx.signal.aborted) return;
        report({ key, state: "closed" });
        close();
      } else if (action === "load") {
        const options = await destinations(user, room, ctx.signal);
        if (ctx.signal.aborted) return;
        list(options);
        if (room.native && options.length === 1) select(options[0]!.id);
        show(true);
      } else if (action === "preview" && chosen) {
        const held = await reserve(ctx, chosen, destination ? blank : draft);
        if (!ctx.signal.aborted) review(held);
      } else if (preview && (action === "cancel" || action === "edit")) {
        await cancel(ctx, preview);
        if (ctx.signal.aborted) return;
        if (action === "edit") {
          const summary = preview.transfer.summary;
          if (typeof summary === "string") change({ ...draft, summary });
          review(undefined);
        } else close();
      } else if (preview && action === "send") {
        await verify(ctx, preview);
        ctx.signal.throwIfAborted();
        key = crypto.randomUUID();
        const state = await confirm(ctx, preview, key);
        if (ctx.signal.aborted) return;
        report({ key, state, ...(chosen && { target: chosen.id }) });
        close();
      }
    } catch (e) {
      if (ctx.signal.aborted) return;
      if (
        e instanceof IdentityChanged ||
        (e instanceof Failure && [401, 403, 404].includes(e.status))
      ) {
        denied(e);
        return;
      }
      if (
        key &&
        !(e instanceof Failure && [400, 409, 410, 413, 422].includes(e.status))
      ) {
        report({
          key,
          state: "unknown",
          ...(action === "send" && chosen && { target: chosen.id }),
        });
        close();
      } else {
        show(true);
        review(undefined);
        fail(
          e instanceof Failure && e.status === 410
            ? "expired"
            : e instanceof Failure && e.status === 409
              ? "conflict"
              : e instanceof Failure && e.status === 413
                ? "capacity"
                : e instanceof Failure && e.status === 422
                  ? "unsupported"
                  : e instanceof Failure && e.status === 400
                    ? "invalid"
                    : "unknown",
        );
      }
    } finally {
      pending.current = null;
      if (!ctx.signal.aborted) wait(false);
    }
  }
  const chosen = targets.find((p) => p.id === target);
  const available = ready && !busy;
  const content = (
    <section className="handoff">
      {!open && room.handoff?.state === "unknown" && room.native ? (
        <button
          disabled={!available}
          onClick={() => {
            fail(undefined);
            show(true);
          }}
        >
          {t("Review uncertain transfer", "核对结果未知的交接")}
        </button>
      ) : (
        !open && (
          <button
            className="switch-provider"
            ref={toggle}
            disabled={!available || !!room.handoff}
            onClick={() => act("load")}
          >
            {t("Switch provider", "切换提供方")}
          </button>
        )
      )}
      {!open &&
        room.handoff &&
        !(room.native && room.handoff.state === "unknown") && (
          <p role="status">
            {room.handoff.state === "unknown"
              ? t(
                  "Delivery unknown. Check the attempt before any new work.",
                  "交付结果未知，继续前请核对尝试。",
                )
              : t(
                  "Another preview is active. Wait for cancellation or expiry.",
                  "已有交接预览，请等待取消或到期。",
                )}{" "}
            {room.handoff.target} {room.handoff.attempt}
          </p>
        )}
      {open && (
        <div className="transfer-panel" ref={panel} aria-busy={busy}>
          <header>
            <h4>{t("Switch provider", "切换提供方")}</h4>
            {room.native && (
              <small>
                {t("Keep this platform session", "保留同一平台会话")} #
                {room.sid.slice(0, 6)} ·{" "}
                <bdi>
                  {room.native.host} / {room.native.root}
                </bdi>
              </small>
            )}
          </header>
          {error && (
            <p role="alert" tabIndex={-1}>
              {error === "expired"
                ? t(
                    "Preview expired. Review again.",
                    "预览已过期，请重新预览。",
                  )
                : error === "capacity"
                  ? t(
                      "Exceeds capacity. Shorten the text or select fewer items, then preview again.",
                      "超出容量，请缩短文本或减少选择后重新预览。",
                    )
                  : error === "unsupported"
                    ? t(
                        "Unsupported content or attachment. Check for private data and remove unsupported items before previewing again.",
                        "内容或附件不受支持。请检查隐私数据，移除不支持的项目后重新预览。",
                      )
                    : error === "invalid"
                      ? t(
                          "Check selection, content and capacity. No automatic changes.",
                          "请检查选择、内容与容量，系统不会自动修改。",
                        )
                      : error === "conflict"
                        ? t(
                            "Session changed. Refresh and review again.",
                            "会话已变化，请刷新并重新预览。",
                          )
                        : t(
                            "Could not verify this operation. Check the session before trying again.",
                            "无法核对操作，请先确认会话状态。",
                          )}
            </p>
          )}
          {room.native && room.handoff?.state === "unknown" ? (
            <>
              <p>
                {t(
                  "Check the destination before closing. It may already have received the transfer. Closing keeps the original provider, blocks the old queue and sends nothing. The outcome stays unknown.",
                  "请先核对接收端，它可能已收到交接内容。关闭尝试后保留原提供方，阻止旧队列，不重发。原结果仍为未知。",
                )}
              </p>
              <p>
                {room.profile} → {room.handoff.target} · {room.handoff.mode} ·{" "}
                <code>{room.handoff.attempt}</code>
              </p>
              <button disabled={busy} onClick={close}>
                {t("Go back", "返回")}
              </button>
              <button
                disabled={!available || !room.handoff.attempt}
                onClick={() => act("resolve")}
              >
                {t("Close without retry", "关闭尝试且不重发")}
              </button>
            </>
          ) : preview ? (
            <>
              <TransferReview t={t} room={room} p={preview} />
              <div className="session-actions">
                <button disabled={!available} onClick={() => act("cancel")}>
                  {t("Cancel preview", "取消预览")}
                </button>
                <button disabled={!available} onClick={() => act("edit")}>
                  {t("Edit preview", "编辑预览")}
                </button>
                <button
                  className="primary"
                  disabled={
                    !available ||
                    room.revision !== preview.revision ||
                    room.handoff?.state !== "previewed"
                  }
                  onClick={() => act("send")}
                >
                  {t("Confirm switch", "确认切换")}
                </button>
              </div>
            </>
          ) : (
            <>
              {targets.length === 0 ? (
                <p tabIndex={-1} role="alert">
                  {t(
                    "No other eligible profile. Check the project profiles and host login.",
                    "没有其他可用配置，请检查项目配置和主机登录。",
                  )}
                </p>
              ) : (
                <fieldset tabIndex={-1} disabled={!available || !!room.handoff}>
                  <p>
                    {t(
                      room.native
                        ? "Only the preview will be sent. Recover unsent text from Unsent message. Select files again."
                        : "Switching clears local file selections and one-turn settings. Your message draft stays here.",
                      room.native
                        ? "仅发送预览中的内容。未发送的文字可从“未发送的消息”恢复，文件需重新选择。"
                        : "切换将清空文件选择和单轮设置，普通消息草稿会保留。",
                    )}
                  </p>
                  <div className="route">
                    <label>
                      {t("Target profile", "目标配置")}
                      <select
                        value={target}
                        onChange={(e) => select(e.target.value)}
                      >
                        <option value="">
                          {t("Choose a profile", "请选择配置")}
                        </option>
                        {targets.map((p) => (
                          <option key={p.id} value={p.id}>
                            {p.id}@{p.revision} · {p.model}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label>
                      {t("Transfer mode", "交接模式")}
                      <select
                        value={draft.mode}
                        onChange={(e) => {
                          const mode = e.target.value;
                          if (
                            mode === "Empty" ||
                            mode === "Summary" ||
                            mode === "Full"
                          )
                            change({ ...draft, mode });
                        }}
                      >
                        <option value="Summary">{t("Summary", "摘要")}</option>
                        <option value="Empty">{t("Empty", "空白")}</option>
                        <option value="Full">
                          {t("Full selection", "完整选择")}
                        </option>
                      </select>
                    </label>
                  </div>
                  {draft.mode === "Summary" && (
                    <>
                      <label>
                        {t("Summary text", "摘要内容")}
                        <textarea
                          rows={4}
                          placeholder={t(
                            "Leave blank for a local summary",
                            "留空由本地生成摘要",
                          )}
                          value={draft.summary}
                          onChange={(e) =>
                            change({ ...draft, summary: e.target.value })
                          }
                        />
                      </label>
                      <label>
                        {t("Project references", "项目引用")}
                        <textarea
                          rows={2}
                          placeholder={t(
                            "One relative path per line",
                            "每行一个相对路径",
                          )}
                          value={draft.references}
                          onChange={(e) =>
                            change({ ...draft, references: e.target.value })
                          }
                        />
                      </label>
                    </>
                  )}
                  {draft.mode === "Full" && (
                    <>
                      <p>
                        {t(
                          "Select complete messages in delivery order.",
                          "按交付顺序选择完整消息。",
                        )}
                      </p>
                      {room.messages
                        .filter((m) => !m.open)
                        .map((m) => {
                          const index = draft.selection.indexOf(m.itemId);
                          return (
                            <label key={m.itemId} className="transfer-choice">
                              <input
                                type="checkbox"
                                checked={index !== -1}
                                onChange={(e) =>
                                  change({
                                    ...draft,
                                    selection: e.target.checked
                                      ? [...draft.selection, m.itemId]
                                      : draft.selection.filter(
                                          (i) => i !== m.itemId,
                                        ),
                                  })
                                }
                              />
                              <span>
                                {index !== -1 && "#" + (index + 1) + " · "}
                                {m.role} · {m.text}
                              </span>
                            </label>
                          );
                        })}
                    </>
                  )}
                  {draft.mode === "Empty" && (
                    <p>
                      {t(
                        "No history or summary. Working files are still visible.",
                        "不传历史或摘要，工作文件仍可见。",
                      )}
                    </p>
                  )}
                  <label>
                    {t("First message", "首条消息")}
                    <textarea
                      rows={2}
                      placeholder={t("Optional new input", "可选的新输入")}
                      value={draft.first}
                      onChange={(e) =>
                        change({ ...draft, first: e.target.value })
                      }
                    />
                  </label>
                </fieldset>
              )}
              {room.handoff && (
                <p>
                  {t(
                    "Wait for the current preview to expire.",
                    "请等待当前预览到期。",
                  )}
                </p>
              )}
              <div className="session-actions">
                <button disabled={busy} onClick={close}>
                  {t("Close", "关闭")}
                </button>
                <button
                  className="primary"
                  disabled={
                    !available ||
                    !chosen ||
                    !!room.handoff ||
                    (draft.mode === "Full" && !draft.selection.length)
                  }
                  onClick={() => act("preview")}
                >
                  {t("Preview transfer", "预览交接")}
                </button>
              </div>
            </>
          )}
        </div>
      )}
    </section>
  );
  return open && room.native ? (
    <dialog
      className="native-transfer"
      ref={dialog}
      aria-label={t("Switch provider", "切换提供方")}
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) {
          if (preview) void act("cancel");
          else close();
        }
      }}
    >
      {content}
    </dialog>
  ) : (
    content
  );
}
