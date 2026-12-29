import { msg, type Copy } from "./i18n";
import { patchStats } from "./lineReview";
import { Icon, more } from "./Symbols";
export type Anchor = {
  limit?: number;
  reading?: Readonly<{
    hash: string;
    path: string;
    version: string;
    top: number;
    y: number;
    x: number;
  }>;
  selectedAt?: string;
  path?: string;
  version?: string;
  start?: number;
  end?: number;
  latest?: string;
  turn?: string;
  file?: string;
};
import type { Timeline } from "./replay";
export function ReplyChanges({
  activity,
  latest,
  locate,
  t,
}: {
  activity: Timeline["activity"];
  latest: string | undefined;
  locate: (turn: string, path?: string) => void;
  t: Copy;
}) {
  if (!latest || !/^[0-9a-f]{32}$/.test(latest)) return null;
  // A newer empty or incomplete report supersedes the previous edit.
  const index = activity.findLastIndex(
    (e) => e.turnId === latest && e.itemId.startsWith(latest + "-diff-"),
  );
  const done = activity[index];
  const report = activity[index - 1];
  if (
    done?.type !== "tool.completed" ||
    report?.type !== "tool.delta" ||
    report.itemId !== done.itemId ||
    report.turnId !== latest ||
    report.seq + 1 !== done.seq ||
    report.omitted
  )
    return null;
  const patch = report.detail;
  const files = patch.split(/^diff --git /m).slice(1);
  const paths: string[] = [];
  for (const file of files) {
    const headers = /^--- (.+)\n\+\+\+ (.+)$/m.exec(file.split("\n@@ ", 1)[0]!);
    const next = headers?.[2];
    const path =
      next === "/dev/null"
        ? headers?.[1]?.match(/^a\/(.+)$/)?.[1]
        : next?.match(/^b\/(.+)$/)?.[1];
    if (!path) return null;
    paths.push(path.replace(/\t+$/, ""));
  }
  if (!files[0]) return null;
  return (
    <div className="card">
      <div className="between">
        <b>{paths.length + msg(t, "linereview.filesChanged")}</b>
        <button className="small" onClick={() => locate(latest)}>
          {msg(t, "linereview.viewChanges")}
          {more}
        </button>
      </div>
      {paths.map((path, i) => {
        const { added, removed, excerpt: preview } = patchStats(files[i]!);
        const excerpt = i === 0 ? preview.join("\n") : undefined;
        return (
          <button
            className="file"
            title={excerpt}
            key={i}
            onClick={() => {
              locate(latest, path);
            }}
          >
            {path.endsWith(".ts") ? (
              <span className="ts">TS</span>
            ) : (
              <Icon name="file" c="mute" />
            )}
            <span className="cut grow">
              <bdi>{path}</bdi>
            </span>
            <span className="stats">
              <span className="green">+{added}</span>
              <span className="red">−{removed}</span>
              <span className="blocks">
                {[0, 1, 2, 3, 4].map((j) => (
                  <i
                    key={j}
                    style={{
                      background:
                        j < Math.min(added, 4)
                          ? "var(--green)"
                          : j === 4 && removed
                            ? "var(--red)"
                            : "var(--edge)",
                    }}
                  />
                ))}
              </span>
            </span>
          </button>
        );
      })}
    </div>
  );
}
