import { msg } from "./i18n";
import { validLocal } from "./structured";
import { record, text } from "./api";
import { check, sequence } from "./sessions";
import type { Copy } from "./Access";

const labels = {
  model_change: "node.model_change",
  thinking_level_change: "node.thinking_level_change",
  system: "node.system",
  user: "node.user",
  step: "node.step",
  assistant: "node.assistant",
  toolResult: "node.toolResult",
  compaction: "node.compaction",
  branch_summary: "node.branch_summary",
  navigation: "node.navigation",
  session_info: "node.session_info",
  other: "node.other",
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
    msg(t, "pane.sessionTree"),
    msg(t, "sessiontree.CurrentcurrentLatestlengthof", {
      current: current,
      length: nodes.length,
      total: total,
    }),
  ];
  const s = tree.stats;
  const stats: [string, string][] = [
    [
      msg(t, "pane.sessionStatistics"),
      msg(t, "sessiontree.AllmessagesmessagesUserusers", {
        messages: s.messages,
        users: s.users,
        assistants: s.assistants,
      }),
    ],
    [
      msg(t, "pane.sessionStatistics"),
      msg(t, "sessiontree.ToolcallscallsResultsresults", {
        calls: s.calls,
        results: s.results,
        tokens: s.tokens,
      }),
    ],
  ];
  if (tree.name) stats.unshift([msg(t, "sessiontree.sessionName"), tree.name]);
  if (search.trim().toLowerCase() === "stats") return stats;
  if (!search.trim()) return [summary, ...stats];
  if (!"session.tree".includes(search.trim().toLowerCase())) return [];
  if (navigable)
    stats.unshift([
      "tree N",
      msg(t, "sessiontree.continueInThisSessionFromAnswerN"),
    ]);
  return [
    summary,
    ...stats,
    ...nodes.map(({ position, parent, kind }): [string, string] => {
      return [
        `#${position}`,
        [
          position === current ? msg(t, "sessiontree.current") : "",
          msg(t, labels[kind]),
          parent
            ? msg(t, "sessiontree.Parentparent", { parent: parent })
            : msg(t, "sessiontree.root"),
        ]
          .filter(Boolean)
          .join(" · "),
      ];
    }),
  ];
}
