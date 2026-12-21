import type { Identity } from "./api";
import { FileReview } from "./FileReview";
import { useLayoutEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import type { Action } from "./commands";
import type { Timeline } from "./replay";

type Props = {
  user: Identity;
  server: string;
  state: Timeline;
  disabled: boolean;
  send: (action: Action) => void;
  t: Copy;
};

export function Reconciliation({
  user,
  server,
  state,
  disabled,
  send,
  t,
}: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [review, setReview] = useState<string | null>(null);
  const [risk, acknowledge] = useState(false);
  useLayoutEffect(() => {
    if (review && !dialog.current?.open) dialog.current?.showModal();
  }, [review]);
  const attempt = state.controls.resolution;
  const turn = state.active;
  if (!attempt || !turn)
    return (
      <p>
        {t(
          "Outcome unknown. No attempt is available for review.",
          "结果未知，当前没有可核对的尝试。",
        )}
      </p>
    );

  const version = JSON.stringify([
    server,
    state.sid,
    state.epoch,
    state.revision,
    state.through,
    state.bindingId,
    turn.turnId,
    attempt.operation,
    attempt.attemptId,
  ]);
  const current = review === version && !disabled;
  const ready = current && risk;
  return (
    <section className="decision">
      <strong>{t("Outcome unknown", "执行结果未知")}</strong>
      <p>
        {t(
          "New turns are paused until the outstanding attempts are reviewed.",
          "核对尚未结束的尝试前，暂停启动新轮次。",
        )}
      </p>
      {disabled && (
        <p>
          {t(
            "Wait for the latest authorized events before reviewing.",
            "请等待最新授权事件同步后再核对。",
          )}
        </p>
      )}
      <button
        disabled={disabled}
        onClick={() => {
          acknowledge(false);
          setReview(version);
        }}
      >
        {t("Review unknown attempt", "核对未知尝试")}
      </button>
      {review && (
        <dialog
          ref={dialog}
          className="reconcile"
          aria-labelledby="resolution-title"
          onClose={() => setReview(null)}
        >
          <h3 id="resolution-title">
            {t("Review unknown attempt", "核对未知尝试")}
          </h3>
          {!current ? (
            <p role="alert">
              {t(
                "Review expired. Go back and review the latest state.",
                "核对已过期。请返回并重新核对最新状态。",
              )}
            </p>
          ) : (
            <>
              <p>
                {t(
                  "This operation may already have run. Closing ends tracking without marking it successful. Nothing will be resent.",
                  "操作可能已经执行。关闭只结束跟踪，不标记成功，也不会重发。",
                )}
              </p>
              <dl>
                {[
                  [t("Operation", "操作"), attempt.operation],
                  [t("Attempt", "尝试"), attempt.attemptId],
                  [t("Server", "服务"), server],
                  [t("Session", "会话"), state.sid],
                  [t("Turn", "轮次"), turn.turnId],
                  [t("Binding", "绑定"), state.bindingId],
                  [t("Revision", "版本"), state.revision],
                ].map(([label, value]) => (
                  <div key={label}>
                    <dt>{label}</dt>
                    <dd>{value}</dd>
                  </div>
                ))}
              </dl>
              <strong>
                {t("Last confirmed events through", "最近确认至事件")} #
                {state.through}
              </strong>
              <ol>
                {state.events.slice(-5).map((event) => (
                  <li key={event.seq}>
                    #{event.seq} · {event.type}
                  </li>
                ))}
              </ol>
              <p>
                {attempt.child
                  ? t(
                      "Review the main turn separately after this action. The turn will remain frozen.",
                      "本次仅关闭关联操作。主轮次保持冻结，须另行核对。",
                    )
                  : t(
                      "This closes the current turn. Blocked queue entries stay blocked.",
                      "本次将关闭当前轮次。已阻塞的队列项仍保持阻塞。",
                    )}
              </p>
              <FileReview user={user} target={{ sid: state.sid }} t={t} />
              <label>
                <input
                  type="checkbox"
                  checked={risk}
                  onChange={(event) => acknowledge(event.target.checked)}
                />
                {t(
                  "I checked the evidence and accept the risk of an unknown outcome.",
                  "我已核对证据并接受结果未知的风险。",
                )}
              </label>
            </>
          )}
          <div className="session-actions">
            <button onClick={() => dialog.current?.close()}>
              {t("Go back", "返回")}
            </button>
            <button
              className="primary"
              disabled={!ready}
              onClick={() => {
                if (!ready) return;
                dialog.current?.close();
                send({
                  type: "dispatch.resolve",
                  payload: {
                    attemptId: attempt.attemptId,
                    decision: "closeWithoutRetry",
                    acknowledgeRisk: true,
                  },
                });
              }}
            >
              {t("Close without retry", "关闭跟踪且不重试")}
            </button>
          </div>
        </dialog>
      )}
    </section>
  );
}
