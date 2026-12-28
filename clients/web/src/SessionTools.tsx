import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, type Identity } from "./api";
import { changeSession, validMember, viewers, type Change } from "./history";
import type { Snapshot } from "./sessions";

type Props = {
  user: Identity;
  room: Snapshot;
  t: Copy;
  disabled: boolean;
  busy: boolean;
  lock: (pending: boolean) => void;
  refresh: () => void;
  denied: (error: unknown) => void;
};
type Notice = Change["action"] | "conflict" | "unknown" | "unavailable";

export function SessionTools({
  user,
  room,
  t,
  disabled,
  busy,
  lock,
  refresh,
  denied,
}: Props) {
  const [access, display] = useState<Awaited<ReturnType<typeof viewers>>>();
  const [target, edit] = useState("");
  const [notice, report] = useState<Notice>();
  const panel = useRef<HTMLDivElement>(null);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    if (access) panel.current?.focus();
  }, [access]);
  async function update(change?: Change) {
    if (busy || disabled || !navigator.onLine) return;
    lock(true);
    report(undefined);
    try {
      let result: Notice | undefined;
      if (change) {
        try {
          await changeSession(user, room, change);
          result = change.action;
        } catch (error) {
          if (
            error instanceof IdentityChanged ||
            (error instanceof Failure && error.status === 401)
          )
            throw error;
          result =
            error instanceof Failure && error.status === 409
              ? "conflict"
              : error instanceof Failure &&
                  [403, 404, 422].includes(error.status)
                ? "unavailable"
                : "unknown";
        }
      }
      if (!mounted.current) return;
      // Always read the authoritative list, even after a lost write response.
      const latest = await viewers(user, room.sid);
      if (!mounted.current) return;
      display(latest);
      report(result);
      edit("");
      refresh();
    } catch (error) {
      if (mounted.current) denied(error);
    } finally {
      if (mounted.current) lock(false);
    }
  }
  const messages = {
    conflict: t(
      "Conflict. Check current access, revision and external use before retrying.",
      "发生冲突。请先核对当前权限、版本和外部占用。",
    ),
    unavailable: t(
      "Action unavailable. Check the member ID and permissions.",
      "操作不可用。请核对成员 ID 和权限。",
    ),
    unknown: t(
      "Result unknown. Verify the session and viewers before retrying.",
      "结果不明。请先核实会话和查看者列表。",
    ),
    grant: t("View granted", "已授权查看"),
    revoke: t("View revoked", "已撤销查看权限"),
    archive: t("Archive confirmed", "已确认归档"),
    reopen: t("Reopen confirmed", "已确认重新打开"),
    resume: t("History position verified", "已核实历史位置"),
  };
  const warning =
    notice === "conflict" || notice === "unknown" || notice === "unavailable";
  return (
    <fieldset disabled={busy || disabled} className="parameters">
      <div className="session-actions">
        <button
          aria-expanded={!!access}
          onClick={() => {
            if (!access) return update();
            display(undefined);
            edit("");
            report(undefined);
          }}
        >
          {access
            ? t("Close session settings", "收起会话设置")
            : t("Manage session", "管理会话")}
        </button>
        {access && (
          <button onClick={() => update()}>
            {t("Refresh session access", "刷新会话权限")}
          </button>
        )}
      </div>
      {busy && <span role="status"> {t("Checking…", "正在核对…")}</span>}
      {access && (
        <div tabIndex={-1} ref={panel}>
          {notice && (
            <p role={warning ? "alert" : "status"}>
              {room.archived &&
              room.profile === "acp" &&
              (notice === "conflict" || notice === "unavailable")
                ? t(
                    "Could not reopen ACP. Check history support and host access. Without matching history, start a new session. No message sent.",
                    "无法重新打开 ACP。请核对历史加载能力和主机权限。没有匹配的历史时，请新建会话。未发送消息。",
                  )
                : messages[notice]}
            </p>
          )}
          <div className="session-actions">
            {room.archived ? (
              <button onClick={() => update({ action: "reopen" })}>
                {room.profile === "acp"
                  ? t("Verify and reopen ACP", "核对并重新打开 ACP")
                  : t("Reopen", "重新打开")}
              </button>
            ) : (
              <>
                <button
                  disabled={!!room.active}
                  onClick={() => update({ action: "archive" })}
                >
                  {room.profile === "acp"
                    ? t("Archive and end ACP session", "归档并结束 ACP 会话")
                    : t("Archive", "归档")}
                </button>
                {room.profile === "rpi-history" && (
                  <button
                    disabled={!!room.active}
                    onClick={() => update({ action: "resume" })}
                  >
                    {t("Resume history", "恢复历史")}
                  </button>
                )}
              </>
            )}
          </div>
          {room.profile === "acp" && (
            <p>
              {room.archived
                ? t(
                    "Reopening requires the original peer to load matching text history. Without history support or with replayed tool calls or thinking, the archive stays read-only. No message is sent.",
                    "重新打开要求原对端能加载匹配的纯文本历史。若不支持加载历史，或回放包含工具调用或思考记录，归档将保持只读。不会发送消息。",
                  )
                : t(
                    "Archiving stops the peer. Reopening requires history support and matching text. Replays with tool calls or thinking stay read-only.",
                    "归档会停止对端。只有对端支持加载历史且纯文本完全匹配才能重新打开。含工具调用或思考记录的回放将保持只读。",
                  )}
            </p>
          )}
          {room.profile === "rpi-history" && (
            <p>
              {t(
                "Resume verifies the offline position only. History stays read-only.",
                "恢复只核实离线位置，历史仍为只读。",
              )}
            </p>
          )}
          {(room.profile === "rpi" && access.imported) ||
          room.profile === "rpi-history" ||
          room.profile === "mock" ||
          room.profile.startsWith("mock-") ? (
            <div className="profile-grid">
              <div>
                <label>
                  {t("Project member ID", "项目成员 ID")}
                  <input
                    maxLength={128}
                    autoComplete="off"
                    value={target}
                    onChange={(e) => edit(e.target.value)}
                  />
                </label>
                <p>
                  {t(
                    "Viewers can read past and future messages and download attachments by ID, even before you send a message. They cannot upload, control or approve actions.",
                    "对方可以查看已有和后续消息，凭附件 ID 可下载本会话已上传的附件，即使还没发送消息。对方不能上传、控制或审批。",
                  )}
                </p>
                <button
                  disabled={
                    !validMember(target) ||
                    access.members.includes(target) ||
                    access.members.length >= 100
                  }
                  onClick={() =>
                    update({
                      action: "grant",
                      target,
                      revision: access.revision,
                    })
                  }
                >
                  {t("Grant view", "授权查看")}
                </button>
              </div>
              <div>
                <strong>
                  {t("Viewers", "查看者")} · {access.members.length}
                </strong>
                {!access.members.length && (
                  <p>{t("No viewers", "暂无查看者")}</p>
                )}
                {access.members.map((member) => (
                  <div key={member} className="bar">
                    <code>{member}</code>
                    {access.controls.has(member) && (
                      <span>
                        {access.controls.get(member)
                          ? t("Control + approval", "控制与审批")
                          : t("Control", "控制")}
                      </span>
                    )}
                    <button
                      aria-label={t("Revoke ", "撤销 ") + member}
                      onClick={() =>
                        update({
                          action: "revoke",
                          target: member,
                          revision: access.revision,
                        })
                      }
                    >
                      {t("Revoke", "撤销")}
                    </button>
                  </div>
                ))}
              </div>
            </div>
          ) : null}
        </div>
      )}
    </fieldset>
  );
}
