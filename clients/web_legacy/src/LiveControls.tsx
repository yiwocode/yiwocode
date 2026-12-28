import { useState } from "react";
import { content, type Action } from "./commands";
import type { Snapshot } from "./sessions";
import type { Copy } from "./Access";

type Props = {
  t: Copy;
  disabled: boolean;
  send: (operation: Action) => void;
};
type Entry = Snapshot["controls"]["queue"][number];

function QueueEntry({
  entry,
  index,
  t,
  disabled,
  send,
}: Props & { entry: Entry; index: number }) {
  const [value, edit] = useState("");
  const [open, toggle] = useState(false);
  const { entryId, state } = entry;
  return (
    <li>
      <strong>
        {t("Position", "位置")} {index + 1} · {state}
      </strong>
      <small>
        {entry.source} · {entryId}
      </small>
      {state === "queued" && open && (
        <label>
          {t("Replacement text", "替换全文")} · {index + 1}
          <textarea
            autoFocus
            rows={2}
            maxLength={8192}
            value={value}
            onChange={(e) => edit(e.target.value)}
          />
        </label>
      )}
      <div className="session-actions">
        {state === "queued" && (
          <>
            {open && (
              <button
                disabled={disabled || !value.trim()}
                onClick={() =>
                  send({
                    type: "queue.update",
                    payload: { entryId, ...content(value) },
                  })
                }
              >
                {t("Save replacement", "保存替换")}
              </button>
            )}
            <button aria-expanded={open} onClick={() => toggle(!open)}>
              {open
                ? t("Close editor", "收起编辑")
                : t("Edit item", "编辑排队项")}
            </button>
          </>
        )}
        {(state === "queued" || state === "claimed" || state === "blocked") && (
          <button
            disabled={disabled}
            onClick={() => send({ type: "queue.cancel", payload: { entryId } })}
          >
            {t("Cancel item", "取消排队项")}
          </button>
        )}
      </div>
    </li>
  );
}

function Input({
  t,
  disabled,
  send,
  input,
}: Props & { input: NonNullable<Snapshot["controls"]["input"]> }) {
  const [value, edit] = useState("");
  return (
    <section className="decision">
      <label>
        {t("Requested input", "请求输入")} · {input.prompt}
        <input
          type="text"
          autoComplete="off"
          maxLength={8192}
          value={value}
          onChange={(e) => edit(e.target.value)}
        />
      </label>
      <p>
        {t("Do not enter passwords or credentials.", "请勿输入密码或凭证。")}
      </p>
      <button
        disabled={disabled || !value.trim()}
        onClick={() =>
          send({ type: "input.respond", payload: { inputId: input.id, value } })
        }
      >
        {t("Submit input", "提交输入")}
      </button>
    </section>
  );
}

export function LiveControls({ state, ...props }: Props & { state: Snapshot }) {
  const { approval, input, queue } = state.controls;
  const { t, disabled, send } = props;
  if (!approval && !input && !queue.length) return null;
  return (
    <div className="live-controls">
      {approval && (
        <section className="decision" key={approval}>
          <strong>{t("Permission request", "权限请求")}</strong>
          <p>
            {t(
              "Allow this Mock turn to run the fixture tool once?",
              "允许本轮 Mock 执行一次模拟工具吗？",
            )}
          </p>
          <small>{approval}</small>
          <div className="session-actions">
            <button
              disabled={disabled}
              onClick={() =>
                send({
                  type: "approval.respond",
                  payload: { approvalId: approval, decision: "deny" },
                })
              }
            >
              {t("Deny", "拒绝")}
            </button>
            <button
              disabled={disabled}
              onClick={() =>
                send({
                  type: "approval.respond",
                  payload: { approvalId: approval, decision: "allow" },
                })
              }
            >
              {t("Allow once", "允许一次")}
            </button>
          </div>
        </section>
      )}
      {input && <Input key={input.id} input={input} {...props} />}
      {queue.length > 0 && (
        <section className="decision">
          <strong>
            {t("Session queue", "会话队列")} · {queue.length}
          </strong>
          <ol>
            {queue.map((entry, index) => (
              <QueueEntry
                key={entry.entryId + "-" + entry.revision}
                entry={entry}
                index={index}
                {...props}
              />
            ))}
          </ol>
        </section>
      )}
    </div>
  );
}
