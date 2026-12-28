import { useState } from "react";
import type { Copy } from "./Access";
import { paths, type Plan, type Preview, type Status, type Tree } from "./git";

export function Plans({
  data,
  t,
  review,
  manage,
}: {
  data: Status;
  t: Copy;
  review: (plan: Plan) => void;
  manage: (tree: Tree) => void;
}) {
  const [branch, setBranch] = useState("");
  const [start, setStart] = useState("HEAD");
  const [message, setMessage] = useState("");
  const [staged, selectStaged] = useState<string[]>([]);
  const [working, selectWorking] = useState<string[]>([]);
  const [tree, selectTree] = useState("");
  const [name, setName] = useState("");
  const [expected, setExpected] = useState("");
  const selected = data.list.find((x) => x.workspaceId === tree);
  const { revision } = data;
  const changes = (
    items: Status["files"],
    title: string,
    chosen: string[],
    choose: (next: string[]) => void,
  ) => {
    const selection = paths(items.filter((i) => chosen.includes(i.path)));
    const ready = selection.length > 0 && selection.length <= 128;
    const index = items === data.staged;
    return (
      <fieldset>
        <legend>
          {title} ({items.length})
        </legend>
        {items.map((i) => (
          <label key={i.path} className="git-path">
            <input
              type="checkbox"
              aria-label={title + " · " + i.path}
              checked={chosen.includes(i.path)}
              onChange={(e) =>
                choose(
                  e.target.checked
                    ? [...chosen, i.path]
                    : chosen.filter((x) => x !== i.path),
                )
              }
            />
            <code>
              {i.change}{" "}
              {i.original && (
                <>
                  <bdi>{i.original}</bdi> →{" "}
                </>
              )}
              <bdi>{i.path}</bdi>
            </code>
          </label>
        ))}
        {index ? (
          <>
            <button
              disabled={!ready}
              onClick={() =>
                review({ action: "unstage", paths: selection, revision })
              }
            >
              {t("Preview unstage", "预览取消暂存")}
            </button>
            <label>
              {t("Commit message", "提交说明")}
              <textarea
                value={message}
                maxLength={4096}
                onChange={(e) => setMessage(e.target.value)}
              />
            </label>
            <small>
              {t(
                "Select every staged change to commit. Check other writers’ changes first.",
                "提交前请核对他人修改并明确选中全部暂存项。",
              )}
            </small>
            <button
              disabled={
                !ready ||
                chosen.length !== items.length ||
                !message.trim() ||
                new TextEncoder().encode(message).length > 4096
              }
              onClick={() =>
                review({
                  action: "commit",
                  paths: selection,
                  revision,
                  message,
                })
              }
            >
              {t("Preview commit", "预览提交")}
            </button>
          </>
        ) : (
          <button
            disabled={!ready}
            onClick={() =>
              review({ action: "stage", paths: selection, revision })
            }
          >
            {t("Preview stage", "预览暂存")}
          </button>
        )}
      </fieldset>
    );
  };
  return (
    <>
      <p>
        {t("Current branch", "当前分支")} · <bdi>{data.branch ?? "—"}</bdi> ·{" "}
        <code>{data.head ?? "—"}</code>
      </p>
      <fieldset>
        <legend>{t("Branches", "分支")}</legend>
        <label>
          {t("Local branch", "本地分支")}
          <input
            value={branch}
            maxLength={128}
            onChange={(e) => setBranch(e.target.value)}
          />
        </label>
        <button
          disabled={!branch}
          onClick={() => review({ action: "branchSwitch", revision, branch })}
        >
          {t("Preview switch", "预览切换")}
        </button>
        <label>
          {t("Start point", "起点")}
          <input
            value={start}
            maxLength={128}
            onChange={(e) => setStart(e.target.value)}
          />
        </label>
        <button
          disabled={!branch || !start}
          onClick={() =>
            review({
              action: "branchCreate",
              revision,
              branch,
              startPoint: start,
            })
          }
        >
          {t("Preview creation", "预览创建分支")}
        </button>
      </fieldset>
      {changes(data.files, t("Worktree", "工作区变更"), working, selectWorking)}
      {changes(data.staged, t("Staged", "已暂存"), staged, selectStaged)}
      <fieldset>
        <legend>{t("Managed worktrees", "受管工作树")}</legend>
        <label>
          {t("Managed worktree", "选择受管工作树")}
          <select value={tree} onChange={(e) => selectTree(e.target.value)}>
            <option value="">
              {t("Choose a registration", "选择登记记录")}
            </option>
            {data.list.map((row) => (
              <option key={row.workspaceId} value={row.workspaceId}>
                {row.branch}
              </option>
            ))}
          </select>
        </label>
        {selected && (
          <>
            <code>
              {selected.workspaceId} · {selected.expectedOid}
            </code>
            <button onClick={() => manage({ ...selected, action: "remove" })}>
              {t("Review removal", "核对移除")}
            </button>
          </>
        )}
        <label>
          {t("Worktree branch", "工作树分支")}
          <input
            value={name}
            maxLength={128}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        <label>
          {t("Expected commit", "预期提交")}
          <input
            value={expected}
            maxLength={40}
            onChange={(e) => setExpected(e.target.value)}
          />
        </label>
        <button
          disabled={!name || !expected}
          onClick={() =>
            manage({ action: "create", branch: name, expectedOid: expected })
          }
        >
          {t("Review creation", "核对创建")}
        </button>
      </fieldset>
    </>
  );
}

export function TreeReview({ tree, t }: { tree: Tree; t: Copy }) {
  return (
    <>
      <h4>
        {tree.action === "create"
          ? t("Create a sibling worktree", "创建同级工作树")
          : tree.action === "rename"
            ? t("Rename branch", "重命名分支")
            : t("Remove managed worktree", "移除受管工作树")}
      </h4>
      <code>
        {tree.branch}
        {tree.action === "rename" && " → " + tree.newBranch} ·{" "}
        {tree.expectedOid}
      </code>
      <p>
        {tree.action !== "create"
          ? "yiwo-" + tree.workspaceId
          : t(
              "A new yiwo- directory beside the project, named by the server.",
              "服务端在项目同级创建以 yiwo- 开头的新目录。",
            )}
      </p>
      <p>
        {tree.action === "rename"
          ? t(
              "Only a clean, unused worktree with a new local branch can be renamed. The directory and commit stay the same. If interrupted, check both branch names and the registration before retrying.",
              "只可为干净且未占用的工作树改名新建的本地分支。目录和提交保持不变。遇中断请先核对两个分支名和登记。",
            )
          : t(
              "Only unchanged, unused worktrees can be removed. Removal retains a private recovery copy on disk. If interrupted, preserve both directories and verify registration before retrying.",
              "只可移除未变化且未占用的工作树。移除后磁盘保留私有恢复副本。遇中断请保全目录，核对登记后再操作。",
            )}
      </p>
    </>
  );
}

export function GitReview({ preview: p, t }: { preview: Preview; t: Copy }) {
  const plan = p.plan;
  return (
    <>
      <h4>
        {
          {
            branchSwitch: t("Switch branch", "切换分支"),
            branchCreate: t("Create branch", "创建分支"),
            stage: t("Stage whole files", "暂存整个文件"),
            unstage: t("Unstage whole files", "取消整个文件的暂存"),
            commit: t("Commit staged tree", "提交暂存树"),
          }[plan.action]
        }
      </h4>
      <p>
        HEAD · <bdi>{p.branch ?? "—"}</bdi> · <code>{p.head ?? "—"}</code>
      </p>
      {"branch" in plan && (
        <p>
          {t("Target", "目标")} · <bdi>{plan.branch}</bdi> · {p.target}{" "}
          {"startPoint" in plan && (
            <>
              {" "}
              ← <bdi>{plan.startPoint}</bdi>
            </>
          )}
        </p>
      )}
      {p.commit && plan.action === "commit" && (
        <>
          <p>
            {t("Author", "作者")} · <bdi>{p.commit.name}</bdi> &lt;
            <bdi>{p.commit.email}</bdi>&gt;
          </p>
          <p>
            {t("Tree", "结果树")} · <code>{p.commit.tree}</code>
          </p>
          <pre>{plan.message}</pre>
        </>
      )}
      <p>
        {t("Affected files", "受影响文件")} ({p.files.length})
      </p>
      {p.files.map((i, n) => (
        <div key={i.path}>
          <code>
            {i.change}{" "}
            {i.original && (
              <>
                <bdi>{i.original}</bdi> →{" "}
              </>
            )}
            <bdi>{i.path}</bdi>
          </code>
          {p.patches[n] && (
            <pre>{p.patches[n].patch ?? t("Binary file", "二进制文件")}</pre>
          )}
        </div>
      ))}
      <p>
        {t("All staged changes", "全部暂存项")} ({p.staged.length})
      </p>
      {p.staged.map((i) => (
        <div key={i.path}>
          <code>
            {i.change}{" "}
            {i.original && (
              <>
                <bdi>{i.original}</bdi> →{" "}
              </>
            )}
            <bdi>{i.path}</bdi>
          </code>
        </div>
      ))}
      <details>
        <summary>{t("Repository and digests", "仓库与摘要")}</summary>
        <p>
          {t("Repository", "仓库")} · {p.repository}
        </p>
        <p>
          {t("Index", "索引")} · {p.index}
        </p>
        <p>
          {t("Worktree", "工作区变更")} · {p.worktree}
        </p>
        <p>
          {t("Revision", "观察版本")} · {plan.revision}
        </p>
      </details>
      {plan.action === "stage" && (
        <p>
          {t(
            "Whole files replace any partially staged changes.",
            "暂存整个文件会替换已有的部分暂存内容。",
          )}
        </p>
      )}
      {plan.action === "unstage" && (
        <p>
          {t(
            "Reset selected index entries to HEAD. Working files stay unchanged.",
            "所选索引项恢复至 HEAD，工作区文件保持不变。",
          )}
        </p>
      )}
      <p>
        {t(
          "Other writers can change this repository. Git hooks are disabled.",
          "其他写入者可能修改仓库。Git 钩子已禁用。",
        )}
      </p>
      <p>
        {t("Expires", "到期时间")} · {p.expiresAt}
      </p>
    </>
  );
}
