import { useState } from "react";
import type { Copy } from "./Access";
import { paths, type Plan } from "./git";
import { patchStats } from "./lineReview";
import { sameRow, type Inspection, type Row } from "./reviewedIndex";

type Props = {
  data: Inspection;
  t: Copy;
  managed: boolean;
  own: Row[];
  changed: Row[] | undefined;
  message: string;
  edit: (value: string) => void;
  picked: Row[];
  choose: (rows: Row[]) => void;
  close: () => void;
  refresh: () => void;
  review: (plan: Plan) => void;
};
export function IndexChoices({
  data,
  t,
  managed,
  own,
  changed,
  message,
  edit,
  picked,
  choose,
  close,
  refresh,
  review,
}: Props) {
  const [branch, setBranch] = useState("");
  const [all, reviewAll] = useState(false);
  const { revision, staged, files } = data;
  const locked = (row: Row) =>
    row.scope === "staged" && !own.some((other) => sameRow(row, other));
  const partial = (row: Row) =>
    row.scope === "worktree" && paths(staged).includes(row.path);
  const selected = (row: Row) => picked.some((x) => sameRow(row, x));
  const reset = staged.filter((row) => selected(row) && !locked(row));
  const stage = files.filter(selected);
  const foreign = staged.some(locked);
  const complete =
    staged.length > 0 &&
    staged.every(selected) &&
    (!foreign || all) &&
    !stage.length;
  const canReview =
    paths(staged).length <= 128 &&
    staged.every((row) => data.patches.has("staged:" + row.path));
  const field = (
    <label>
      {t("Commit message", "提交说明")}
      <textarea
        rows={2}
        maxLength={4096}
        value={message}
        onChange={(e) => edit(e.target.value)}
      />
    </label>
  );
  if (changed)
    return (
      <>
        <p role="alert">
          {t(
            "The branch or index changed. Nothing was submitted from this preview.",
            "分支或索引已变化，旧预览已失效。",
          )}
        </p>
        <div className="index-list">
          {changed.map((row) => (
            <p key={row.path}>
              <bdi>{row.path}</bdi> ·{" "}
              {staged.some((x) => sameRow(x, row))
                ? t("New or changed", "新增或变化")
                : t("No longer staged", "已移出暂存区")}
            </p>
          ))}
        </div>
        {field}
        <p>
          {t(
            "Review the updated differences. New paths are never included automatically.",
            "请核对最新差异。不会自动包含新增项。",
          )}
        </p>
        <div className="git-buttons">
          <button onClick={close}>{t("Return to review", "返回审阅")}</button>
          <button className="primary" onClick={refresh}>
            {t("Refresh and review", "刷新并核对差异")}
          </button>
        </div>
      </>
    );
  return (
    <>
      <div className="index-list">
        {[...staged, ...files].map((row) => {
          const key = row.scope + ":" + row.path;
          const patch = data.patches.get(key);
          const stats = patch && patchStats(patch);
          const label =
            row.scope === "staged"
              ? t("Staged", "已暂存")
              : t("Worktree", "工作区");
          return (
            <div key={key}>
              <label>
                <input
                  type="checkbox"
                  aria-label={label + " · " + row.path}
                  disabled={
                    locked(row) ||
                    partial(row) ||
                    (row.scope === "worktree" && !patch)
                  }
                  checked={selected(row)}
                  onChange={(e) =>
                    choose(
                      e.target.checked
                        ? [...picked, row]
                        : picked.filter((i) => !sameRow(i, row)),
                    )
                  }
                />
                <bdi>
                  {row.original && row.original + " → "}
                  {row.path}
                </bdi>
                <small>
                  {partial(row)
                    ? t("Partially staged", "部分暂存")
                    : locked(row)
                      ? t("Existing staged · locked", "已有暂存 · 锁定")
                      : label}
                </small>
              </label>
              {patch && stats ? (
                <details open={all && row.scope === "staged"}>
                  <summary>
                    {t("Diff", "差异")} +{stats.added} −{stats.removed}
                  </summary>
                  <pre>{patch}</pre>
                </details>
              ) : (
                <small>
                  {t(
                    "Binary or preview limit. Review separately or reduce changes and refresh.",
                    "二进制或超出预览范围，请单独审阅或减少变更后刷新。",
                  )}
                </small>
              )}
            </div>
          );
        })}
      </div>
      {files.some(partial) && (
        <p role="alert">
          {t(
            "Partially staged files cannot be overwritten here. Review both versions and coordinate first.",
            "不能直接覆盖部分暂存的文件。请核对两个版本并先协调。",
          )}
        </p>
      )}
      {foreign && (
        <>
          <p>
            {t(
              "Existing entries are protected. Coordinate first or review the entire index for this commit.",
              "已有暂存受到保护。请先协调，或核对完整索引后再提交。",
            )}
          </p>
          <div className="git-buttons">
            <button onClick={close}>
              {t("Coordinate first", "先协调处理")}
            </button>
            <button
              disabled={!canReview}
              onClick={() => {
                reviewAll(true);
                choose(staged);
              }}
            >
              {t("Review all staged changes", "重新核对全部暂存项")}
            </button>
          </div>
        </>
      )}
      {files.length + reset.length > 0 && (
        <div className="git-buttons">
          {reset.length > 0 && (
            <button
              onClick={() =>
                review({ action: "unstage", revision, paths: paths(reset) })
              }
            >
              {t("Preview unstage", "预览取消暂存")}
            </button>
          )}
          {files.length > 0 && (
            <button
              disabled={!stage.length || paths(stage).length > 128}
              onClick={() =>
                review({ action: "stage", revision, paths: paths(stage) })
              }
            >
              {t("Preview stage", "预览暂存")}
            </button>
          )}
        </div>
      )}
      {field}
      <p className="git-hint">
        {t(
          "Commit only the entire staged index. Unstaged changes stay here. No push.",
          "仅提交完整暂存区，未暂存内容保留，不会推送。",
        )}
      </p>
      <div className="git-buttons">
        <button onClick={close}>{t("Cancel", "取消")}</button>
        <button onClick={refresh}>{t("Refresh Git", "刷新 Git")}</button>
        <button
          className="primary"
          disabled={
            !complete ||
            !message.trim() ||
            new TextEncoder().encode(message).length > 4096
          }
          onClick={() =>
            review({
              action: "commit",
              revision,
              paths: paths(staged),
              message,
            })
          }
        >
          {t("Preview commit", "预览提交")} · {staged.length}
        </button>
      </div>
      {managed ? (
        <p>
          {t(
            "This worktree is bound to its registered branch.",
            "此工作树固定到登记分支。",
          )}
        </p>
      ) : (
        <details>
          <summary>{t("Branches", "分支")}</summary>
          <label>
            {t("Local branch", "本地分支")}
            <input
              value={branch}
              maxLength={128}
              onChange={(e) => setBranch(e.target.value)}
            />
          </label>
          <div className="git-buttons">
            <button
              disabled={!branch}
              onClick={() =>
                review({
                  action: "branchCreate",
                  revision,
                  branch,
                  startPoint: "HEAD",
                })
              }
            >
              {t("Preview creation", "预览创建分支")}
            </button>
            <button
              disabled={!branch}
              onClick={() =>
                review({ action: "branchSwitch", revision, branch })
              }
            >
              {t("Preview switch", "预览切换")}
            </button>
          </div>
        </details>
      )}
    </>
  );
}
