import { validLocal } from "./structured";
import { record, text } from "./api";
import { check, sequence } from "./sessions";
import type { Copy } from "./Access";

const labels = {
  model_change: ["Model", "模型"],
  thinking_level_change: ["Reasoning level", "推理强度"],
  system: ["System", "系统"],
  user: ["User", "用户"],
  step: ["Assistant step", "助手步骤"],
  assistant: ["Assistant", "助手"],
  toolResult: ["Tool result", "工具结果"],
  compaction: ["Compaction", "压缩"],
  branch_summary: ["Branch summary", "分支摘要"],
  navigation: ["Branch switch", "分支切换"],
  session_info: ["Session name", "会话名称"],
  other: ["Other", "其他"],
} as const;

export function sessionTree(raw: unknown) {
  const { total, current, nodes, name } = record(raw);
  if (name !== undefined)
    check(
      typeof name === "string" &&
        validLocal({ type: "native_command", name: "rename", argument: name }),
    );
  check(
    typeof total === "number" &&
      Number.isInteger(total) &&
      total <= 0xffffffff &&
      typeof current === "number" &&
      Number.isInteger(current) &&
      current > 0 &&
      current <= total &&
      Array.isArray(nodes) &&
      nodes.length === Math.min(256, total),
  );
  const data = record(record(raw).stats);
  const stats = {
    messages: sequence(data.messages),
    users: sequence(data.users),
    assistants: sequence(data.assistants),
    calls: sequence(data.calls),
    results: sequence(data.results),
    tokens: sequence(data.tokens),
  };
  check(
    stats.messages <= total &&
      stats.calls <= 0xffffffff &&
      stats.users + stats.assistants + stats.results <= stats.messages,
  );
  return {
    name,
    stats,
    total,
    current,
    nodes: nodes
      .map((node, i) => {
        const { kind, parent, canSummarize, canFork } = record(node);
        const position = total - nodes.length + i + 1;
        check(
          typeof parent === "number" &&
            Number.isInteger(parent) &&
            parent >= 0 &&
            parent < position &&
            (canFork === undefined || (canFork === true && kind === "user")) &&
            (canSummarize === undefined ||
              (canSummarize === true &&
                kind === "assistant" &&
                position !== current)) &&
            Object.hasOwn(labels, text(kind)),
        );
        return {
          position,
          parent,
          canFork: canFork === true,
          canSummarize: canSummarize === true,
          kind: kind as keyof typeof labels,
        };
      })
      .reverse(),
  };
}

export function treeRows(
  tree: ReturnType<typeof sessionTree>,
  t: Copy,
  search: string,
  navigable: boolean,
): [string, string][] {
  const { total, current, nodes } = tree;
  const summary: [string, string] = [
    "tree",
    t(
      `Current #${current} · Latest ${nodes.length} of ${total} entries`,
      `当前 #${current} · 最近 ${nodes.length} 项，共 ${total} 项`,
    ),
  ];
  const s = tree.stats;
  const stats: [string, string][] = [
    [
      "tree · stats",
      t(
        `All ${s.messages} messages · User ${s.users} · Assistant ${s.assistants}`,
        `全部 ${s.messages} 条消息 · 用户 ${s.users} · 助手 ${s.assistants}`,
      ),
    ],
    [
      "tree · stats",
      t(
        `Tool calls ${s.calls} · Results ${s.results} · Tokens ${s.tokens} incl. cache`,
        `工具调用 ${s.calls} · 结果 ${s.results} · 含缓存共 ${s.tokens} 个 Token`,
      ),
    ],
  ];
  if (tree.name)
    stats.unshift(["tree · " + t("Session name", "会话名"), tree.name]);
  if (search.trim().toLowerCase() === "stats") return stats;
  if (!search.trim()) return [summary, ...stats];
  if (!"session.tree".includes(search.trim().toLowerCase())) return [];
  if (navigable)
    stats.unshift([
      "tree N",
      t(
        "Continue in this session from answer #N. Add summary to have this model summarize the branch you leave.",
        "在原会话从回复 #N 继续。追加 summary 可让当前模型总结离开的分支。",
      ),
    ]);
  return [
    summary,
    ...stats,
    ...nodes.map(({ position, parent, kind }): [string, string] => {
      const [en, zh] = labels[kind];
      return [
        `#${position}`,
        [
          position === current ? t("Current", "当前") : "",
          t(en, zh),
          parent
            ? t(`Parent #${parent}`, `父节点 #${parent}`)
            : t("Root", "根节点"),
        ]
          .filter(Boolean)
          .join(" · "),
      ];
    }),
  ];
}
