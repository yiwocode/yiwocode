import { localTime } from "./locale";
import type { Copy } from "./Access";
import type { Preview } from "./transfer";
import type { Snapshot } from "./sessions";

export function TransferReview({
  t,
  p,
  room,
}: {
  t: Copy;
  p: Preview;
  room: Snapshot;
}) {
  const none = t("None", "无");
  const native = room.native;
  const mode = String(p.transfer.mode);
  const exact = (
    <>
      <h4>
        {t("Exact transfer", "即将发送的全部内容")} · {p.size} / {p.capacity} B
      </h4>
      <pre data-testid="transfer">{JSON.stringify(p.transfer, null, 2)}</pre>
    </>
  );
  const warning = (
    <p className={native ? "transfer-warning" : undefined}>
      {p.target.effort
        ? t(
            "Host account · Extra model usage · Cost and token count unknown. New conversation with project access. No tools are approved.",
            "使用主机账号，可能产生额外用量，费用和令牌数未知。新对话可访问项目，不批准任何工具。",
          )
        : t(
            "Local Mock · No external account · Extra usage possible · Cost unknown · Tokens unknown",
            "本地 Mock · 无外部账号 · 可能产生额外用量 · 费用和令牌数未知",
          )}
      {native && (
        <>
          <br />
          {t("Queue stays on the old binding", "队列保留在原绑定")} ·{" "}
          {p.held.length}
        </>
      )}
    </p>
  );
  return (
    <>
      <section
        className="transfer-review"
        aria-label={t("Transfer review", "交接预览")}
        tabIndex={-1}
      >
        <div className="route">
          <div>
            <small>{t("Current", "当前")}</small>
            <strong>
              {native
                ? room.profile === "rpi"
                  ? "RPi"
                  : "Claude Code"
                : room.profile}
              @{room.profileRevision}
            </strong>
            {p.sourceModel} · {p.sourceTools.join(", ") || none}
          </div>
          <div>
            <small>{t("New context", "全新上下文")}</small>
            <strong>{p.identity}</strong>
            {p.target.model} {p.target.effort} ·{" "}
            {p.targetTools.join(", ") || none}
          </div>
        </div>
        {native ? (
          <>
            <div className="transfer-scope">
              {t("Transfer scope", "交接范围")}
              {["Summary", "Empty", "Full"].map((m) => (
                <span key={m} aria-current={m === mode}>
                  {m === mode && "✓ "}
                  {m}
                </span>
              ))}
            </div>
            {exact}
          </>
        ) : (
          <p>
            {location.host} · {room.sid}
          </p>
        )}
        <p>
          {t(
            "Project execution remains enabled. Existing shares keep view access. Control and approvals do not transfer.",
            "仍可在项目中执行。现有分享保留查看权，控制权和审批不随交接转移。",
          )}
        </p>
        <p>
          {t(
            "The target can read the working directory and project configuration. A fresh context has no prior history. Review private data before sharing.",
            "目标可读取工作目录和项目配置。新上下文不含旧历史，交接前请检查隐私数据。",
          )}
        </p>
        {!native && warning}
        {p.previous !== null && (
          <p>
            {t("Last departure", "上次离开位置")} #{p.previous} ·{" "}
            {t("Unsynced turns", "未同步轮次")} {p.missing.length}
            <br />
            {p.missing.join(" · ")}
          </p>
        )}
        {(!native || p.held.length > 0) && (
          <p>
            {t("Queue stays on the old binding", "队列保留在原绑定")} ·{" "}
            {p.held.length} {p.held.join(" · ")}
          </p>
        )}
        <details>
          <summary>
            {t(
              "Binding, tool changes and risk codes",
              "绑定、工具变化与风险代码",
            )}
          </summary>
          <p>
            {native && (
              <>
                {location.host} · {room.sid}
                <br />
              </>
            )}
            {room.bindingId} · #{room.through}
          </p>
          <p>{p.changes.join(" · ") || none}</p>
          <p>{p.risks.join(" · ")}</p>
        </details>
        {!native && exact}
        <small>
          {t("Expires", "到期时间")} {localTime(p.expires, t)}
        </small>
      </section>
      {native && warning}
    </>
  );
}
