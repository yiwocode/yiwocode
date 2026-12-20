import { useEffect, useState } from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import { preview, type TurnOptions } from "./profiles";

export function useSettings(
  user: Identity,
  sid: string,
  denied: { current: (error: unknown) => void },
) {
  const [options, set] = useState<TurnOptions>({});
  const [verified, confirm] = useState<{
    options: TurnOptions;
    result: Awaited<ReturnType<typeof preview>> | null;
  }>();
  const changed = !!(options.model || options.reasoning);
  useEffect(() => {
    if (!changed) return;
    let live = true;
    void preview(user, sid, options)
      .then((result) => {
        if (live) confirm({ options, result });
      })
      .catch((error: unknown) => {
        if (!live) return;
        if (
          error instanceof Failure &&
          [401, 403, 404].includes(error.status)
        ) {
          denied.current(error);
          return;
        }
        confirm({ options, result: null });
      });
    return () => {
      live = false;
    };
  }, [user, sid, options, changed, denied]);
  const result = verified?.options === options ? verified.result : undefined;
  return { options, set, changed, result, valid: !changed || !!result };
}

export function TurnSettings({
  t,
  settings,
  disabled,
  active,
}: {
  t: Copy;
  settings: ReturnType<typeof useSettings>;
  disabled: boolean;
  active: boolean;
}) {
  const { options, set, changed } = settings;
  function select(key: keyof TurnOptions, value: string) {
    const next = { ...options };
    if (value) next[key] = value;
    else delete next[key];
    set(next);
  }
  return (
    <details className="parameters">
      <summary>{t("This turn only", "仅本轮生效")}</summary>
      <fieldset className="turn-options" disabled={disabled || active}>
        <label>
          {t("Turn model", "本轮模型")}
          <select
            value={options.model ?? ""}
            onChange={(e) => select("model", e.target.value)}
          >
            <option value="">{t("Session default", "会话默认值")}</option>
            <option>deterministic</option>
            <option>compact</option>
          </select>
        </label>
        <label>
          {t("Turn reasoning", "本轮推理强度")}
          <select
            value={options.reasoning ?? ""}
            onChange={(e) => select("reasoning", e.target.value)}
          >
            <option value="">{t("Session default", "会话默认值")}</option>
            <option value="low">{t("Low", "低")}</option>
            <option value="high">{t("High", "高")}</option>
          </select>
        </label>
      </fieldset>
      <p>
        {t(
          "Changing models starts a new Mock receiver. Profile and session defaults stay unchanged.",
          "更换模型需要重新启动 Mock 接收器。配置与会话默认值保持不变。",
        )}
      </p>
      {changed && (
        <button disabled={disabled} onClick={() => set({})}>
          {t("Reset this turn", "重置本轮设置")}
        </button>
      )}
    </details>
  );
}

export function TurnPreview({
  t,
  settings,
}: {
  t: Copy;
  settings: ReturnType<typeof useSettings>;
}) {
  const { changed, result } = settings;
  if (!changed) return null;
  if (result === null)
    return (
      <p role="alert">
        {t(
          "Preview failed. Reset or change the turn settings.",
          "预览失败，请重置或修改本轮设置。",
        )}
      </p>
    );
  return (
    <p role="status">
      {result ? (
        <>
          {t("This turn", "本轮")} · {result.model} · {result.reasoning} ·{" "}
          {result.restart
            ? t("New receiver required", "需要重启接收器")
            : t("No restart needed", "无需重启")}
        </>
      ) : (
        t("Checking turn settings…", "正在检查本轮设置…")
      )}
    </p>
  );
}
