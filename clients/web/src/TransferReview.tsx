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
  return (
    <section
      className="transfer-review"
      aria-label={t("Transfer review", "交接预览")}
      tabIndex={-1}
    >
      <div className="route">
        <div>
          <small>{t("Current", "当前")}</small>
          <strong>
            {room.profile}@{room.profileRevision}
          </strong>
          {p.sourceModel} · {p.sourceTools.join(", ") || none}
        </div>
        <div>
          <small>{t("New context", "全新上下文")}</small>
          <strong>{p.identity}</strong>
          {p.target.model} · {p.targetTools.join(", ") || none}
        </div>
      </div>
      <p>
        {location.host} · {room.sid}
      </p>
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
      <p>
        {t(
          "Local Mock · No external account · Extra usage possible · Cost unknown · Tokens unknown",
          "本地 Mock · 无外部账号 · 可能产生额外用量 · 费用和令牌数未知",
        )}
      </p>
      {p.previous !== null && (
        <p>
          {t("Last departure", "上次离开位置")} #{p.previous} ·{" "}
          {t("Unsynced turns", "未同步轮次")} {p.missing.length}
          <br />
          {p.missing.join(" · ")}
        </p>
      )}
      <p>
        {t("Queue stays on the old binding", "队列保留在原绑定")} ·{" "}
        {p.held.length} {p.held.join(" · ")}
      </p>
      <details>
        <summary>
          {t(
            "Binding, tool changes and risk codes",
            "绑定、工具变化与风险代码",
          )}
        </summary>
        <p>
          {room.bindingId} · #{room.through}
        </p>
        <p>{p.changes.join(" · ") || none}</p>
        <p>{p.risks.join(" · ")}</p>
      </details>
      <h4>
        {t("Exact transfer", "实际交付内容")} · {p.size} / {p.capacity} B
      </h4>
      <pre data-testid="transfer">{JSON.stringify(p.transfer, null, 2)}</pre>
      <small>
        {t("Expires", "到期时间")} {localTime(p.expires, t)}
      </small>
    </section>
  );
}
