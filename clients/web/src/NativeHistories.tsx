import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, type Identity } from "./api";
import { histories, associate, type Histories } from "./history";
import { snapshot, type Snapshot } from "./sessions";
import type { Target } from "./native";
import "./NativeHistories.css";

export function NativeHistories({
  user,
  target,
  t,
  cancel,
  opened,
  denied,
}: {
  user: Identity;
  target: Target;
  t: Copy;
  cancel: () => void;
  opened: (room: Snapshot) => void;
  denied: (error: unknown) => void;
}) {
  const [items, setItems] = useState<Histories>();
  const [query, search] = useState("");
  const [selected, select] = useState("");
  const [review, show] = useState(false);
  const [pending, lock] = useState(false);
  const [notice, report] = useState("");
  const [attempt, refresh] = useState(0);
  const [previousSource, rememberSource] = useState("");
  function recheck() {
    if (pending) return;
    setItems(undefined);
    report("");
    show(false);
    rememberSource("");
    refresh((n) => n + 1);
  }
  const mounted = useRef(false);
  const input = useRef<HTMLInputElement>(null);
  const action = useRef<HTMLButtonElement>(null);
  const current = useRef({ denied, t });
  useEffect(() => {
    current.current = { denied, t };
  });
  useEffect(() => {
    let active = true;
    mounted.current = true;
    input.current?.focus();
    void histories(user, target.id)
      .then((rows) => {
        if (active) setItems(rows.filter((item) => item.preview));
      })
      .catch((error: unknown) => {
        if (!active) return;
        if (
          error instanceof IdentityChanged ||
          (error instanceof Failure && error.status === 401)
        )
          current.current.denied(error);
        else
          report(
            current.current.t(
              "History unavailable. Check project ownership and administrator access.",
              "历史不可用。请核对项目所有权和管理员权限。",
            ),
          );
      });
    return () => {
      active = false;
      mounted.current = false;
    };
  }, [target.id, user, attempt]);
  useEffect(() => {
    if (review) action.current?.focus();
  }, [review]);
  const visible = items?.filter((item) =>
    item.preview?.title.toLowerCase().includes(query.trim().toLowerCase()),
  );
  const choice = visible?.find((item) => item.id === selected) ?? visible?.[0];
  const source = choice?.source ?? previousSource;
  const preview = choice?.preview;
  const back = () => {
    if (pending) return;
    if (review) {
      show(false);
      input.current?.focus();
    } else cancel();
  };
  const label = {
    available: t("Resumable", "可恢复"),
    external: t("Occupied", "占用中"),
    unsupported: t("Record only", "仅记录"),
    unverified: t("Check host", "待核实"),
  };
  async function open() {
    if (!choice || !preview || pending) return;
    if (!preview.session && !review) {
      show(true);
      return;
    }
    lock(true);
    try {
      const sid =
        preview.session ??
        (await associate(user, target.id, target.workspaceId, choice));
      if (!mounted.current) return;
      const room = await snapshot(user, sid);
      if (!mounted.current) return;
      if (preview.session && (!room.archived || room.profile !== "acp"))
        throw new Failure(409);
      opened(room);
    } catch (error) {
      if (!mounted.current) return;
      setItems(undefined);
      rememberSource(choice.source);
      show(false);
      lock(false);
      if (
        error instanceof IdentityChanged ||
        (error instanceof Failure && error.status === 401)
      )
        denied(error);
      else if (
        error instanceof Failure &&
        error.status === 409 &&
        !preview.session
      ) {
        report(
          t(
            "Link not confirmed. Check existing sessions and the host writer, then check again.",
            "未确认关联。请核对已有会话和主机写入进程，然后重新检查。",
          ),
        );
      } else
        report(
          t(
            "Open not confirmed. Check sessions and host access before trying again.",
            "未确认打开。请先核对已有会话和主机权限再试。",
          ),
        );
    }
  }
  return (
    <section
      className="setup native-history"
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing) back();
      }}
    >
      <h2>
        {review
          ? t("Resume options", "恢复选项")
          : t("Native history", "原生历史")}
      </h2>
      <p>
        <bdi>{target.name}</bdi>
        {source && (
          <>
            {" "}
            /{" "}
            {source === "acp"
              ? "ACP"
              : source === "claude"
                ? "Claude Code"
                : "RPi"}
          </>
        )}
      </p>
      {notice ? (
        <p role="alert">{notice}</p>
      ) : (
        !review && (
          <>
            <label>
              {t("Search history", "搜索历史")}
              <input
                ref={input}
                type="search"
                maxLength={128}
                placeholder={t("Find by title", "按标题查找")}
                value={query}
                onChange={(e) => {
                  search(e.target.value);
                  select("");
                }}
              />
            </label>
            {!items ? (
              <p role="status">{t("Checking access…", "核对访问权限…")}</p>
            ) : !visible?.length ? (
              <p>
                {t("No matching authorized histories", "没有匹配的已授权历史")}
              </p>
            ) : (
              <div className="history-list">
                {visible.map((item) => (
                  <button
                    disabled={pending}
                    key={item.id}
                    aria-pressed={choice === item}
                    onClick={() => select(item.id)}
                  >
                    <bdi>◷ {item.preview?.title}</bdi>
                    <small>
                      {item.preview?.updated
                        ? new Date(item.preview.updated).toLocaleString(
                            undefined,
                            {
                              month: "numeric",
                              day: "numeric",
                              hour: "2-digit",
                              minute: "2-digit",
                              hour12: false,
                            },
                          )
                        : ""}
                    </small>
                    <span>{label[item.state]}</span>
                  </button>
                ))}
              </div>
            )}
          </>
        )
      )}
      {preview && choice && (
        <div className="history-summary" aria-live="polite">
          {review && (
            <strong>
              <bdi>{preview.title}</bdi>
            </strong>
          )}
          {preview.model && (
            <div>
              <bdi>{preview.model}</bdi>
            </div>
          )}
          {preview.note && (
            <div>
              <bdi>{preview.note}</bdi>
            </div>
          )}
          <small>
            {preview.root} ·{" "}
            {preview.session
              ? t(
                  "Open the archive, then verify the original peer in Manage session.",
                  "打开归档后，可在管理会话中核对原对端。",
                )
              : choice.state === "external"
                ? t(
                    "Wait for the other writer to release this session.",
                    "请等待外部写入者释放会话。",
                  )
                : choice.state === "available"
                  ? t(
                      "Continue the original native context.",
                      "延续原生上下文。",
                    )
                  : t("Check the history on the host.", "请在主机核对历史。")}
          </small>
          {review && (
            <p>
              {choice?.source === "claude"
                ? t(
                    "Link the text history to this private session. Repeating opens the same session. Sending continues the original Claude Code conversation. A server restart ends access to this native binding.",
                    "关联文本历史到私有会话。重复关联会打开同一会话。发送消息会延续原 Claude Code 上下文。服务重启后无法再使用此原生绑定。",
                  )
                : t(
                    "Link the text history to this private session. Repeating opens the same session. Only sending a message runs RPi.",
                    "关联文本历史到私有会话。重复关联会打开同一会话。发送消息时才运行 RPi。",
                  )}
            </p>
          )}
        </div>
      )}
      <div className="actions">
        <button disabled={pending} onClick={back}>
          {t("Cancel", "取消")}
        </button>
        {!review && (items || notice) && (
          <button disabled={pending} onClick={recheck}>
            {t("Check again", "重新检查")}
          </button>
        )}
        {preview && (choice?.state === "available" || preview.session) && (
          <button
            ref={action}
            className="primary"
            disabled={pending}
            onClick={() => void open()}
          >
            {preview.session
              ? t("View record", "查看记录")
              : review
                ? t("Link and open", "关联并打开")
                : t("View resume options", "查看恢复选项")}
          </button>
        )}
      </div>
    </section>
  );
}
