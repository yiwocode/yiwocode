import { useEffect, useState, type ReactNode, type RefCallback } from "react";
import type { Copy } from "./Access";
import {
  available,
  content,
  fitsCommand,
  plainMessage,
  type Action,
  type Delivery,
} from "./commands";
import { printable } from "./Markdown";
import { Modal } from "./Navigator";
import { agentNames } from "./native";
import type { Snapshot } from "./sessions";

type Panel = {
  turnControl: RefCallback<HTMLButtonElement>;
  t: Copy;
  title: string;
  state: Snapshot;
  close: () => void;
  ready: boolean;
};

export function deliveryLabel(type: Delivery["type"], t: Copy) {
  switch (type) {
    case "queue.add":
      return t("Add to queue", "加入队列");
    case "turn.steer":
      return t("Steer current turn", "引导本轮");
    case "turn.follow_up":
      return t("Send follow-up", "发送后续输入");
  }
}

export function DeliveryPicker({
  state,
  title,
  turnControl,
  t,
  close,
  ready,
  draft,
  select,
  initial,
}: Panel & {
  draft: string;
  initial: Delivery;
  select: (choice: Delivery) => void;
}) {
  const [choice, choose] = useState(initial);
  const label = t("Choose delivery", "选择发送方式");
  const agent = agentNames[state.native!.provider];
  const ended = state.active?.turnId !== choice.turnId;
  const methods = [
    [
      "queue.add",
      t("Platform queue", "平台排队"),
      t(
        "The platform sends it after the current turn.",
        "当前轮结束后由平台发送。",
      ),
    ],
    [
      "turn.steer",
      t("Steer", "引导 · Steer"),
      t("Guide this turn while the agent works.", "在执行间隙补充要求。"),
    ],
    [
      "turn.follow_up",
      t("Follow-up", "后续输入 · Follow-up"),
      t(
        "The agent handles it after its current task.",
        "当前任务结束后由智能体处理。",
      ),
    ],
  ] as const;
  return (
    <Modal label={label} cancel={close}>
      <div className="palette-content delivery-picker">
        <h2 tabIndex={-1} data-turn-focus>
          {label}
        </h2>
        <p>
          {title} · {agent} ·{" "}
          {ended
            ? t("Turn ended. Your draft was kept.", "本轮已结束，草稿已保留。")
            : t(
                "Choose a method to return to your draft. Send separately.",
                "选用后返回草稿，需另行发送。",
              )}
        </p>
        <div id="palette-results">
          {methods.map(([type, name, description]) => {
            const option = { type, turnId: choice.turnId };
            const enabled = available(state, option);
            return (
              <button
                ref={turnControl}
                key={type}
                aria-label={name}
                aria-pressed={type === choice.type}
                data-selected={type === choice.type}
                disabled={!enabled}
                onClick={() => choose(option)}
              >
                {name}
                <span>
                  {enabled || ended
                    ? description
                    : type === "queue.add" && state.controls.queue.length >= 64
                      ? t(
                          "Queue full. Cancel an item or wait.",
                          "队列已满，请撤回一项或稍候。",
                        )
                      : type === "queue.add"
                        ? t(
                            "The server has not enabled queueing for this turn.",
                            "服务未为本轮启用排队。",
                          )
                        : t(
                            `${agent} does not offer this method on this turn.`,
                            `${agent} 本轮不支持该方式。`,
                          )}
                </span>
              </button>
            );
          })}
        </div>
        <div className="palette-keys">
          {t("Draft", "草稿")} · <bdi>{printable(draft)}</bdi>
        </div>
        <div className="foot">
          <button onClick={close}>{t("Cancel", "取消")}</button>
          <button
            ref={turnControl}
            className="primary"
            disabled={!ready || !available(state, choice)}
            onClick={() => select(choice)}
          >
            {t("Use this method", "选用此方式")}
          </button>
        </div>
      </div>
    </Modal>
  );
}

type Entry = Snapshot["controls"]["queue"][number];

export function QueuePanel({
  literal,
  state,
  title,
  turnControl,
  t,
  close,
  ready,
  submit,
  children,
  notice,
}: Panel & {
  literal: boolean;
  submit: (action: Action) => void;
  children: ReactNode;
  notice: ReactNode;
}) {
  const [edit, open] = useState<{
    entry: Entry;
    value: string;
    submitted?: string;
  }>();
  const { queue } = state.controls;
  const label = t("Queue and current task", "队列与当前任务");
  const agent = agentNames[state.native!.provider];
  const changed =
    edit &&
    !queue.some(
      (row) =>
        row.entryId === edit.entry.entryId &&
        row.revision === edit.entry.revision &&
        row.state === "queued" &&
        row.text === edit.entry.text,
    );
  const action =
    edit &&
    ({
      type: "queue.update",
      payload: { entryId: edit.entry.entryId, ...content(edit.value) },
    } as const);
  const valid =
    action &&
    plainMessage(edit.value, literal, state.native?.provider) &&
    fitsCommand(state, action);
  useEffect(() => {
    if (
      edit?.submitted &&
      edit.submitted === edit.value &&
      queue.some(
        (row) =>
          row.entryId === edit.entry.entryId &&
          row.revision > edit.entry.revision &&
          row.text === edit.submitted,
      )
    )
      open(undefined);
  }, [edit, queue]);
  return (
    <Modal label={label} cancel={close}>
      <div className="palette-content queue-panel">
        <h2 tabIndex={-1} data-turn-focus>
          {label}
        </h2>
        <p>
          {title} · {agent} · {state.native!.host} / {state.native!.root}
        </p>
        {notice}
        {state.active && (
          <div className="palette-keys">
            {t("Current turn", "当前轮次")} · {state.active.turnId} {children}
          </div>
        )}
        <p>
          {queue.length
            ? t(
                "Queued messages run after the current turn.",
                "排队中的消息在本轮结束后发送。",
              )
            : t("Queue is empty", "队列为空")}
        </p>
        {queue.length > 0 && (
          <ol>
            {queue.map((entry, i) => {
              const { entryId, revision, text } = entry;
              const editing = edit?.entry.entryId === entryId && !changed;
              const source = entry.source.split(" · ")[0]!.split("/")[1];
              return (
                <li key={entryId + "-" + revision}>
                  <span>{String(i + 1).padStart(2, "0")}</span>
                  <div>
                    <small>
                      {source} ·{" "}
                      {entry.state === "queued"
                        ? t("Queued", "排队中")
                        : entry.state === "blocked"
                          ? t(
                              "Blocked. Cancel this item to remove it.",
                              "已阻止，可撤回。",
                            )
                          : entry.state === "claimed"
                            ? t("Preparing", "正在准备")
                            : entry.state === "unknown"
                              ? t(
                                  "Outcome unknown. Check activity.",
                                  "结果未知，请核对活动。",
                                )
                              : t("Dispatching", "正在派发")}
                    </small>
                    <p>
                      {text === undefined
                        ? t("Original text unavailable", "暂无法查看原文")
                        : printable(text)}
                    </p>
                  </div>
                  {!editing &&
                    entry.state === "queued" &&
                    text !== undefined && (
                      <button
                        ref={turnControl}
                        disabled={!!edit || !ready}
                        onClick={() => open({ entry, value: text })}
                      >
                        {t("Edit item", "编辑排队项")}
                      </button>
                    )}
                  {["queued", "claimed", "blocked"].includes(entry.state) &&
                    !editing && (
                      <button
                        ref={turnControl}
                        disabled={!!edit || !ready}
                        onClick={() =>
                          submit({ type: "queue.cancel", payload: { entryId } })
                        }
                      >
                        {t("Cancel item", "撤回排队项")}
                      </button>
                    )}
                </li>
              );
            })}
          </ol>
        )}
        {edit && action && (
          <section>
            <label>
              {t("Replacement text", "替换全文")}
              <textarea
                autoFocus
                rows={3}
                value={edit.value}
                onChange={(e) => open({ ...edit, value: e.target.value })}
              />
            </label>
            {changed && (
              <p role="alert">
                {t(
                  "This item changed. Review the queue before editing again.",
                  "排队项已变化，请核对后重新编辑。",
                )}
              </p>
            )}
            {!valid && (
              <p role="alert">
                {t(
                  "Enter plain text up to 4096 bytes. Commands cannot be queued.",
                  "请填写非空纯文本，最多 4096 字节。不可排队执行命令。",
                )}
              </p>
            )}
            <button onClick={() => open(undefined)}>
              {t("Close editor", "收起编辑")}
            </button>
            <button
              ref={turnControl}
              disabled={
                !valid || !ready || changed || edit.entry.text === edit.value
              }
              onClick={() => {
                submit(action);
                open({ ...edit, submitted: edit.value });
              }}
            >
              {t("Save replacement", "保存替换")}
            </button>
          </section>
        )}
        <div className="foot">
          <button className="primary" onClick={close}>
            {t("Back to chat", "返回对话")}
          </button>
        </div>
      </div>
    </Modal>
  );
}
