import {
  createContext,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Failure, request, type Identity } from "./api";
import type { Copy } from "./Access";
import type { Snapshot } from "./sessions";

type Policy = {
  version: number;
  revision: number;
  policy: number;
  acl: number;
  project: number;
  enabled: boolean;
  file: string | null;
  workspace: boolean;
  pending: string | null;
};
type Mode = "ask" | "workspace" | "file";

function parse(data: Record<string, unknown>, state: Snapshot): Policy {
  const {
    version,
    revision,
    policy,
    acl,
    project,
    enabled,
    file,
    workspace,
    pending,
  } = data;
  if (
    data.sessionId !== state.sid ||
    data.bindingId !== state.bindingId ||
    typeof version !== "number" ||
    typeof revision !== "number" ||
    typeof policy !== "number" ||
    typeof acl !== "number" ||
    typeof project !== "number" ||
    ![version, revision, policy, project, acl].every(
      (n) => Number.isSafeInteger(n) && n >= 0,
    ) ||
    typeof enabled !== "boolean" ||
    typeof workspace !== "boolean" ||
    !(file === null || typeof file === "string") ||
    !(pending === null || typeof pending === "string") ||
    (workspace && file !== null) ||
    (!enabled && (workspace || file !== null))
  )
    throw new Failure(0);
  return {
    version,
    revision,
    policy,
    acl,
    project,
    enabled,
    file,
    workspace,
    pending,
  };
}

const Permissions = createContext<{ menu: ReactNode; allow: ReactNode } | null>(
  null,
);
export function PermissionMenu() {
  return useContext(Permissions)?.menu ?? null;
}
export function AllowFile() {
  return useContext(Permissions)?.allow ?? null;
}

export function ReadGrants({
  user,
  state,
  t,
  ready,
  children,
}: {
  user: Identity;
  state: Snapshot;
  t: Copy;
  ready: boolean;
  children: ReactNode;
}) {
  const [current, set] = useState<Policy>();
  const [confirm, review] = useState<Policy>();
  const [uncertain, warn] = useState(false);
  const [busy, wait] = useState(false);
  const [retry, reload] = useState(0);
  const [failed, fail] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const { sid, bindingId, revision, controls } = state;
  const url = "sessions/" + sid + "/read-grants";
  const enabled =
    state.native?.provider === "pi" && !state.archived && !state.shared;
  useEffect(() => {
    if (!enabled || busy) return;
    const abort = new AbortController();
    async function read() {
      try {
        const data = parse(
          await request(
            url,
            user,
            undefined,
            undefined,
            undefined,
            abort.signal,
          ),
          state,
        );
        if (!abort.signal.aborted) {
          set(data);
          fail(false);
        }
      } catch {
        if (!abort.signal.aborted) {
          fail(true);
          set(undefined);
        }
      }
    }
    void read();
    const refresh = () => reload((x) => x + 1);
    window.addEventListener("focus", refresh);
    const timer = window.setInterval(() => {
      if (!document.hidden) refresh();
    }, 15000);
    return () => {
      abort.abort();
      window.removeEventListener("focus", refresh);
      clearInterval(timer);
    };
  }, [enabled, url, bindingId, revision, user, controls.approval, busy, retry]);
  if (!enabled) return children;
  const live = ready && !busy && current && current.revision === revision;
  async function change(mode: Mode) {
    if (!current || !live) return;
    wait(true);
    warn(false);
    try {
      const { version, policy, project, acl } = current;
      const data = await request(
        url,
        user,
        {
          mode,
          expectedRevision: revision,
          version,
          policy,
          project,
          acl,
          bindingId,
          ...(mode === "file" && { approvalId: controls.approval }),
        },
        crypto.randomUUID(),
        { method: "PUT", editRevision: null },
      );
      const next = parse(data, state);
      if (next.version !== version + 1) throw new Failure(0);
      set(next);
    } catch {
      set(undefined);
      warn(true);
    } finally {
      wait(false);
    }
  }
  const allow = controls.approval &&
    current?.pending === controls.approval &&
    current.enabled &&
    !current.workspace && (
      <button
        disabled={!live}
        title={t(
          "Allow this read and remember this path for this login. Replaces any previous path.",
          "允许本次读取并在本次登录期间记住该路径，替换此前授权的路径。",
        )}
        onClick={() => void change("file")}
      >
        {t("Allow this file for this session", "当前会话允许读取此文件")}
      </button>
    );
  const menu = (
    <>
      <button
        data-action="read-permissions"
        aria-haspopup="dialog"
        onClick={() => {
          review(undefined);
          reload((x) => x + 1);
          dialog.current?.showModal();
        }}
      >
        {busy
          ? t("Updating…", "更新中…")
          : !current
            ? t("Check permissions", "核对权限")
            : current.workspace
              ? t("No approval · Reads", "无审批 · 读取")
              : current.file
                ? t("1 file allowed", "已授权 1 项")
                : t("Ask when needed", "需要时询问")}{" "}
        ⌄
      </button>
      {uncertain && (
        <span role="alert">
          {t(
            "Change unconfirmed. Check permissions before continuing.",
            "变更未确认，请先核对权限。",
          )}
        </span>
      )}
      <dialog
        className="read-grants"
        ref={dialog}
        aria-label={t("Session permissions", "会话权限")}
        onClose={() => review(undefined)}
      >
        <h3>{t("Session permissions", "会话权限")}</h3>
        {t("Bound model", "绑定模型")} <bdi>{state.native?.model}</bdi>
        <p>
          {t(
            "Pi sandbox · This private session and login only. File contents go to the bound model. Writes, commands and required approvals still need a decision.",
            "Pi 沙箱 · 仅限当前私有会话和本次登录。读取的内容会发送给绑定模型。写入、命令和强制审批仍需逐次决定。",
          )}
        </p>
        {failed ? (
          <p role="alert">
            {t("Could not verify permissions.", "无法核对权限。")}
          </p>
        ) : (
          current && (
            <>
              <p>
                {!current.enabled ? (
                  t(
                    "Policy requires individual decisions.",
                    "当前策略要求逐次决定。",
                  )
                ) : current.workspace ? (
                  t(
                    "No approval for future workspace file reads. Pending requests stay open.",
                    "后续工作区文件读取无需审批，待处理的请求仍需决定。",
                  )
                ) : current.file ? (
                  <>
                    {t("Allowed path", "已授权路径")} <bdi>{current.file}</bdi>
                  </>
                ) : (
                  t("Ask when needed", "需要时询问")
                )}
              </p>
              {(current.workspace || current.file) && (
                <button disabled={!live} onClick={() => void change("ask")}>
                  {t("Revoke and ask when needed", "撤销授权并恢复询问")}
                </button>
              )}
              {current.enabled &&
                !current.workspace &&
                (!confirm ? (
                  <button disabled={!live} onClick={() => review(current)}>
                    {t("No approval for workspace reads…", "工作区读取无审批…")}
                  </button>
                ) : (
                  <>
                    <p>
                      {t(
                        "All future sandbox file reads can share private project data with this model. This replaces the previous grant. Pending requests still need your decision.",
                        "今后沙箱读取的工作区文件可能包含私有数据，内容会发送给该模型。此选择替换原有授权，不处理等待中的请求。",
                      )}
                    </p>
                    <button
                      disabled={
                        !live ||
                        confirm.version !== current.version ||
                        confirm.policy !== current.policy ||
                        confirm.acl !== current.acl ||
                        confirm.project !== current.project ||
                        confirm.revision !== current.revision
                      }
                      onClick={() => {
                        review(undefined);
                        void change("workspace");
                      }}
                    >
                      {t("Confirm no approval for reads", "确认读取无审批")}
                    </button>
                  </>
                ))}
            </>
          )
        )}
        {uncertain && (
          <p role="alert">
            {t(
              "Change unconfirmed. Refresh to check.",
              "变更未确认，请刷新核对。",
            )}
          </p>
        )}
        <button
          onClick={() => {
            warn(false);
            review(undefined);
            reload((x) => x + 1);
          }}
        >
          {t("Refresh", "刷新")}
        </button>
        <button onClick={() => dialog.current?.close()}>
          {t("Close", "关闭")}
        </button>
      </dialog>
    </>
  );
  return (
    <Permissions.Provider value={{ allow, menu }}>
      {children}
    </Permissions.Provider>
  );
}
