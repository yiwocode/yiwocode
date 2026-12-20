import { useState } from "react";
import type { Copy } from "./Access";
import type { Histories } from "./history";
import type { Choices } from "./sessions";

export function HistoryList({
  t,
  entries,
  spaces,
  discover,
  submit,
}: {
  t: Copy;
  entries: Histories | undefined;
  spaces: Choices["spaces"];
  discover: () => void;
  submit: (target: string, item: Histories[number]) => void;
}) {
  const [target, choose] = useState("");
  const label = {
    available: t("Available", "可导入"),
    external: t("In use elsewhere · View only", "外部占用 · 仅可查看"),
    unverified: t("Occupancy unknown · View only", "占用状态不明 · 仅可查看"),
    unsupported: t("Unsupported format", "不支持此格式"),
  };
  return (
    <div className="parameters diagnostics">
      <button data-after-save={entries ? "" : undefined} onClick={discover}>
        {t("Discover histories", "发现历史")}
      </button>
      {entries &&
        (!entries.length ? (
          <p>{t("No available history sources", "暂无可用历史来源")}</p>
        ) : (
          <>
            <p>
              {t(
                "Offline samples. Import opens the same timeline on repeat. No external process will be controlled.",
                "离线样本。重复导入会打开原会话，不会接管外部进程。",
              )}
            </p>
            <label>
              {t("Import into workspace", "导入到工作区")}
              <select value={target} onChange={(e) => choose(e.target.value)}>
                <option value="">
                  {t("Choose a workspace", "选择工作区")}
                </option>
                {spaces
                  .filter((s) => s.execute)
                  .map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.id}
                    </option>
                  ))}
              </select>
            </label>
            <ul
              className="turn-options"
              aria-label={t("Native histories", "原生历史")}
            >
              {entries.map((item) => (
                <li key={item.id}>
                  <strong>{item.source}</strong> ·{" "}
                  <code>{item.id.slice(0, 12)}</code>
                  <small>{label[item.state]}</small>
                  {item.state === "available" && (
                    <button
                      disabled={
                        !spaces.some((s) => s.id === target && s.execute)
                      }
                      onClick={() => submit(target, item)}
                    >
                      {t("Import history", "导入历史")}
                    </button>
                  )}
                </li>
              ))}
            </ul>
          </>
        ))}
    </div>
  );
}
